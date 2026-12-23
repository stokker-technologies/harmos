/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Derived Data Shape Recovery Contracts

/* === Imports === */

// Standard Library Imports
use std::num::{NonZeroU64, NonZeroUsize};
use std::sync::{Arc, Mutex};

// Third Party Imports

// Local Imports
use harmos_runtime::state::{CatalogCodec, DecodeError, Position, RegistryEntry, SnapshotPolicy, Transaction};
use harmos_runtime::storage::{ObjectCatalog, ObjectRetention, StorageManager, StoredObject};
use harmos_runtime::streams::StreamRow;
use harmos_runtime::{Application, Identified, Lifecycle, Runtime, Setup, Startup};
use serde::{Deserialize, Serialize};

/* === Structs === */

struct Model<const CHANGED: bool>;

struct Recording {
    borrowed: Arc<Mutex<Vec<u64>>>,
    shared: Arc<Mutex<Vec<u64>>>,
    cursor: harmos_runtime::storage::Cursor,
}

#[derive(harmos_runtime::Described, Clone, Serialize, Deserialize)]
struct Add {
    amount: i64,
}
impl Add {
    pub const ENTRY: harmos_runtime::state::TransactionEntry<i64, Self> = harmos_runtime::state::TransactionEntry {
        undo: harmos_runtime::state::Undo::Barrier,
        ..harmos_runtime::state::TransactionEntry::new("shape.add")
    };
}

#[derive(harmos_runtime::Described, Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Observed {
    before: i64,
}

#[derive(harmos_runtime::Described, Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Changed {
    before: String,
}

#[derive(harmos_runtime::Row)]
#[serde(crate = "harmos_runtime::__private::serde")]
#[derive(Clone, Debug, Default, PartialEq, harmos_runtime::__private::serde::Serialize, harmos_runtime::__private::serde::Deserialize)]
struct Sample {
    value: u64,
}

#[derive(harmos_runtime::Message, Clone, Debug, Default, Serialize, Deserialize)]
struct PluginObject {
    id: String,
    value: u64,
}

#[derive(harmos_runtime::Message, Clone, Debug, Default, Serialize, Deserialize)]
struct NewPluginObject {
    id: String,
    value: String,
}

/* === Enums === */

#[derive(Clone)]
enum Changes {
    Add(Add),
}
impl From<Add> for Changes {
    fn from(value: Add) -> Self {
        Self::Add(value)
    }
}
impl harmos_runtime::state::Transaction<i64> for Changes {
    type Error = std::convert::Infallible;
    fn check(&self, state: &i64) -> std::result::Result<(), Self::Error> {
        match self {
            Self::Add(value) => harmos_runtime::state::Transaction::check(value, state),
        }
    }
    fn apply(&self, state: &mut i64) {
        match self {
            Self::Add(value) => harmos_runtime::state::Transaction::apply(value, state),
        }
    }
    fn records(&self, state: &i64, records: &mut harmos_runtime::state::Records) {
        match self {
            Self::Add(value) => harmos_runtime::state::Transaction::records(value, state, records),
        }
    }
}
impl harmos_runtime::state::CatalogCodec for Changes {
    fn identify(&self) -> (harmos_runtime::DefinitionId, u32) {
        match self {
            Self::Add(_) => Add::ENTRY.definition(),
        }
    }
    fn encode<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Add(value) => serde::Serialize::serialize(value, serializer),
        }
    }
}
fn changes_state_catalog() -> harmos_runtime::state::StateCatalog<i64, Changes> {
    harmos_runtime::state::StateCatalog {
        entries: vec![harmos_runtime::state::StateEntry::of(Add::ENTRY, Changes::Add, |value| {
            let Changes::Add(value) = value;
            Some(value)
        })],
    }
}

