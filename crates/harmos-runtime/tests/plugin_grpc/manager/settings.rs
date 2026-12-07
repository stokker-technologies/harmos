/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typed Plugin Settings Journey

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use prost::Message;
use prost_reflect::ReflectMessage;

// Local Imports
use super::support::{self, Backends, Host};
use crate::plugin_grpc::support::{Remote, acknowledge_demand};
use harmos_protocol::host;
use harmos_protocol::host::plugins;
use harmos_protocol::model;
use harmos_protocol::model::setting_value::Value;
use harmos_protocol::plugin::ChildRequest;
use harmos_protocol::plugin::child_response::Result;
use harmos_runtime::operations::CallContext;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn catalog() -> model::Declarations {
    let declarations = model::SettingsDeclarations {
        values: vec![
            model::SettingDeclaration {
                name: "enabled".into(),
                title: "Enabled".into(),
                description: String::new(),
                default: Some(model::SettingValue { value: Some(Value::Flag(false)) }),
                minimum: None,
                maximum: None,
                choices: Vec::new(),
                required: true,
            },
            model::SettingDeclaration {
                name: "limit".into(),
                title: "Limit".into(),
                description: String::new(),
                default: Some(model::SettingValue { value: Some(Value::Integer(7)) }),
                minimum: Some(model::SettingValue { value: Some(Value::Integer(0)) }),
                maximum: Some(model::SettingValue { value: Some(Value::Integer(25)) }),
                choices: [7, 11, 13, 23].into_iter().map(|value| model::SettingValue { value: Some(Value::Integer(value)) }).collect(),
                required: true,
            },
        ],
    };
    let descriptor = declarations.descriptor();
    let types = prost_types::FileDescriptorSet {
        file: descriptor.parent_pool().files().map(|file| file.file_descriptor_proto().clone()).collect(),
    };
    let mut catalog = model::Declarations {
        types: Some(types),
        sections: vec![model::Section {
            r#type: descriptor.full_name().into(),
            payload: declarations.encode_to_vec(),
        }],
        ..Default::default()
    };
    catalog.digest = harmos_protocol::schema::declarations_digest(&catalog);
    catalog
}

/* === Tests === */

