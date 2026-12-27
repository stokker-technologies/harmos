/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rust Plugin SDK

/* === Modules === */

include!("plugin/types.rs");
#[cfg(not(target_arch = "wasm32"))]
mod files;
mod host;
mod registration;
include!("plugin/host_exports.rs");

/* === Re-Exports === */

pub use registration::{Contribution, Dependency, Descriptor, Registrar, Registration};

pub use crate::sdk::context::{Context, StateHandle, Subscription, SubscriptionItem, SubscriptionRow, Watching};

#[cfg(not(target_arch = "wasm32"))]
pub use crate::sdk::native::Listener;

pub use crate::sdk::error::FailureMapper;
pub use crate::sdk::operation::{Operation, OperationHandler};
pub use crate::sdk::stream::{
    Collection, CollectionOutput, CollectionStream, Hook, Observer, Producer, Publisher, Sampler, Stream, Window,
};

/* === Imports === */

// Standard Library Imports
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

// Third Party Imports
use prost_reflect::DescriptorPool;
use prost_types::FileDescriptorSet;
use semver::Version;

// Local Imports
use crate::sdk::{Error, Result, message::merge_types, stream::StreamDefinition};
use harmos_protocol::model::Protobuf;
use harmos_protocol::model::Requirement;
use harmos_protocol::model::Section;
use harmos_protocol::model::StorageTransferSettings;
use harmos_protocol::model::Visibility;
use harmos_protocol::model::{Declarations, LaneDeclaration, lane_declaration};
use harmos_protocol::schema;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/// Releases a Plugin's Process Resources.
pub type Cleanup = Box<dyn Fn() -> Result<()> + Send + Sync>;

/* === Structs === */

/// A Plugin Lane Declaration; the Host Owns Admission.
#[derive(Clone, Debug)]
pub struct Lane {
    pub(crate) declaration: LaneDeclaration,
}

/// A Plugin's Identity, Declarations and Process Behavior; Compose It With `..Plugin::new(id, version, register)?`.
pub struct Plugin {
    pub id: String,
    pub version: String,
    pub catalog: Catalog,
    pub lanes: Vec<Lane>,
    pub transfer: StorageTransferSettings,
    /// Stop Hooks Complete in Order Before the RPC Replies.
    pub on_stop: Vec<Cleanup>,
    /// Maps an Unstructured Handler Error Before the Permanent Fallback.
    pub failure_mapper: Option<FailureMapper>,
    /// A Remote Process Remains Available After Stop.
    pub remote: bool,
}

/// The Declarations a Plugin's Registration Accumulated.
#[derive(Default)]
pub struct Catalog {
    pub(crate) operations: Vec<Operation>,
    /// The Built-In File Service, Declared After the Author's Operations.
    pub(crate) files: Vec<Operation>,
    pub(crate) streams: Vec<StreamDefinition>,
    pub(crate) observers: Vec<Observer>,
    pub(crate) requirements: Vec<Required>,
    sections: Vec<(Section, FileDescriptorSet)>,
    messages: Vec<(String, FileDescriptorSet)>,
}