#[derive(Clone)]
enum Facts {
    Observed(Observed),
}
impl From<Observed> for Facts {
    fn from(value: Observed) -> Self {
        Self::Observed(value)
    }
}
impl harmos_runtime::state::CatalogCodec for Facts {
    fn identify(&self) -> (harmos_runtime::DefinitionId, u32) {
        match self {
            Self::Observed(_) => <Observed as harmos_runtime::state::Record>::ENTRY.definition(),
        }
    }
    fn encode<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Observed(value) => serde::Serialize::serialize(value, serializer),
        }
    }
}
fn facts_registry() -> harmos_runtime::state::RecordRegistry<Facts> {
    harmos_runtime::state::RecordRegistry {
        entries: vec![harmos_runtime::state::RegistryEntry::of(
            <Observed as harmos_runtime::state::Record>::ENTRY,
            Facts::Observed,
            |value| {
                let Facts::Observed(value) = value;
                Some(value)
            },
        )],
    }
}

#[derive(Clone)]
enum NewFacts {
    Changed(Changed),
}
impl From<Changed> for NewFacts {
    fn from(value: Changed) -> Self {
        Self::Changed(value)
    }
}
impl harmos_runtime::state::CatalogCodec for NewFacts {
    fn identify(&self) -> (harmos_runtime::DefinitionId, u32) {
        match self {
            Self::Changed(_) => <Changed as harmos_runtime::state::Record>::ENTRY.definition(),
        }
    }
    fn encode<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Changed(value) => serde::Serialize::serialize(value, serializer),
        }
    }
}
fn new_facts_registry() -> harmos_runtime::state::RecordRegistry<NewFacts> {
    harmos_runtime::state::RecordRegistry {
        entries: vec![harmos_runtime::state::RegistryEntry::of(
            <Changed as harmos_runtime::state::Record>::ENTRY,
            NewFacts::Changed,
            |value| {
                let NewFacts::Changed(value) = value;
                Some(value)
            },
        )],
    }
}

fn plugin_objects_catalog() -> harmos_domain::model::storage::ObjectCatalog {
    harmos_domain::model::storage::ObjectCatalog {
        entries: vec![harmos_domain::model::storage::ObjectDefinition::of::<PluginObject>()],
    }
}

fn new_plugin_objects_catalog() -> harmos_domain::model::storage::ObjectCatalog {
    harmos_domain::model::storage::ObjectCatalog {
        entries: vec![harmos_domain::model::storage::ObjectDefinition::of::<NewPluginObject>()],
    }
}

fn stored_plugin_objects_catalog() -> harmos_domain::model::storage::ObjectCatalog {
    harmos_domain::model::storage::ObjectCatalog {
        entries: vec![
            harmos_domain::model::storage::ObjectDefinition::of::<PluginObject>(),
            harmos_domain::model::storage::ObjectDefinition::of::<NewPluginObject>(),
        ],
    }
}

/* === Implementations === */

impl harmos_runtime::streams::StreamRow for Sample {
    const ENTRY: harmos_runtime::StreamEntry<Self> = harmos_runtime::StreamEntry {
        label: "Samples",
        ..harmos_runtime::StreamEntry::new("shape.samples", 4)
    };
}

impl harmos_runtime::state::Record for Observed {
    const ENTRY: harmos_runtime::state::RecordEntry<Self> = harmos_runtime::state::RecordEntry::new("shape.observed");
}

impl harmos_domain::Superseded for Observed {
    type Next = Changed;
    fn upgrade(self) -> harmos_domain::Result<Changed> {
        Ok(Changed { before: self.before.to_string() })
    }
}

impl harmos_runtime::state::Record for Changed {
    const ENTRY: harmos_runtime::state::RecordEntry<Self> = harmos_runtime::state::RecordEntry::new("shape.observed");
}

impl Identified for PluginObject {
    const ID: &'static str = "plugin.document";
}

impl StoredObject for PluginObject {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::Latest;

    fn key(&self) -> &String {
        &self.id
    }
}

