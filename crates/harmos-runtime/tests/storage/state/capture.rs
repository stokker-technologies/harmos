/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroUsize;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
// Third Party Imports

// Local Imports
use crate::storage::Backend;
use crate::storage::RecoveryBackend;
use crate::storage::config;
use crate::storage::history;
use crate::storage::record;
use crate::storage::schema;
use harmos_runtime::storage::*;
use harmos_runtime::{Identifier, Runtime, state::Envelope, state::Position};

/* === Type Aliases === */

type Refusal = std::convert::Infallible;

/* === Structs === */

struct Model;

#[derive(harmos_runtime::Described, Clone, serde::Serialize, serde::Deserialize)]
struct Advance {
    panic: bool,
}
impl Advance {
    pub const ENTRY: harmos_runtime::state::TransactionEntry<u64, Self> = harmos_runtime::state::TransactionEntry {
        undo: harmos_runtime::state::Undo::Barrier,
        ..harmos_runtime::state::TransactionEntry::new("capture.advance")
    };
}

#[derive(harmos_runtime::Described, Clone, serde::Serialize, serde::Deserialize)]
struct Observed {
    before: u64,
}

struct Projection {
    calls: Arc<AtomicUsize>,
    duplicate: bool,
}

struct IncrementalProjection {
    calls: Arc<AtomicUsize>,
    data: Arc<Backend>,
    cancelled: Arc<AtomicBool>,
    cancel: bool,
}

struct Store {
    data: Arc<Backend>,
    recovery: Arc<RecoveryBackend>,
    calls: Arc<AtomicUsize>,
}

/* === Enums === */

#[derive(Clone)]
enum Transactions {
    Advance(Advance),
}
impl From<Advance> for Transactions {
    fn from(value: Advance) -> Self {
        Self::Advance(value)
    }
}
impl harmos_runtime::state::Transaction<u64> for Transactions {
    type Error = Refusal;
    fn check(&self, state: &u64) -> std::result::Result<(), Self::Error> {
        match self {
            Self::Advance(value) => harmos_runtime::state::Transaction::check(value, state),
        }
    }
    fn apply(&self, state: &mut u64) {
        match self {
            Self::Advance(value) => harmos_runtime::state::Transaction::apply(value, state),
        }
    }
    fn records(&self, state: &u64, records: &mut harmos_runtime::state::Records) {
        match self {
            Self::Advance(value) => harmos_runtime::state::Transaction::records(value, state, records),
        }
    }
}
impl harmos_runtime::state::CatalogCodec for Transactions {
    fn identify(&self) -> (harmos_runtime::DefinitionId, u32) {
        match self {
            Self::Advance(_) => Advance::ENTRY.definition(),
        }
    }
    fn encode<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Advance(value) => serde::Serialize::serialize(value, serializer),
        }
    }
}
fn transactions_state_catalog() -> harmos_runtime::state::StateCatalog<u64, Transactions> {
    harmos_runtime::state::StateCatalog {
        entries: vec![harmos_runtime::state::StateEntry::of(Advance::ENTRY, Transactions::Advance, |value| {
            let Transactions::Advance(value) = value;
            Some(value)
        })],
    }
}

#[derive(Clone)]
enum Records {
    Observed(Observed),
}
impl From<Observed> for Records {
    fn from(value: Observed) -> Self {
        Self::Observed(value)
    }
}
impl harmos_runtime::state::CatalogCodec for Records {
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
fn records_registry() -> harmos_runtime::state::RecordRegistry<Records> {
    harmos_runtime::state::RecordRegistry {
        entries: vec![harmos_runtime::state::RegistryEntry::of(
            <Observed as harmos_runtime::state::Record>::ENTRY,
            Records::Observed,
            |value| {
                let Records::Observed(value) = value;
                Some(value)
            },
        )],
    }
}

/* === Implementations === */

impl harmos_runtime::state::Record for Observed {
    const ENTRY: harmos_runtime::state::RecordEntry<Self> = harmos_runtime::state::RecordEntry::new("capture.observed");
}

impl harmos_runtime::Lifecycle for Model {
    type Config = ();
    type Error = std::convert::Infallible;
    type Context = harmos_runtime::Startup<Self>;