#[tokio::test]
async fn settings_replay_survive_restart_and_delete_with_their_entry() {
    // Observe Each Entry's Reported Declarations.
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let remote = Remote::start().await;
    remote.declarations(catalog());
    let mut host = Host::start(root.path(), &backends).await;
    let mut watch = host.client.watch(host::PluginsWatchRequest::default()).await.unwrap().into_inner();
    host.client.create(support::remote("first", &remote.address)).await.unwrap();
    support::state(&mut watch, "first", host::PluginState::Ready, 1).await;
    host.client.create(support::remote("second", &remote.address)).await.unwrap();
    support::state(&mut watch, "second", host::PluginState::Ready, 1).await;
    let mut settings = harmos_conformance::host::plugins::settings_client::SettingsClient::new(host.channel.clone());
    assert!(settings.list(plugins::SettingsListRequest { name: None, at: None }).await.is_err());
    let initial = settings.list(plugins::SettingsListRequest { name: Some("first".into()), at: None }).await.unwrap().into_inner();
    let defaults = initial.value.clone().unwrap();
    assert_eq!(defaults.values["enabled"].value, Some(Value::Flag(false)));
    assert_eq!(defaults.values["limit"].value, Some(Value::Integer(7)));

    // Replace One Complete Value And Replay Its Original Mutation.
    let mut changed = defaults.clone();
    changed.values.get_mut("enabled").unwrap().value = Some(Value::Flag(true));
    changed.values.get_mut("limit").unwrap().value = Some(Value::Integer(11));
    let request = plugins::SettingsSetRequest {
        name: "first".into(),
        value: Some(changed.clone()),
        expected_revision: initial.revision.clone(),
        request_id: "update".into(),
    };
    let applied = settings.set(request.clone()).await.unwrap().into_inner();
    assert!(applied.receipt.as_ref().unwrap().completed);
    assert_ne!(applied.revision, initial.revision);
    let mut reordered = request.clone();
    let values = reordered.value.as_mut().unwrap();
    let entries = values.values.drain().collect::<BTreeMap<_, _>>();
    values.values.extend(entries.into_iter().rev());
    assert_eq!(settings.set(reordered).await.unwrap().into_inner(), applied);
    let mut conflicting = request.clone();
    conflicting.value.as_mut().unwrap().values.get_mut("limit").unwrap().value = Some(Value::Integer(13));
    assert!(settings.set(conflicting).await.is_err());
    let mut stale = request.clone();
    stale.request_id = "stale".into();
    assert!(settings.set(stale).await.is_err());
    for (name, value) in [
        (
            "limit",
            Some(model::SettingValue {
                value: Some(Value::Text("wrong variant".into())),
            }),
        ),
        ("limit", None),
        ("limit", Some(model::SettingValue { value: Some(Value::Integer(-1)) })),
        ("limit", Some(model::SettingValue { value: Some(Value::Integer(26)) })),
        ("limit", Some(model::SettingValue { value: Some(Value::Integer(12)) })),
        ("unknown", Some(model::SettingValue { value: Some(Value::Integer(1)) })),
    ] {
        let mut invalid = request.clone();
        invalid.request_id = format!("invalid-{name}-{}", value.is_some());
        invalid.expected_revision = applied.revision.clone();
        let values = &mut invalid.value.as_mut().unwrap().values;
        if let Some(value) = value {
            values.insert(name.into(), value);
        } else {
            values.remove(name);
        }
        let error = settings.set(invalid).await.unwrap_err();
        assert_eq!(error.code(), tonic::Code::InvalidArgument);
        assert!(error.message().contains(name), "{error}");
        assert!(
            error.message().contains("supply")
                || error.message().contains("choose")
                || error.message().contains("include")
                || error.message().contains("remove")
                || error.message().contains("use"),
            "{error}"
        );
    }
    let second = settings.list(plugins::SettingsListRequest { name: Some("second".into()), at: None }).await.unwrap().into_inner();
    assert_eq!(second.value, Some(defaults.clone()));
    let retained = settings
        .list(plugins::SettingsListRequest {
            name: Some("first".into()),
            at: initial.resolved_at.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(retained.value, Some(defaults.clone()));
    host.close().await;

    // Restore Settings And Their Original Receipt From The Durable Registry.
    let mut host = Host::start(root.path(), &backends).await;
    let mut watch = host.client.watch(host::PluginsWatchRequest::default()).await.unwrap().into_inner();
    let ready = support::state(&mut watch, "first", host::PluginState::Ready, 2).await;
    let mut settings = harmos_conformance::host::plugins::settings_client::SettingsClient::new(host.channel.clone());
    assert_eq!(settings.set(request).await.unwrap().into_inner(), applied);
    let current = settings.list(plugins::SettingsListRequest { name: Some("first".into()), at: None }).await.unwrap().into_inner();
    assert_eq!(current.value, Some(changed));

    // Delete Purges Library Values Before The Deletion Watch Is Published.
    host.client
        .delete(host::PluginsDeleteRequest {
            name: "first".into(),
            expected_revision: ready.revision,
        })
        .await
        .unwrap();
    loop {
        let event = watch.message().await.unwrap().unwrap();
        if matches!(event.event, Some(host::plugins_watch_response::Event::Change(host::PluginChange { kind: Some(host::plugin_change::Kind::Deleted(ref name)) })) if name == "first")
        {
            break;
        }
    }
    assert!(
        settings
            .list(plugins::SettingsListRequest {
                name: Some("first".into()),
                at: current.resolved_at.clone()
            })
            .await
            .is_err()
    );
    let mut reinstall = support::remote("first", &remote.address);
    reinstall.request_id = "reinstall".into();
    host.client.create(reinstall).await.unwrap();
    support::state(&mut watch, "first", host::PluginState::Ready, 1).await;
    assert_eq!(
        settings.list(plugins::SettingsListRequest { name: Some("first".into()), at: None }).await.unwrap().into_inner().value,
        Some(defaults)
    );
    assert!(
        settings
            .list(plugins::SettingsListRequest {
                name: Some("first".into()),
                at: current.resolved_at
            })
            .await
            .is_err()
    );
    host.close().await;
}

#[tokio::test]
async fn plugin_settings_selection_uses_only_the_trusted_entry() {
    use futures_util::stream;
    use harmos_protocol::host::plugins::SettingsListRequest;
    use harmos_protocol::plugin;
    use harmos_protocol::plugin::instance_samples_request;
    use harmos_protocol::plugin::instance_samples_response;
    use harmos_runtime::{clock::Clock, plugin::grpc::Placement};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, SystemTime},
    };
    use tokio::sync::mpsc;

    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let (clock, controller) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let mut host = Host::with_clock(root.path(), &backends, clock).await;
    let victim = Remote::start().await;
    victim.declarations(catalog());
    let mut watch = host.client.watch(host::PluginsWatchRequest::default()).await.unwrap().into_inner();
    host.client.create(support::remote("remote", &victim.address)).await.unwrap();
    support::state(&mut watch, "remote", host::PluginState::Ready, 1).await;

    let descriptor = SettingsListRequest::default().descriptor();
    let mut types = prost_types::FileDescriptorSet {
        file: descriptor.parent_pool().files().map(|file| file.file_descriptor_proto().clone()).collect(),
    };
    types.file.extend(super::super::support::clock_types().file.into_iter().filter(|file| file.package.as_deref() == Some("fixture")));
    let id = "harmos.plugin.v1.plugins.Settings/List";
    let fingerprint = harmos_protocol::schema::fingerprint(
        id,
        &types,
        "harmos.host.v1.plugins.SettingsListRequest",
        "harmos.host.v1.plugins.SettingsListResponse",
    )
    .unwrap();
    let mut description = model::Declarations {
        types: Some(types),
        requires: vec![model::Requirement {
            id: id.into(),
            fingerprint: fingerprint.clone(),
        }],
        streams: vec![model::StreamDeclaration {
            id: "fixture.probe".into(),
            // An Interval Row Holds One Singular Value per Field.
            row: "fixture.ClockRow".into(),
            interval: Some(prost_types::Duration { seconds: 1, nanos: 0 }),
            ..Default::default()
        }],
        ..Default::default()
    };
    description.digest = harmos_protocol::schema::declarations_digest(&description);
    // A Managed Caller Reads Its Own Defaults And Cannot Select Another Entry.
    let managed = Remote::start().await;
    let mut own = description.clone();
    own.sections = catalog().sections;
    own.digest = harmos_protocol::schema::declarations_digest(&own);
    managed.declarations(own);
    let (results, mut checked) = mpsc::unbounded_channel();
    let completed = Arc::new(AtomicBool::new(false));
    let completion = completed.clone();
    let managed_fingerprint = fingerprint.clone();
    managed.samples(move |mut input| {
        let (output, receiver) = mpsc::channel(1);
        let results = results.clone();
        let completion = completion.clone();
        let fingerprint = managed_fingerprint.clone();
        tokio::spawn(async move {
            assert!(matches!(input.message().await.unwrap().unwrap().frame, Some(instance_samples_request::Frame::Open(_))));
            acknowledge_demand(&mut input, &output).await;
            assert!(matches!(input.message().await.unwrap().unwrap().frame, Some(instance_samples_request::Frame::Window(_))));
            for (index, name) in [None, Some("caller"), Some("remote")].into_iter().enumerate() {
                output
                    .send(Ok(plugin::InstanceSamplesResponse {
                        samples: vec![],
                        frame: Some(instance_samples_response::Frame::Child(harmos_protocol::plugin::ChildRequest {
                            call: index as u64 + 1,
                            operation: id.into(),
                            fingerprint: fingerprint.clone(),
                            payload: SettingsListRequest { name: name.map(str::to_owned), at: None }.encode_to_vec(),
                            ..Default::default()
                        })),
                    }))
                    .await
                    .unwrap();
                let Some(instance_samples_request::Frame::Child(reply)) = input.message().await.unwrap().unwrap().frame else {
                    panic!("Expected Child Reply");
                };
                results.send(reply).unwrap();
            }
            completion.store(true, Ordering::SeqCst);
        });
        Box::pin(stream::unfold(receiver, |mut receiver| async { receiver.recv().await.map(|item| (item, receiver)) }))
    });
    host.client.create(support::remote("caller", &managed.address)).await.unwrap();
    let ready = support::state(&mut watch, "caller", host::PluginState::Ready, 1).await;
    drop(watch);
    let _watching = host.runtime.streams.current_publication("fixture.probe").unwrap().watch();
    controller.advance_until(Duration::from_secs(2), || completed.load(Ordering::SeqCst)).await.unwrap();
    for _ in 0..2 {
        let reply = checked.recv().await.unwrap();
        let Some(harmos_protocol::plugin::child_response::Result::Payload(payload)) = reply.result else {
            panic!("Expected Own Settings");
        };
        let value = plugins::SettingsListResponse::decode(payload.as_slice()).unwrap();
        assert!(value.value.unwrap().values.contains_key("enabled"));
        assert!(!value.declarations.is_empty());
    }
    let foreign = checked.recv().await.unwrap();
    let Some(harmos_protocol::plugin::child_response::Result::Failure(failure)) = foreign.result else {
        panic!("Expected Foreign Entry Refusal");
    };
    assert_eq!(failure.classification(), model::Classification::Refused);
    host.client
        .delete(host::PluginsDeleteRequest {
            name: "caller".into(),
            expected_revision: ready.revision,
        })
        .await
        .unwrap();

    let attacker = Remote::start().await;
    // Both Instances Report "remote"; Only The Manager Selects The Entry Identity.
    description.streams[0].id = "fixture.unmanaged_probe".into();
    description.digest = harmos_protocol::schema::declarations_digest(&description);
    attacker.declarations(description);
    let refused = Arc::new(AtomicBool::new(false));
    let observed = refused.clone();
    attacker.samples(move |mut input| {
        let (output, receiver) = mpsc::channel(1);
        let fingerprint = fingerprint.clone();
        let observed = observed.clone();
        tokio::spawn(async move {
            assert!(matches!(input.message().await.unwrap().unwrap().frame, Some(instance_samples_request::Frame::Open(_))));
            acknowledge_demand(&mut input, &output).await;
            assert!(matches!(input.message().await.unwrap().unwrap().frame, Some(instance_samples_request::Frame::Window(_))));
            output
                .send(Ok(plugin::InstanceSamplesResponse {
                    samples: vec![],
                    frame: Some(instance_samples_response::Frame::Child(ChildRequest {
                        call: 1,
                        operation: id.into(),
                        fingerprint,
                        payload: SettingsListRequest::default().encode_to_vec(),
                        ..Default::default()
                    })),
                }))
                .await
                .unwrap();
            let Some(instance_samples_request::Frame::Child(reply)) = input.message().await.unwrap().unwrap().frame else {
                panic!("Expected Child Reply");
            };
            let Some(Result::Failure(failure)) = reply.result else {
                panic!("Expected Refusal");
            };
            assert_eq!(reply.call, 1);
            assert_eq!(failure.classification(), model::Classification::Refused);
            observed.store(true, Ordering::SeqCst);
        });
        Box::pin(stream::unfold(receiver, |mut receiver| async { receiver.recv().await.map(|item| (item, receiver)) }))
    });
    let attached = host.runtime.attach_grpc(Placement::Remote(attacker.address.clone()), super::super::support::settings()).await.unwrap();
    assert!(attached.activation().unwrap().entry_name.is_none());
    let _watching = host.runtime.streams.current_publication("fixture.unmanaged_probe").unwrap().watch();
    controller.advance_until(Duration::from_secs(2), || refused.load(Ordering::SeqCst)).await.unwrap();
    attached.stop("Story Complete").await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn settings_facade_dispatches_native_list_and_set() {
    // Create the Product's Persisted Entry
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let remote = Remote::start().await;
    remote.declarations(catalog());
    let host = Host::start(root.path(), &backends).await;
    let mut client = host.client.clone();
    let mut watch = client.watch(host::PluginsWatchRequest::default()).await.unwrap().into_inner();
    client.create(support::remote("native", &remote.address)).await.unwrap();
    support::state(&mut watch, "native", host::PluginState::Ready, 1).await;

    // Read and Replace Its Typed Settings Through Native Admission
    let caller = host.runtime.for_call(&CallContext::default());
    let initial = caller.settings().list(plugins::SettingsListRequest { name: Some("native".into()), at: None }).await.unwrap();
    let mut value = initial.value.unwrap();
    value.values.get_mut("limit").unwrap().value = Some(Value::Integer(23));
    let applied = caller
        .settings()
        .set(plugins::SettingsSetRequest {
            name: "native".into(),
            value: Some(value),
            expected_revision: initial.revision,
            request_id: "native-settings".into(),
        })
        .await
        .unwrap();
    let current = caller.settings().list(plugins::SettingsListRequest { name: Some("native".into()), at: None }).await.unwrap();
    assert_eq!(current.revision, applied.revision);
    assert_eq!(current.value.unwrap().values["limit"].value, Some(Value::Integer(23)));
    drop(watch);
    drop(client);
    host.close().await;
}

#[tokio::test]
async fn a_plugin_built_against_another_host_names_the_fix() {
    // A Plugin Serving an Operation Requires a Host Operation Under a Declaration This Host Does Not Serve
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let mut declarations = crate::plugin_grpc::support::catalog();
    declarations.requires.push(model::Requirement {
        id: "harmos.plugin.v1.plugins.Settings/List".into(),
        fingerprint: vec![7; 32],
    });
    declarations.digest = harmos_protocol::schema::declarations_digest(&declarations);
    let remote = Remote::start().await;
    remote.declarations(declarations);
    let mut watch = host.client.watch(host::PluginsWatchRequest::default()).await.unwrap().into_inner();
    host.client.create(support::remote("example_plugin", &remote.address)).await.unwrap();

    // Its Activation Failure Names the Operation, Both Versions and the Fix
    let failed = support::state(&mut watch, "example_plugin", host::PluginState::Unavailable, 1).await;
    let failure = failed.failure.unwrap();
    assert!(failure.message.contains("Admit Plugin Requirement `harmos.plugin.v1.plugins.Settings/List`"), "{failure:?}");
    assert!(failure.message.contains(&format!("Plugin SDK fixture 1.0.0, Host Runtime {}", env!("CARGO_PKG_VERSION"))), "{failure:?}");
    assert!(failure.message.contains("Update the Host, or Rebuild the Plugin Against This Host's SDK"), "{failure:?}");
    drop(watch);
    host.close().await;
}