impl Identified for NewPluginObject {
    const ID: &'static str = "plugin.document";
}

impl StoredObject for NewPluginObject {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::Latest;

    fn key(&self) -> &String {
        &self.id
    }
}

impl harmos_runtime::storage::StreamConsumer<Model<false>> for Recording {
    fn resume(&self) -> harmos_runtime::storage::Cursor {
        self.cursor
    }
    fn selections(&self) -> Vec<harmos_runtime::streams::Definition> {
        vec![Sample::definition()]
    }
    async fn drain(&mut self, batch: harmos_runtime::storage::Batch<Model<false>>) -> harmos_runtime::storage::Cursor {
        self.borrowed.lock().unwrap().extend(batch.select::<Sample>().map(|row| row.value.value));
        self.shared.lock().unwrap().extend(batch.select_shared::<Sample>().map(|row| row.value.value));
        self.cursor = batch.reaches();
        self.cursor
    }
}

impl Lifecycle for Model<false> {
    type Config = ();
    type Error = std::convert::Infallible;
    type Context = Startup<Self>;
    async fn prepare(_: (), _: &mut Setup<Self>) -> Result<Self, Self::Error> {
        Ok(Self)
    }
}

impl Lifecycle for Model<true> {
    type Config = ();
    type Error = std::convert::Infallible;
    type Context = Startup<Self>;
    async fn prepare(_: (), _: &mut Setup<Self>) -> Result<Self, Self::Error> {
        Ok(Self)
    }
}

impl Application for Model<false> {
    type State = i64;
    type Transaction = Changes;
    type Record = Facts;
}

impl Application for Model<true> {
    type State = i64;
    type Transaction = Changes;
    type Record = NewFacts;
}