pub(crate) struct Required {
    pub(crate) id: String,
    pub(crate) watch: bool,
    pub(crate) request: String,
    pub(crate) response: String,
    pub(crate) types: FileDescriptorSet,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Lane {
    pub fn serial(name: impl Into<String>) -> Self {
        Self {
            declaration: LaneDeclaration {
                name: name.into(),
                capacity: Some(lane_declaration::Capacity::Serial(true)),
            },
        }
    }

    pub fn concurrent(name: impl Into<String>, width: u32) -> Self {
        Self {
            declaration: LaneDeclaration {
                name: name.into(),
                capacity: Some(lane_declaration::Capacity::Concurrent(width)),
            },
        }
    }

    pub fn unbounded(name: impl Into<String>) -> Self {
        Self {
            declaration: LaneDeclaration {
                name: name.into(),
                capacity: Some(lane_declaration::Capacity::Unbounded(true)),
            },
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.declaration.name
    }
}

impl Plugin {
    pub fn new(id: impl Into<String>, version: impl Into<String>, register: impl FnOnce(&mut Registrar<'_>) -> Result<()>) -> Result<Self> {
        let id = id.into();
        let mut catalog = Catalog::default();
        register(&mut Registrar { catalog: &mut catalog })?;
        #[cfg(not(target_arch = "wasm32"))]
        catalog.files.extend(files::operations(&id));
        Ok(Self {
            id,
            version: version.into(),
            catalog,
            lanes: Vec::new(),
            transfer: Default::default(),
            on_stop: Vec::new(),
            failure_mapper: None,
            remote: false,
        })
    }

    pub fn declarations(&self) -> Result<Declarations> {
        let id_valid = !self.id.is_empty()
            && self.id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.' || byte == b'_');
        if !id_valid {
            return Err(Error::Invalid("Plugin Identity Must Be Lowercase with Dots or Underscores".into()));
        }
        Version::parse(&self.version).map_err(|error| Error::Invalid(format!("Invalid Plugin Version: {error}")))?;
        let mut declarations = Declarations {
            lanes: self.lanes.iter().map(|lane| lane.declaration.clone()).collect(),
            ..Default::default()
        };
        for operation in &self.catalog.operations {
            let Some(lane) = &operation.lane else {
                continue;
            };
            let (id, name) = (&operation.id, lane.name());
            if *id == format!("{}.initialize", self.id) || *id == format!("{}.finalize", self.id) {
                return Err(Error::Invalid(format!("Declare Operation {id} Lane `{name}`: Remove the Lifecycle Lane Assignment")));
            }
            if !self.lanes.iter().any(|declared| declared.declaration == lane.declaration) {
                return Err(Error::Invalid(format!("Declare Operation {id} Lane `{name}`: Declare This Lane in the Plugin")));
            }
        }
        if let Some(reserved) =
            self.catalog.operations.iter().find(|operation| self.catalog.files.iter().any(|file| file.id == operation.id))
        {
            return Err(Error::Invalid(format!("Register {}: The Built-In File Service Reserves This Name; Choose Another", reserved.id)));
        }
        let mut types = FileDescriptorSet::default();
        for (_, definitions) in &self.catalog.messages {
            merge_types(&mut types, definitions.clone())?;
        }
        let mut ids = HashSet::new();
        for operation in self.catalog.operations.iter().chain(&self.catalog.files) {
            if operation.id.is_empty() || !ids.insert(&operation.id) {
                return Err(Error::Invalid(format!("Duplicate or Empty Operation: {}", operation.id)));
            }
            if operation.visibility == Visibility::Unspecified {
                return Err(Error::Invalid(format!("Invalid Visibility: {}", operation.id)));
            }
            let mut contract = operation.contract();
            contract.fingerprint = schema::fingerprint(&contract.id, &operation.handler.types, &contract.request, &contract.response)
                .map_err(|error| Error::Invalid(error.to_string()))?;
            schema::plugin_operation_identity(&contract.id).map_err(|error| Error::Invalid(error.to_string()))?;
            declarations.operations.push(contract);
            merge_types(&mut types, operation.handler.types.clone())?;
        }
        let mut requires = HashSet::new();
        for requirement in &self.catalog.requirements {
            schema::operation_identity(&requirement.id).map_err(|error| Error::Invalid(error.to_string()))?;
            if !requires.insert(&requirement.id) {
                return Err(Error::Invalid(format!("Duplicate Requirement: {}", requirement.id)));
            }
            let fingerprint = schema::host_fingerprint(
                &requirement.id,
                &Protobuf {
                    descriptors: prost::Message::encode_to_vec(&requirement.types),
                    request: requirement.request.clone(),
                    response: requirement.response.clone(),
                    input: None,
                    output: requirement.watch.then(|| requirement.response.clone()),
                },
            )
            .map_err(|error| Error::Invalid(error.to_string()))?;
            declarations.requires.push(Requirement { id: requirement.id.clone(), fingerprint });
            merge_types(&mut types, requirement.types.clone())?;
        }
        let mut streams = HashSet::new();
        for stream in &self.catalog.streams {
            if stream.declaration.id.is_empty() || !streams.insert(&stream.declaration.id) {
                return Err(Error::Invalid(format!("Duplicate or Empty Stream: {}", stream.declaration.id)));
            }
            let mut declaration = stream.declaration.clone();
            let samples = |observer: &&Observer| {
                let sampler = &observer.sampler;
                sampler.stream == declaration.id || sampler.members.get().is_some_and(|members| members.contains_key(&declaration.id))
            };
            let observers = self.catalog.observers.iter().filter(samples).collect::<Vec<_>>();
            if observers.len() > 1 || (!observers.is_empty() && stream.producer.is_some()) {
                return Err(Error::Invalid(format!("Multiple Stream Producers: {}", declaration.id)));
            }
            if let Some(observer) = observers.first() {
                let positive_interval = observer.interval.is_some_and(|interval| interval.seconds > 0 || interval.nanos > 0);
                let invalid_default = observer.interval.is_some() && !positive_interval;
                let missing_interval = observer.interval.is_none() && observer.interval_setting.is_empty();
                if invalid_default || missing_interval {
                    return Err(Error::Invalid(format!("Positive Observer Interval Required: {}", declaration.id)));
                }
                if let Some(Err(error)) = &observer.sampler.columns {
                    return Err(Error::Invalid(format!("{error} (stream {})", declaration.id)));
                }
                declaration.interval = observer.interval;
                declaration.interval_setting = observer.interval_setting.clone();
                declaration.window_setting = observer.window_setting.clone();
            }
            declarations.streams.push(declaration);
            merge_types(&mut types, stream.types.clone())?;
        }
        for observer in &self.catalog.observers {
            if !streams.contains(&observer.sampler.stream) {
                return Err(Error::Invalid(format!("Undeclared Observer Stream: {}", observer.sampler.stream)));
            }
        }
        let mut sections = HashSet::new();
        for (section, definitions) in &self.catalog.sections {
            if !sections.insert(&section.r#type) {
                return Err(Error::Invalid(format!("Duplicate Section: {}", section.r#type)));
            }
            declarations.sections.push(section.clone());
            merge_types(&mut types, definitions.clone())?;
        }
        let mut validation = types.clone();
        let mut messages: Vec<_> = types.file.iter().flat_map(|file| &file.message_type).collect();
        let mut message_options = false;
        while let Some(message) = messages.pop() {
            message_options |= message.options.is_some();
            messages.extend(&message.nested_type);
        }
        if message_options && !validation.file.iter().any(|file| file.name.as_deref() == Some("google/protobuf/descriptor.proto")) {
            merge_types(&mut validation, schema::descriptor_options())?;
        }
        let pool = DescriptorPool::from_file_descriptor_set(validation)
            .map_err(|error| Error::Invalid(format!("Invalid Protobuf Definitions: {error}")))?;
        let names = declarations
            .operations
            .iter()
            .flat_map(|operation| [&operation.request, &operation.response])
            .chain(declarations.streams.iter().map(|stream| &stream.row))
            .chain(declarations.sections.iter().map(|section| &section.r#type))
            .chain(self.catalog.messages.iter().map(|(name, _)| name));
        for name in names {
            if pool.get_message_by_name(name).is_none() {
                return Err(Error::Invalid(format!("Missing Protobuf Message: {name}")));
            }
        }
        declarations.types = Some(types);
        schema::plugin_lanes(&self.id, &declarations).map_err(|error| Error::Invalid(error.to_string()))?;
        schema::plugin_collections(&declarations).map_err(|error| Error::Invalid(error.to_string()))?;
        declarations.digest = schema::declarations_digest(&declarations);
        Ok(declarations)
    }

    pub(crate) fn requirements(declarations: &Declarations) -> Arc<HashMap<String, Vec<u8>>> {
        Arc::new(declarations.requires.iter().map(|requirement| (requirement.id.clone(), requirement.fingerprint.clone())).collect())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{Context, SettingDeclaration, SettingValue, SettingsDeclarations, setting_value};
    use prost_types::Duration;

    async fn empty(_: &Context, _: ()) -> Result<()> {
        Ok(())
    }
    async fn observe(_: &Context) -> Result<()> {
        Ok(())
    }

    #[derive(crate::sdk::Message)]
    struct Settings {
        interval_ms: u64,
    }

    async fn not_called(_: &Context, _: ()) -> Result<()> {
        panic!("Declarations Inspection Entered A Handler");
    }

    #[test]
    fn declarations_describes_values_without_running_handlers_or_cleanup() {
        let plugin = Plugin {
            on_stop: vec![Box::new(|| panic!("Declarations Inspection Entered Cleanup"))],
            ..Plugin::new("declarations", "1.0.0", |ctx| {
                ctx.register(Operation::new("declarations.read", Visibility::Protected, not_called))?;
                ctx.register(crate::sdk::plugin::Contribution(Settings { interval_ms: 250 }))?;
                Ok(())
            })
            .expect("Register Plugin Declarations")
        };
        let declarations = plugin.declarations().unwrap();
        let operations = declarations.operations.iter().map(|operation| operation.id.as_str()).collect::<Vec<_>>();
        assert_eq!(operations, ["declarations.read", "declarations.files.list", "declarations.files.read"]);
        assert_eq!(declarations.sections.len(), 1);
        let settings = <Settings as prost::Message>::decode(declarations.sections[0].payload.as_slice()).unwrap();
        assert_eq!(settings.interval_ms, 250);
    }

    #[test]
    fn typed_settings_preserve_presence() {
        let declarations = SettingsDeclarations {
            values: vec![
                SettingDeclaration {
                    name: "flag".into(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Flag(false)),
                    }),
                    ..Default::default()
                },
                SettingDeclaration {
                    name: "text".into(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Text(String::new())),
                    }),
                    ..Default::default()
                },
                SettingDeclaration {
                    name: "limit".into(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Integer(7)),
                    }),
                    minimum: Some(SettingValue {
                        value: Some(setting_value::Value::Integer(0)),
                    }),
                    maximum: Some(SettingValue {
                        value: Some(setting_value::Value::Integer(10)),
                    }),
                    ..Default::default()
                },
            ],
        };
        let reported = Plugin::new("settings", "1.0.0", |ctx| {
            for declaration in declarations.clone().values {
                ctx.register(SettingsDeclarations { values: vec![declaration] })?;
            }
            Ok(())
        })
        .expect("Register Plugin Declarations")
        .declarations()
        .unwrap();
        let decoded = <SettingsDeclarations as prost::Message>::decode(reported.sections[0].payload.as_slice()).unwrap();
        assert_eq!(decoded, declarations);
    }

    #[test]
    fn lanes_declare_capacity_and_refuse_invalid_assignments() {
        let instrument = Lane::serial("instrument");
        let parallel = Lane::concurrent("parallel", 2);
        let open = Lane::unbounded("open");
        let plugin = Plugin {
            lanes: vec![instrument.clone(), parallel, open],
            ..Plugin::new("example", "1.0.0", |ctx| {
                ctx.register(Operation {
                    lane: Some(instrument.clone()),
                    ..Operation::new("example.measure", Visibility::Public, empty)
                })
            })
            .unwrap()
        };
        let declarations = plugin.declarations().unwrap();
        let encoded = declarations.lanes.iter().map(prost::Message::encode_to_vec).collect::<Vec<_>>();
        assert_eq!(
            encoded,
            vec![b"\x0a\x0ainstrument\x10\x01".to_vec(), b"\x0a\x08parallel\x18\x02".to_vec(), b"\x0a\x04open\x20\x01".to_vec()]
        );
        assert_eq!(declarations.operations[0].lane, "instrument");
        assert!(
            Plugin {
                lanes: vec![instrument.clone(), instrument.clone()],
                ..Plugin::new("example", "1.0.0", |_| Ok(())).unwrap()
            }
            .declarations()
            .is_err()
        );
        for lane in [Lane::serial(""), Lane::serial("Open"), Lane::serial("harmos.resident"), Lane::concurrent("instrument", 0)] {
            assert!(
                Plugin {
                    lanes: vec![lane],
                    ..Plugin::new("example", "1.0.0", |_| Ok(())).unwrap()
                }
                .declarations()
                .is_err()
            );
        }
        assert!(
            Plugin::new("example", "1.0.0", |ctx| ctx.register(Operation {
                lane: Some(instrument.clone()),
                ..Operation::new("example.measure", Visibility::Public, empty)
            }))
            .unwrap()
            .declarations()
            .is_err()
        );
    }

    #[test]
    fn duplicate_operations_are_rejected_at_declarations_construction() {
        let plugin = Plugin::new("test", "1.0.0", |ctx| {
            ctx.register(Operation::new("test.duplicate", Visibility::Protected, empty))?;
            ctx.register(Operation::new("test.duplicate", Visibility::Protected, empty))?;
            Ok(())
        })
        .expect("Register Plugin Declarations");
        assert!(plugin.declarations().is_err());
        let reserved = Plugin::new("test", "1.0.0", |ctx| ctx.register(Operation::new("test.files.read", Visibility::Protected, empty)))
            .expect("Register Plugin Declarations");
        assert!(reserved.declarations().unwrap_err().to_string().contains("Built-In File Service"));
    }

    #[test]
    fn observer_must_own_one_declared_stream() {
        let stream = Stream::<()>::new("test.samples");
        let observer = Observer {
            interval: Some(Duration { seconds: 1, nanos: 0 }),
            ..Observer::new(&stream, observe)
        };
        assert!(
            Plugin::new("test", "1.0.0", |ctx| {
                ctx.register(observer)?;
                Ok(())
            })
            .expect("Register Plugin Declarations")
            .declarations()
            .is_err()
        );
        let first = Observer {
            interval: Some(Duration { seconds: 1, nanos: 0 }),
            ..Observer::new(&stream, observe)
        };
        let second = Observer {
            interval: Some(Duration { seconds: 1, nanos: 0 }),
            ..Observer::new(&stream, observe)
        };
        assert!(
            Plugin::new("test", "1.0.0", |ctx| {
                ctx.register(stream)?;
                ctx.register(first)?;
                ctx.register(second)?;
                Ok(())
            })
            .expect("Register Plugin Declarations")
            .declarations()
            .is_err()
        );
    }
}

#[cfg(test)]
mod registration_tests {
    use super::{Contribution, Plugin, Registrar, Registration};
    use crate::sdk::plugin::Operation;
    use crate::sdk::{Context, Message, Result, Visibility};

    mod settings {
        use super::{Contribution, Registrar, Registration};

        pub fn catalog() -> impl Registration {
            |ctx: &mut Registrar<'_>| ctx.register(Contribution(()))
        }
    }

    #[derive(crate::sdk::Message)]
    struct Echo {
        value: String,
    }

    async fn echo(_: &Context, request: Echo) -> Result<Echo> {
        Ok(request)
    }

    #[test]
    fn module_catalogs_accumulate_typed_values_without_entering_handlers() {
        let plugin = Plugin::new("registration", "1.0.0", |ctx| {
            ctx.register(settings::catalog())?;
            ctx.register(Operation::new("registration.echo", Visibility::Public, echo))?;
            Ok(())
        })
        .unwrap();
        let declarations = plugin.declarations().unwrap();
        assert_eq!(declarations.sections.len(), 1);
        assert_eq!(declarations.operations.len(), 3);
        assert_eq!(declarations.operations[0].request, Echo::name());
    }
}