    async fn prepare(_: (), _: &mut harmos_runtime::Setup<Self>) -> std::result::Result<Self, Self::Error> {
        Ok(Self)
    }
}

impl harmos_runtime::Application for Model {
    type State = u64;
    type Transaction = Transactions;
    type Record = Records;
}

impl harmos_runtime::state::Transaction<u64> for Advance {
    type Error = Refusal;
    fn check(&self, _: &u64) -> std::result::Result<(), Refusal> {
        Ok(())
    }
    fn records(&self, state: &u64, out: &mut harmos_runtime::state::Records) {
        out.push(Observed { before: *state }).unwrap();
    }
    fn apply(&self, state: &mut u64) {
        assert!(!self.panic, "deliberate mutation panic");
        *state += 1;
    }
}

impl RecordProjection for Projection {
    fn project<'a>(
        &'a self, entry: &'a Envelope<&serde_json::Value>, output: &'a mut ProjectedRecords<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = harmos_runtime::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let bytes = serde_json::to_vec(entry).unwrap();
            let item = Identifier::new(format!("record-{}", entry.position.0)).unwrap();
            output.push(record(&schema(), &item, &bytes)).await?;
            if self.duplicate {
                // Ignoring a producer error must never admit half of a projection.
                let _ = output.push(record(&schema(), &item, &bytes)).await;
            }
            Ok(())
        })
    }
}

impl RecordProjection for IncrementalProjection {
    fn project<'a>(
        &'a self, _: &'a Envelope<&serde_json::Value>, output: &'a mut ProjectedRecords<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = harmos_runtime::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            // Two JSON-Encoded Records Fit Before The Partial Group Must Refuse.
            let payload = vec![0; 50 * 1024];
            for index in 0..4 {
                let item = Identifier::new(format!("projected-{index}")).unwrap();
                let key = schema();
                let input = record(&key, &item, &payload);
                if self.cancel && index == 1 {
                    tokio::select! {
                        biased;
                        result = output.push(input) => panic!("capacity must wait: {result:?}"),
                        _ = self.data.control.write_entered.notified() => {}
                    }
                    self.cancelled.store(true, Ordering::SeqCst);
                    // Abandon the pending push and ignore it: the sink must
                    // still refuse the complete transaction, including record 0.
                    return Ok(());
                }
                output.push(input).await?;
            }
            Ok(())
        })
    }
}