impl Transaction<i64> for Add {
    type Error = std::convert::Infallible;
    fn check(&self, _: &i64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn records(&self, state: &i64, out: &mut harmos_runtime::state::Records) {
        out.push(Observed { before: *state }).unwrap();
    }
    fn apply(&self, state: &mut i64) {
        *state += self.amount;
    }
}

/* === Public Functions === */

fn stream_definitions() -> Vec<harmos_runtime::streams::Definition> {
    vec![<Sample as harmos_runtime::streams::StreamRow>::ENTRY.build().unwrap()]
}

/* === Private Functions === */

fn managed(snapshot: bool) -> harmos_runtime::config::ManagedStorageSettings {
    harmos_runtime::config::ManagedStorageSettings {
        replay: harmos_runtime::storage::ReadLimits {
            rows: NonZeroUsize::new(16).unwrap(),
            bytes: NonZeroUsize::new(64 * 1024).unwrap(),
        },
        capture: harmos_runtime::storage::ReadLimits {
            rows: NonZeroUsize::new(16).unwrap(),
            bytes: NonZeroUsize::new(64 * 1024).unwrap(),
        },
        journal_tail: 1,
        snapshots: snapshot.then(|| SnapshotPolicy {
            schema: crate::storage::schema(),
            every: NonZeroU64::new(100).unwrap(),
            max_bytes: NonZeroUsize::new(64 * 1024).unwrap(),
            superseded: Vec::new(),
        }),
    }
}

async fn original(storage: &StorageManager, snapshot: bool) -> Runtime<Model<false>> {
    Runtime::<Model<false>>::start_with(0, (), |setup| {
        setup
            .settings()
            .storage(storage)
            .register(changes_state_catalog())
            .register(facts_registry())
            .register(stream_definitions())
            .managed_storage(managed(snapshot));
    })
    .await
    .unwrap()
}

fn plugin_storage(
    catalog: ObjectCatalog, data: &Arc<crate::storage::Backend>, recovery: &Arc<harmos_storage::memory::RecoveryBackend>,
) -> StorageManager {
    let backends = harmos_runtime::storage::StorageBackends {
        primary: data.clone(),
        state: recovery.clone(),
    };
    StorageManager::with_catalog(catalog, backends, crate::storage::config()).unwrap()
}

async fn plugin_runtime(storage: &StorageManager, snapshot: bool) -> Runtime<Model<false>> {
    let mut settings = managed(snapshot);
    settings.journal_tail = 16;
    Runtime::<Model<false>>::start_with(0, (), |setup| {
        setup.settings().storage(storage).register(changes_state_catalog()).register(facts_registry()).managed_storage(settings);
    })
    .await
    .unwrap()
}

async fn historical_plugin_values(storage: &StorageManager, schema: &harmos_runtime::storage::SchemaKey) {
    use arrow_array::{StructArray, UInt64Array};
    use harmos_query::QueryArrow;
    use harmos_runtime::storage::query::{ObjectSelection, ObjectVersions, RecordSelection, RowSlice, Source};

    for source in [
        Source::Records(RecordSelection {
            schema: schema.clone(),
            scope: None,
            item: None,
            source_start: None,
            source_end: None,
            any_revision: false,
        }),
        Source::Objects(ObjectSelection {
            schema: Some(schema.clone()),
            key: None,
            versions: ObjectVersions::Revisions,
            any_revision: false,
        }),
    ] {
        let mut reader = storage
            .query(harmos_domain::model::storage::query::Query {
                merge: None,
                at: storage.get_saved_position(),
                source,
                transforms: vec![],
                slice: RowSlice::default(),
            })
            .await
            .unwrap();
        let mut values = Vec::new();
        while let Some(output) = reader.next().await.unwrap() {
            if let QueryArrow::Batch(batch) = output {
                let payload = batch.as_record_batch().column_by_name("payload").unwrap().as_any().downcast_ref::<StructArray>().unwrap();
                let column = payload.column_by_name("value").unwrap().as_any().downcast_ref::<UInt64Array>().unwrap();
                values.extend(column.values().iter().copied());
            }
        }
        assert_eq!(values, [41]);
    }
}

/* === Tests === */

#[tokio::test]
async fn plugin_history_survives_shape_change_and_absence_on_one_root() {
    use harmos_runtime::schema::Described;
    use harmos_runtime::state::{FactSource, SystemFact};
    use harmos_runtime::storage::{ObjectVersion, RecordInput};
    use harmos_runtime::{Identifier, Message};

    for snapshot in [false, true] {
        // Write Plugin History And Host State.
        let data = Arc::new(crate::storage::Backend::with_catalog(stored_plugin_objects_catalog(), crate::storage::history()));
        let recovery = Arc::new(harmos_storage::memory::RecoveryBackend::new(crate::storage::history()));
        let disk = plugin_storage(plugin_objects_catalog(), &data, &recovery);
        let runtime = plugin_runtime(&disk, snapshot).await;
        let value = PluginObject { id: "document".into(), value: 41 };
        let receipt = disk.write_object(&value).await.unwrap();
        let encoded = plugin_objects_catalog().encode(&value, NonZeroUsize::new(4096).unwrap()).unwrap();
        let schema = encoded.schema;
        disk.append_records(vec![RecordInput {
            schema: schema.clone(),
            scope: None,
            item: Identifier::new("plugin-row").unwrap(),
            source: None,
            source_time: None,
            payload: Message::encode(&value),
        }])
        .await
        .unwrap();
        disk.flush().await.unwrap();
        let old = SystemFact::encode(FactSource::Sidecar("probe".into()), "reading".into(), &value).unwrap();
        runtime.records.publish_system(old.clone()).await.unwrap();
        runtime.state.commit(Add { amount: 7 }).await.unwrap();
        crate::support::app::stop(&runtime).await.unwrap();

        // Reopen With The Changed Plugin Definition And Write Current State.
        let disk = plugin_storage(new_plugin_objects_catalog(), &data, &recovery);
        let runtime = plugin_runtime(&disk, snapshot).await;
        let history = runtime.state.query::<SystemFact>(Position::ORIGIN).await.collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(history[0].value, old);
        let written = history[0].value.schema().unwrap();
        let graph = harmos_runtime::schema::graph::Schema::from_declaration(PluginObject::DEFINITION, &Default::default()).unwrap();
        assert_eq!(written, &graph);
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&history[0].value.payload).unwrap()["value"], 41);
        let current = NewPluginObject {
            id: value.id.clone(),
            value: "current".into(),
        };
        assert_ne!(PluginObject::definition().1, NewPluginObject::definition().1);
        // A Typed Read Must Never Interpret Old Bytes As The New Definition.
        assert!(disk.get_object::<NewPluginObject>(&value.id, ObjectVersion::Exact(receipt.version)).await.is_err());
        disk.write_object(&current).await.unwrap();
        disk.write_object(&NewPluginObject {
            id: value.id.clone(),
            value: "latest".into(),
        })
        .await
        .unwrap();
        disk.flush().await.unwrap();
        assert_eq!(disk.get_object::<NewPluginObject>(&value.id, ObjectVersion::Latest).await.unwrap().unwrap().value.value, "latest");
        let next = SystemFact::encode(FactSource::Sidecar("probe".into()), "reading".into(), &current).unwrap();
        assert_ne!(old.identify().1, next.identify().1);
        runtime.records.publish_system(next.clone()).await.unwrap();
        historical_plugin_values(&disk, &schema).await;
        crate::support::app::stop(&runtime).await.unwrap();

        // Reopen Without Any Plugin Object Catalog Or Installed Plugin.
        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let runtime = plugin_runtime(&disk, snapshot).await;
        historical_plugin_values(&disk, &schema).await;
        assert_eq!(disk.lookup_schema(&schema).await.unwrap().schema.as_ref(), &graph);
        let history = runtime.state.query::<SystemFact>(Position::ORIGIN).await.collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(history.into_iter().map(|entry| entry.value).collect::<Vec<_>>(), [old, next]);
        assert_eq!(runtime.state.state().read(|state| *state).await.unwrap().value, 7);
        crate::support::app::stop(&runtime).await.unwrap();

        // The Same Root Still Refuses A Changed Host Record Definition.
        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let result = Runtime::<Model<true>>::start_with(0, (), |setup| {
            setup
                .settings()
                .storage(&disk)
                .register(changes_state_catalog())
                .register(new_facts_registry())
                .managed_storage(managed(snapshot));
        })
        .await;
        let error = match result {
            Ok(_) => panic!("changed host record was accepted"),
            Err(error) => crate::storage::state::incompatible(error),
        };
        assert!(error.to_string().contains(Observed::ID), "{error}");
        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let runtime = plugin_runtime(&disk, snapshot).await;
        historical_plugin_values(&disk, &schema).await;
        crate::support::app::stop(&runtime).await.unwrap();
    }
}

#[tokio::test]
async fn unchanged_shapes_restart_on_one_root() {
    for snapshot in [false, true] {
        let data = Arc::new(crate::storage::Backend::with_catalog(stored_plugin_objects_catalog(), crate::storage::history()));
        let recovery = Arc::new(harmos_storage::memory::RecoveryBackend::new(crate::storage::history()));
        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let runtime = original(&disk, snapshot).await;
        runtime.state.commit(Add { amount: 7 }).await.unwrap();
        runtime.records.publish(Observed { before: 7 }).await.unwrap();
        let expected = runtime.state.applied();
        crate::support::app::stop(&runtime).await.unwrap();

        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let runtime = original(&disk, snapshot).await;
        assert_eq!(runtime.state.state().read(|state| *state).await.unwrap().value, 7);
        assert_eq!(runtime.state.applied(), expected);
        let facts = runtime.state.query::<Facts>(Position(expected.0 - 1)).await.collect::<Result<Vec<_>, _>>().unwrap();
        assert!(matches!(&facts.last().unwrap().value, Facts::Observed(value) if value.before == 7));
        crate::support::app::stop(&runtime).await.unwrap();
    }
}