impl Store {
    fn new() -> Self {
        Self {
            data: Arc::new(Backend::new(history())),
            recovery: Arc::new(RecoveryBackend::new(history())),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }
    fn manager(&self, config: StorageSettings) -> StorageManager {
        StorageManager::new(
            StorageBackends {
                primary: self.data.clone(),
                state: self.recovery.clone(),
            },
            config,
        )
        .unwrap()
    }
    async fn boot(&self, storage: &StorageManager, capture: ReadLimits, duplicate: bool) -> Runtime<Model> {
        crate::support::app::start::<Model>(0, (), |setup| {
            setup
                .settings()
                .storage(storage)
                .register(transactions_state_catalog())
                .register(records_registry())
                .managed_storage(harmos_runtime::config::ManagedStorageSettings {
                    replay: limits(1, 64 * 1024),
                    capture,
                    snapshots: None,
                    journal_tail: 1,
                })
                .store_records(Projection { calls: self.calls.clone(), duplicate });
        })
        .await
        .unwrap()
    }
    async fn ready(&self, storage: &StorageManager) {
        storage
            .write_schema(
                schema(),
                harmos_runtime::schema::graph::Schema {
                    representations: Default::default(),
                    root: 0,
                    definitions: vec![vec![]],
                },
            )
            .await
            .unwrap();
        storage.flush().await.unwrap();
    }
}

/* === Private Functions === */

fn limits(rows: usize, bytes: usize) -> ReadLimits {
    ReadLimits {
        rows: NonZeroUsize::new(rows).unwrap(),
        bytes: NonZeroUsize::new(bytes).unwrap(),
    }
}

// Captured Payloads Are Opaque Bytes; Inspect The Backend's Durable Records.
async fn read(store: &Store) -> Vec<StoredRecord> {
    store.data.records.lock().unwrap().values().cloned().collect()
}

#[tokio::test]
async fn capture_never_replays() {
    let store = Store::new();
    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    for _ in 0..4 {
        runtime.state.commit(Advance { panic: false }).await.unwrap();
    }
    runtime.records.publish(Observed { before: 4 }).await.unwrap();
    assert_eq!(store.calls.load(Ordering::SeqCst), 5);
    assert!(read(&store).await.is_empty());
    storage.flush_recovery().await.unwrap();
    assert_eq!(runtime.state.stored(), Position(9));
    assert_eq!(storage.status().saved.sequence, 6);
    assert_eq!(read(&store).await.len(), 5);
    storage.flush().await.unwrap();
    let captured = read(&store).await;
    assert_eq!(captured.len(), 5);
    let entry: Envelope<serde_json::Value> = serde_json::from_slice(&captured[0].payload).unwrap();
    assert_eq!(entry.position, Position(2));
    assert_eq!(entry.metadata.commit, Some((Position(1), Position(2))));
    assert_eq!(entry.payload["before"], 0);
    crate::support::app::stop(&runtime).await.unwrap();

    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    assert_eq!(runtime.state.state().read(|value| *value).await.unwrap().value, 4);
    assert_eq!(store.calls.load(Ordering::SeqCst), 5);
    assert_eq!(read(&store).await, captured);
    runtime.state.commit(Advance { panic: false }).await.unwrap();
    assert_eq!(read(&store).await.len(), 5);
    storage.flush().await.unwrap();
    assert_eq!(read(&store).await.len(), 6);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn capture_overflow_refuses() {
    for budget in [limits(1, 16 * 1024), limits(4, 1)] {
        let store = Store::new();
        let storage = store.manager(config());
        let runtime = store.boot(&storage, budget, true).await;
        store.ready(&storage).await;
        assert!(runtime.state.commit(Advance { panic: false }).await.is_err());
        assert_eq!(runtime.state.state().read(|value| *value).await.unwrap().value, 0);
        assert_eq!(storage.status().accepted.sequence, 1);
        assert_eq!(storage.status().recovery_accepted.sequence, 0);
        assert_eq!(storage.status().pending_bytes, 0);
        assert_eq!(storage.status().pending_batches, 0);
        crate::support::app::stop(&runtime).await.unwrap();
    }
}

#[tokio::test]
async fn capture_awaits_capacity() {
    let store = Store::new();
    let mut config = config();
    config.request.max_pending_write_batches = NonZeroUsize::new(2).unwrap();
    let storage = store.manager(config);
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    store.data.control.block_write.store(true, Ordering::SeqCst);
    runtime.state.commit(Advance { panic: false }).await.unwrap();
    let next = runtime.state.commit(Advance { panic: false });
    tokio::pin!(next);
    tokio::select! {
        result = &mut next => panic!("capacity must block: {result:?}"),
        _ = store.data.control.write_entered.notified() => {}
    }
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert_eq!(runtime.state.state().read(|value| *value).await.unwrap().value, 1);
    assert_eq!(storage.status().pending_batches, 2);
    store.data.control.block_write.store(false, Ordering::SeqCst);
    store.data.control.write_release.notify_one();
    next.await.unwrap();
    assert_eq!(store.calls.load(Ordering::SeqCst), 2);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn panic_releases_reservation() {
    let store = Store::new();
    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    assert!(runtime.state.commit(Advance { panic: true }).await.is_err());
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert_eq!(storage.status().accepted.sequence, 1);
    assert_eq!(storage.status().recovery_accepted.sequence, 0);
    assert_eq!(storage.status().pending_bytes, 0);
    assert_eq!(storage.status().pending_batches, 0);
    assert!(store.data.records.lock().unwrap().is_empty());
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn primary_stop_retries() {
    let store = Store::new();
    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    runtime.state.commit(Advance { panic: false }).await.unwrap();
    store.data.control.flush_failures.store(1, Ordering::SeqCst);
    assert!(crate::support::app::stop(&runtime).await.is_err());
    crate::support::app::stop(&runtime).await.unwrap();
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert_eq!(store.data.records.lock().unwrap().len(), 1);
    assert_eq!(store.recovery.entries.lock().unwrap().len(), 1);
    assert_eq!(storage.status().saved.sequence, 2);
    assert_eq!(storage.status().recovery_saved.sequence, 1);
}

#[tokio::test]
async fn capture_requires_managed() {
    assert!(
        crate::support::app::start::<Model>(0, (), |setup| {
            setup.settings().store_records(Projection {
                calls: Arc::new(AtomicUsize::new(0)),
                duplicate: false,
            });
        })
        .await
        .is_err()
    );
}

#[tokio::test]
async fn undersized_queue_refuses() {
    let store = Store::new();
    let mut config = config();
    config.request.max_pending_write_batches = NonZeroUsize::new(1).unwrap();
    let storage = store.manager(config);
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    assert!(runtime.state.commit(Advance { panic: false }).await.is_err());
    assert_eq!(store.calls.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.state.applied(), Position::ORIGIN);
    assert_eq!(storage.status().accepted.sequence, 1);
    assert_eq!(storage.status().recovery_accepted.sequence, 0);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn primary_failure_halts() {
    let store = Store::new();
    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    store.data.control.failures.store(1, Ordering::SeqCst);
    runtime.state.commit(Advance { panic: false }).await.unwrap();
    assert!(storage.flush().await.is_err());
    assert!(runtime.state.commit(Advance { panic: false }).await.is_err());
    assert_eq!(runtime.state.state().read(|value| *value).await.unwrap().value, 1);
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    assert_eq!(storage.status().recovery_saved.sequence, 0);
    crate::support::app::stop(&runtime).await.unwrap();
    assert_eq!(store.data.records.lock().unwrap().len(), 1);
    assert_eq!(store.recovery.entries.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn reconciliation_saves_capture() {
    let store = Store::new();
    let storage = store.manager(config());
    let observed = Arc::new(tokio::sync::Notify::new());
    let notify = observed.clone();
    let check = storage.clone();
    let runtime = crate::support::app::start::<Model>(0, (), |setup| {
        setup
            .settings()
            .storage(&storage)
            .register(transactions_state_catalog())
            .register(records_registry())
            .managed_storage(harmos_runtime::config::ManagedStorageSettings {
                replay: limits(1, 64 * 1024),
                capture: limits(4, 16 * 1024),
                snapshots: None,
                journal_tail: 1024,
            })
            .store_records(Projection {
                calls: store.calls.clone(),
                duplicate: false,
            })
            .reconcile(|_, storage| async move {
                storage
                    .write_schema(
                        schema(),
                        harmos_runtime::schema::graph::Schema {
                            representations: Default::default(),
                            root: 0,
                            definitions: vec![vec![]],
                        },
                    )
                    .await?;
                Ok(())
            })
            .service("producer", move |context: harmos_runtime::services::ServiceContext<Model>| {
                let check = check.clone();
                let notify = notify.clone();
                async move {
                    assert_eq!(check.status().saved.sequence, 1);
                    context.records().publish(Observed { before: 0 }).await.unwrap();
                    notify.notify_one();
                    Ok::<(), std::io::Error>(())
                }
            });
    })
    .await
    .unwrap();
    observed.notified().await;
    assert!(read(&store).await.is_empty());
    storage.flush().await.unwrap();
    assert_eq!(read(&store).await.len(), 1);
    assert_eq!(store.calls.load(Ordering::SeqCst), 1);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn capture_coalesces_writes() {
    let store = Store::new();
    let mut config = config();
    config.request.max_pending_write_batches = NonZeroUsize::new(4096).unwrap();
    let storage = store.manager(config);
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    store.data.control.write_sizes.lock().unwrap().clear();
    store.recovery.control.write_sizes.lock().unwrap().clear();
    for index in 0..2000 {
        runtime.state.commit(Advance { panic: false }).await.unwrap();
        if (index + 1) % 32 == 0 {
            storage.flush().await.unwrap();
            storage.flush_recovery().await.unwrap();
        }
    }
    storage.flush().await.unwrap();
    storage.flush_recovery().await.unwrap();

    assert_eq!(store.data.records.lock().unwrap().len(), 2000);
    assert_eq!(runtime.state.stored(), Position(4000));
    assert_eq!(storage.status().pending_bytes, 0);
    for control in [&store.data.control, &store.recovery.control] {
        let sizes = control.write_sizes.lock().unwrap();
        assert!(sizes.len() < 100, "uncoalesced backend calls: {}", sizes.len());
        assert!(sizes.iter().all(|size| *size <= 64));
        assert!(control.writes.lock().unwrap().windows(2).all(|pair| pair[0] < pair[1]));
    }
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn recovery_failure_retries() {
    let store = Store::new();
    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    for _ in 0..20 {
        runtime.state.commit(Advance { panic: false }).await.unwrap();
    }
    let admitted = storage.status().pending_bytes;
    store.recovery.control.block_write.store(true, Ordering::SeqCst);
    let flushing = storage.clone();
    let flushing = tokio::spawn(async move { flushing.flush_recovery().await });
    store.recovery.control.write_entered.notified().await;
    let attempting = storage.status().pending_bytes;
    assert!(attempting > 0);
    assert!(attempting <= config().request.max_pending_write_bytes.get());
    assert_eq!(storage.status().saved.sequence, 21);
    assert_eq!(store.data.records.lock().unwrap().len(), 20);
    store.recovery.control.failures.store(1, Ordering::SeqCst);
    store.recovery.control.block_write.store(false, Ordering::SeqCst);
    store.recovery.control.write_release.notify_one();
    assert!(flushing.await.unwrap().is_err());
    // The Retry Retains Exactly The Accepted Write Payload.
    assert_eq!(storage.status().pending_bytes, attempting);
    assert!(storage.status().pending_bytes <= admitted);
    storage.flush().await.unwrap();
    storage.flush_recovery().await.unwrap();
    assert_eq!(store.calls.load(Ordering::SeqCst), 20);
    assert_eq!(store.data.records.lock().unwrap().len(), 20);
    assert_eq!(store.recovery.entries.lock().unwrap().len(), 20);
    assert_eq!(storage.status().pending_bytes, 0);
    let writes = store.data.control.write_sizes.lock().unwrap().clone();
    assert_eq!(writes.iter().filter(|size| **size == 20).count(), 1);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn flush_skips_recovery() {
    let store = Store::new();
    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    store.ready(&storage).await;
    for _ in 0..20 {
        runtime.state.commit(Advance { panic: false }).await.unwrap();
    }
    store.recovery.control.block_write.store(true, Ordering::SeqCst);
    let saved = tokio::select! {
        saved = storage.flush() => saved.unwrap(),
        _ = store.recovery.control.write_entered.notified() => {
            panic!("a primary-only barrier must not wait for recovery I/O")
        }
    };
    assert_eq!(saved.sequence, 21);
    assert_eq!(storage.status().recovery_saved.sequence, 0);
    assert_eq!(storage.status().pending_batches, 20);
    assert_eq!(runtime.state.stored(), Position(0));
    store.recovery.control.block_write.store(false, Ordering::SeqCst);
    storage.flush_recovery().await.unwrap();
    assert_eq!(runtime.state.stored(), Position(40));
    assert_eq!(storage.status().pending_bytes, 0);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn capture_reserves_actual() {
    let store = Store::new();
    let mut policy = config();
    policy.request.max_pending_write_bytes = NonZeroUsize::new(512 * 1024).unwrap();
    let storage = store.manager(policy);
    let runtime = store.boot(&storage, limits(4, 4 * 1024 * 1024), false).await;
    store.ready(&storage).await;

    for _ in 0..4 {
        runtime.state.commit(Advance { panic: false }).await.unwrap();
    }
    assert_eq!(store.calls.load(Ordering::SeqCst), 4);
    assert_eq!(storage.cursor_accepted().sequence, 5);
    assert_eq!(storage.get_saved_position().sequence, 1);
    assert!(storage.status().pending_bytes < 32 * 1024);
    assert_eq!(runtime.state.state().read(|value| *value).await.unwrap().value, 4);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn partial_projection_refused() {
    for cancel in [false, true] {
        let store = Store::new();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut policy = config();
        policy.request.max_pending_write_bytes = NonZeroUsize::new(256 * 1024).unwrap();
        let storage = store.manager(policy);
        let runtime = crate::support::app::start::<Model>(0, (), |setup| {
            setup
                .settings()
                .storage(&storage)
                .register(transactions_state_catalog())
                .register(records_registry())
                .managed_storage(harmos_runtime::config::ManagedStorageSettings {
                    replay: limits(1, 64 * 1024),
                    capture: limits(8, 4 * 1024 * 1024),
                    snapshots: None,
                    journal_tail: 1024,
                })
                .store_records(IncrementalProjection {
                    calls: store.calls.clone(),
                    data: store.data.clone(),
                    cancelled: cancelled.clone(),
                    cancel,
                });
        })
        .await
        .unwrap();
        store.ready(&storage).await;
        if cancel {
            store.data.control.block_write.store(true, Ordering::SeqCst);
            let item = Identifier::new("already-accepted").unwrap();
            storage.append_records(vec![record(&schema(), &item, &vec![0; 50 * 1024])]).await.unwrap();
        }
        let accepted = storage.cursor_accepted();
        assert!(runtime.state.commit(Advance { panic: false }).await.is_err());
        assert_eq!(store.calls.load(Ordering::SeqCst), 1);
        assert_eq!(cancelled.load(Ordering::SeqCst), cancel);
        assert_eq!(runtime.state.state().read(|state| *state).await.unwrap().value, 0);
        assert_eq!(storage.cursor_accepted(), accepted);
        assert_eq!(storage.status().recovery_accepted.sequence, 0);
        store.data.control.block_write.store(false, Ordering::SeqCst);
        store.data.control.write_release.notify_one();
        storage.flush().await.unwrap();
        assert_eq!(storage.status().pending_bytes, 0);
        assert_eq!(storage.status().pending_batches, 0);
        crate::support::app::stop(&runtime).await.unwrap();
    }
}

#[tokio::test]
async fn registration_stores_schema() {
    use harmos_runtime::schema::{Described, Validator};

    #[derive(harmos_runtime::Message, Clone, Debug, Default)]
    struct Message {
        value: String,
    }

    let store = Store::new();
    let storage = store.manager(config());
    let runtime = store.boot(&storage, limits(4, 16 * 1024), false).await;
    let key = schema();
    let definition = runtime
        .records
        .register(
            "plugin",
            key.clone(),
            harmos_runtime::schema::graph::Schema::from_declaration(
                Message::DEFINITION,
                &harmos_runtime::config::SchemaSettings::default(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    runtime
        .records
        .clone()
        .register(
            "plugin",
            key.clone(),
            harmos_runtime::schema::graph::Schema::from_declaration(
                Message::DEFINITION,
                &harmos_runtime::config::SchemaSettings::default(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(runtime.state.applied(), Position::ORIGIN);
    storage.flush().await.unwrap();
    let mut reader = storage
        .query(harmos_domain::model::storage::query::Query {
            merge: None,
            at: storage.get_saved_position(),
            source: harmos_runtime::storage::query::Source::Schemas(harmos_runtime::storage::query::SchemaSelection {
                schema: Some(key.clone()),
            }),
            transforms: Vec::new(),
            slice: harmos_runtime::storage::query::RowSlice::default(),
        })
        .await
        .unwrap();
    let mut stored = Vec::new();
    while let Some(output) = reader.next().await.unwrap() {
        if let harmos_query::QueryArrow::Batch(batch) = output {
            let batch = batch.as_record_batch();
            let definitions = batch.column_by_name("definition").unwrap().as_any().downcast_ref::<arrow_array::BinaryArray>().unwrap();
            for row in 0..batch.num_rows() {
                stored.push(<harmos_runtime::schema::graph::Schema as harmos_runtime::Message>::decode(definitions.value(row)).unwrap());
            }
        }
    }
    assert_eq!(stored, vec![definition.graph().clone()]);
    let payload = harmos_runtime::Message::encode(&Message { value: "retained".into() });
    drop(definition);
    Validator::from_schema(&stored[0], &harmos_runtime::config::SchemaSettings::default()).unwrap().validate(&payload).unwrap();
    drop(reader);
    crate::support::app::stop(&runtime).await.unwrap();
}