#[tokio::test]
async fn changed_record_shape_refuses_root_and_preserves_history() {
    assert_ne!(Observed::definition().1, Changed::definition().1);
    for snapshot in [false, true] {
        let data = Arc::new(crate::storage::Backend::with_catalog(stored_plugin_objects_catalog(), crate::storage::history()));
        let recovery = Arc::new(harmos_storage::memory::RecoveryBackend::new(crate::storage::history()));
        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let runtime = original(&disk, snapshot).await;
        runtime.records.publish(Observed { before: 3 }).await.unwrap();
        runtime.state.commit(Add { amount: 7 }).await.unwrap();
        runtime
            .records
            .publish_system(harmos_runtime::state::SystemFact::new(
                harmos_runtime::state::FactSource::Work("shape".into()),
                "tail".into(),
                vec![1],
            ))
            .await
            .unwrap();
        crate::support::app::stop(&runtime).await.unwrap();

        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let result = Runtime::<Model<true>>::start_with(0, (), |setup| {
            setup
                .settings()
                .storage(&disk)
                .register(changes_state_catalog())
                .register(new_facts_registry())
                .managed_storage(managed(snapshot));
        })
        .await;
        let error = match result {
            Ok(_) => panic!("changed shape was accepted"),
            Err(error) => error,
        };
        let physical = crate::storage::state::incompatible(error);
        let mut cause: &dyn std::error::Error = &physical;
        let refusal = loop {
            if let Some(refusal) = cause.downcast_ref::<DecodeError>() {
                break refusal;
            }
            cause = cause.source().expect("structured decode refusal");
        };
        assert!(matches!(refusal, DecodeError::UndeclaredVersion { id, version }
            if id.as_str() == Observed::ID && *version == Observed::definition().1));
        assert!(disk.status().closed);

        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let runtime = original(&disk, snapshot).await;
        assert_eq!(runtime.state.state().read(|state| *state).await.unwrap().value, 7);
        crate::support::app::stop(&runtime).await.unwrap();
    }
}

#[tokio::test]
async fn superseded_record_shape_upgrades_on_recovery() {
    for snapshot in [false, true] {
        let data = Arc::new(crate::storage::Backend::with_catalog(stored_plugin_objects_catalog(), crate::storage::history()));
        let recovery = Arc::new(harmos_storage::memory::RecoveryBackend::new(crate::storage::history()));
        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let runtime = original(&disk, snapshot).await;
        runtime.records.publish(Observed { before: 3 }).await.unwrap();
        runtime.state.commit(Add { amount: 7 }).await.unwrap();
        crate::support::app::stop(&runtime).await.unwrap();

        // The Released Record Shape Is Registered as Superseded, So Its Journal Entries Upgrade.
        let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
        let mut registry = new_facts_registry();
        registry.entries.push(RegistryEntry::superseded(<Observed as harmos_runtime::state::Record>::ENTRY));
        let runtime = Runtime::<Model<true>>::start_with(0, (), |setup| {
            setup.settings().storage(&disk).register(changes_state_catalog()).register(registry).managed_storage(managed(snapshot));
        })
        .await
        .expect("a superseded record shape opens the root");
        assert_eq!(runtime.state.state().read(|state| *state).await.unwrap().value, 7);
        runtime.records.publish(Changed { before: "new".into() }).await.unwrap();
        crate::support::app::stop(&runtime).await.unwrap();
    }
}

#[test]
fn superseded_records_restore_as_their_successor() {
    let mut registry = new_facts_registry();
    registry.entries.push(RegistryEntry::superseded(<Observed as harmos_runtime::state::Record>::ENTRY));
    registry.validate().unwrap();
    let (id, revision) = Observed { before: 9 }.identify();
    let encoded = serde_json::to_value(Observed { before: 9 }).unwrap();
    let Some(NewFacts::Changed(changed)) = registry.restore(&id, revision, &encoded).unwrap() else { panic!("upgraded record") };
    assert_eq!(changed, Changed { before: "9".into() });
    assert!(
        harmos_runtime::state::RecordRegistry::<Facts> {
            entries: vec![RegistryEntry::superseded(<Observed as harmos_runtime::state::Record>::ENTRY)]
        }
        .validate()
        .is_err()
    );
}

#[tokio::test]
async fn native_stream_round_trip_uses_shared_revision() {
    let data = Arc::new(crate::storage::Backend::with_catalog(stored_plugin_objects_catalog(), crate::storage::history()));
    let recovery = Arc::new(harmos_storage::memory::RecoveryBackend::new(crate::storage::history()));
    let disk = plugin_storage(ObjectCatalog::default(), &data, &recovery);
    let borrowed = Arc::new(Mutex::new(Vec::new()));
    let shared = Arc::new(Mutex::new(Vec::new()));
    let runtime = Runtime::<Model<false>>::start_with(0, (), |setup| {
        setup
            .settings()
            .storage(&disk)
            .register(changes_state_catalog())
            .register(facts_registry())
            .register(stream_definitions())
            .managed_storage(managed(false))
            .attach_streams(Recording {
                borrowed: borrowed.clone(),
                shared: shared.clone(),
                cursor: harmos_runtime::storage::Cursor::ORIGIN,
            });
    })
    .await
    .unwrap();
    runtime.streams.publish(Sample { value: 41 });
    let mut rows = runtime.streams.query::<Sample>(..).await.unwrap();
    assert_eq!(rows.next_back().unwrap().value.value, 41);
    let definition = Sample::definition();
    let revision = harmos_domain::schema::stream_revision(definition.schema(), definition.window()).unwrap();
    assert_eq!(definition.version(), revision);
    let stored = runtime.streams.definitions().into_iter().find(|item| item.id() == Sample::ID).unwrap();
    assert_eq!(stored.version(), revision);
    crate::support::app::stop(&runtime).await.unwrap();
    assert_eq!(*borrowed.lock().unwrap(), [41]);
    assert_eq!(*shared.lock().unwrap(), [41]);
}

#[test]
fn label_only_change_keeps_revision() {
    #[derive(harmos_runtime::Row)]
    #[serde(crate = "harmos_runtime::__private::serde")]
    #[derive(
        Clone, Debug, Default, PartialEq, harmos_runtime::__private::serde::Serialize, harmos_runtime::__private::serde::Deserialize,
    )]
    struct Relabelled {
        value: u64,
    }

    impl harmos_runtime::streams::StreamRow for Relabelled {
        const ENTRY: harmos_runtime::StreamEntry<Self> = harmos_runtime::StreamEntry {
            label: "Renamed Samples",
            ..harmos_runtime::StreamEntry::new("shape.samples", 4)
        };
    }

    #[derive(harmos_runtime::Message, Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
    struct LabelledRecord {
        #[row(label = "Previous Value")]
        before: i64,
    }

    impl harmos_runtime::state::Record for LabelledRecord {
        const ENTRY: harmos_runtime::state::RecordEntry<Self> = harmos_runtime::state::RecordEntry::new("shape.observed");
    }

    assert_eq!(Observed::definition().1, LabelledRecord::definition().1);
    assert_ne!(Sample::definition().metadata(), Relabelled::definition().metadata());
    assert_eq!(Sample::definition().version(), Relabelled::definition().version());
    let value = Observed { before: 9 };
    let (id, revision) = value.identify();
    let encoded = serde_json::to_value(&value).unwrap();
    assert!(facts_registry().restore(&id, revision, &encoded).unwrap().is_some());
    assert!(facts_registry().restore(&id, Changed::definition().1, &encoded).unwrap().is_none());
}
