/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

mod admission;
mod arrow;
mod encoding;
mod lifecycle;
mod recovery;
mod shutdown;
mod state;
mod status;
mod writes;

/* === Re-Exports === */

pub use encoding::encoded_size;
pub(crate) use encoding::recovery_encoded_bound;

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

// Third Party Imports
use serde::Serialize;
use tokio::sync::watch;

// Local Imports
use super::admissions::Mutation;
use super::capacity::{Attempt, Refusal};
use super::queue::PendingQueue;
use super::receipts::{MutationValue, ReceiptState};
use super::state::{RecoveryEntry, RecoveryPage, RecoverySnapshot, StateBackend};
use super::worker::Worker;
use super::{
    ReadLimits, RecoveryPosition, SchemaKey, StorageBackend, StorageBackends, StorageBatch, StorageCursor, StorageFuture, StorageSchema,
    StorageSettings, StoredRecord, StoredRow,
};
use crate::execution::Execution;
use crate::{Error, Identifier, Result};
use harmos_domain::model::storage::{RecordInput, RecordWrite, StreamInput};

/* === Constants === */

const WORKER_NAME: &str = "harmos-storage";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug)]
pub struct StorageMetrics {
    pub accepted: StorageCursor,
    pub saved: StorageCursor,
    pub recovery_accepted: RecoveryPosition,
    pub recovery_saved: RecoveryPosition,
    pub pending_bytes: usize,

    pub pending_batches: usize,
    pub running: bool,
    pub closing: bool,
    pub closed: bool,
    pub failure: Option<Arc<Error>>,
}

pub struct StorageManager {
    pub(super) inner: Arc<Inner>,
}

pub(super) struct Inner {
    pub(super) execution: Execution,
    pub(super) measurement_admission: tokio::sync::Mutex<()>,
    pub(super) control_admission: tokio::sync::Mutex<()>,
    // FIFO Turn of File Mutations Waiting for the Shared Write Budget.
    pub(super) file_mutation_admission: tokio::sync::Mutex<()>,
    measurement_waiting: std::sync::atomic::AtomicUsize,
    control_waiting: std::sync::atomic::AtomicUsize,
    pub(super) object_writes: tokio::sync::Mutex<()>,
    pub(super) query_active: Arc<tokio::sync::Semaphore>,
    pub(super) query_pending: Arc<tokio::sync::Semaphore>,
    pub(super) settings: StorageSettings,
    pub(super) primary: Arc<dyn StorageBackend>,
    pub(super) content: Mutex<Option<Arc<dyn crate::ContentSource>>>,
    pub(super) recovery: Arc<dyn StateBackend>,
    pub(super) has_objects: bool,
    pub(super) catalog: super::ObjectCatalog,
    /// The Immutable Schemas of the Streams Appending Lately, Newest First, So Interleaved Streams Never Look Theirs Up Again.
    pub(super) sample_schemas: Mutex<Vec<StorageSchema>>,
    pub(super) state: Mutex<State>,
    pub(super) changed: watch::Sender<u64>,
    pub(super) lifecycle: tokio::sync::RwLock<Lifecycle>,
}

#[derive(Default)]
pub(super) struct Lifecycle {
    startup_complete: bool,
    primary_touched: bool,
    recovery_touched: bool,
    primary_open: bool,
    files_recovered: bool,
    receipts_recovered: bool,
    recovery_open: bool,
    primary_closed: bool,
    recovery_closed: bool,
    owner: Option<Box<dyn WorkerOwner>>,
}

pub(super) struct State {
    pub(super) execution: Execution,
    prefer_measurement: bool,
    pub(super) journal_required_data: StorageCursor,
    pub(super) reserved: usize,
    pub(super) reserved_batches: usize,
    pub(super) journal_limit: usize,
    pub(super) journal_saved: Option<watch::Sender<harmos_domain::state::Position>>,
    pub(super) status: StorageMetrics,
    pub(super) ready: bool,
    service_owner: Option<Arc<()>>,
    pub(super) next: u64,
    pub(super) persistence: crate::PersistenceWork,
    pub(super) queue: PendingQueue,

    pub(super) data_attempted: u64,
    pub(super) objects_pruned: u64,
    pub(super) objects_prune_owed: bool,
    pub(super) pruning_objects: bool,
    pub(super) recovery_written: Target,
    pub(super) data_accepted: Target,
    pub(super) recovery_accepted: Target,
    pub(super) data_flushed: u64,
    pub(super) recovery_flushed: u64,
    pub(super) data_request: Option<Target>,
    pub(super) recovery_request: Option<Target>,
    pub(super) retry: u64,
    pub(super) snapshots: BTreeMap<u64, super::snapshot::SnapshotState>,
    pub(super) followers: BTreeMap<u64, super::follow::Following>,
    pub(super) files: BTreeMap<u64, super::staging::FileState>,
    pub(super) receipts: super::receipts::Receipts,
    pub(super) persisting_receipts: bool,
    pub(super) definition_mutations: BTreeMap<super::MutationId, super::definitions::DefinitionPending>,
    pub(super) deletions: BTreeMap<super::MutationId, super::deletion::Deletion>,
    pub(super) file_cursor: u64,
    pub(super) finishing: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Target {
    pub(super) index: u64,
    pub(super) sequence: u64,
}

pub(super) struct Pending {
    pub(super) context: crate::execution::Context,
    pub(super) queued: Mutex<Option<tracing::Span>>,
    pub(super) journal: Option<harmos_domain::state::Position>,
    pub(super) index: u64,
    pub(super) bytes: usize,
    pub(super) encoded_bound: usize,
    pub(super) operation: Operation,
    accepted_at: std::time::Instant,
    pub(super) ready_at: std::sync::OnceLock<std::time::Instant>,
    selected: std::sync::atomic::AtomicBool,
}

struct Counter(usize);

struct Admission {
    inner: Arc<Inner>,
    active: bool,
}

struct WriteWaiter {
    inner: Arc<Inner>,
    measurement: bool,
}

/* === Enums === */

enum Admitted {
    Replayed(u64, Option<crate::receipts::Completion>),
    Reserved(u64, u64, u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Domain {
    Data,
    Recovery,
}

pub(super) enum Operation {
    Conditional(Arc<super::ObjectExchange>),
    Compound(Arc<crate::CompoundExchange>),
    Schema(StorageBatch<StorageSchema>),
    SetSchema(Arc<crate::SchemaExchange>),
    File(StorageBatch<super::FileReference>),
    Records(StorageBatch<StoredRecord>),
    ObjectGroup { schemas: StorageBatch<StorageSchema>, objects: StorageBatch<super::ObjectEntry>, bytes: usize },
    Stream(StorageBatch<StoredRow>),
    // Admission Holds One Append; Group Commit Joins Contiguous Appends From Every Stream.
    SampleColumns(Vec<Arc<crate::writes::SampleAppend>>),
    Recovery(StorageBatch<RecoveryEntry>),
    Snapshot(StorageBatch<RecoverySnapshot>),
}

/* === Traits === */

pub(crate) trait RecordWriteBytes {
    fn encoded_bytes(&self, history: &super::StoreHistory) -> Result<usize>;
}

pub trait WorkerOwner: Send + Sync {
    fn stop(&self) -> StorageFuture<'_, ()>;
}

/* === Implementations === */

impl Pending {
    pub(super) fn new(
        _inner: &Arc<Inner>, journal: Option<harmos_domain::state::Position>, index: u64, bytes: usize, encoded_bound: usize,
        operation: Operation,
    ) -> Self {
        Self {
            context: crate::execution::Context::current(),
            queued: Mutex::new(Some(tracing::debug_span!("storage.queue"))),
            journal,
            index,
            bytes,
            encoded_bound,
            operation,
            accepted_at: std::time::Instant::now(),
            ready_at: std::sync::OnceLock::new(),
            selected: std::sync::atomic::AtomicBool::new(false),
        }
    }
    pub(super) fn measure_selection(&self, work: &mut crate::PersistenceWork, now: std::time::Instant) {
        if self.operation.domain() != Domain::Data || self.selected.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let ready = *self.ready_at.get_or_init(|| now);
        work.cadence_wait.record(ready.saturating_duration_since(self.accepted_at));
        let ordered = now.saturating_duration_since(ready);
        work.ordered_wait.record(ordered);
        if self.bytes >= 1024 * 1024 {
            work.ordered_wait_large.record(ordered);
        } else {
            work.ordered_wait_small.record(ordered);
        }
    }
}

impl Clone for StorageManager {
    fn clone(&self) -> Self {
        Self { inner: self.inner.clone() }
    }
}

impl StorageManager {
    /// Construct an Unopened Session Over the Same Registered Backends.
    pub fn new_session(&self) -> Result<Self> {
        Self::with_catalog_execution(
            self.inner.catalog.clone(),
            StorageBackends {
                primary: self.inner.primary.clone(),
                state: self.inner.recovery.clone(),
            },
            self.inner.settings.clone(),
            self.inner.execution.clone(),
        )
    }

    /// Bind An Idle Storage Engine Before The Host Starts Its Worker.
    pub fn adopt_clock(&self, clock: &Execution) -> Result<()> {
        if self.inner.execution.same_source(clock) {
            return Ok(());
        }
        let mut state = self.inner.state.lock().unwrap();
        if state.status.running || state.ready || !state.receipts.is_empty() {
            return Err(Error::AlreadyRegistered {
                domain: "storage clock",
                name: "active engine".to_owned(),
            });
        }
        self.inner.execution.adopt(clock);
        state.receipts = super::receipts::Receipts::new(
            self.inner.settings.policy.mutation_retention,
            self.inner.settings.request.max_mutation_receipts,
            self.inner.execution.clone(),
        )?;
        Ok(())
    }

    pub fn clock(&self) -> &Execution {
        &self.inner.execution
    }
}

impl StorageManager {
    pub fn new(backends: StorageBackends, settings: StorageSettings) -> Result<Self> {
        Self::with_catalog(super::ObjectCatalog::new(), backends, settings)
    }

    pub fn with_catalog(catalog: super::ObjectCatalog, backends: StorageBackends, settings: StorageSettings) -> Result<Self> {
        Self::with_catalog_execution(catalog, backends, settings, Execution::default())
    }
    pub fn with_execution(backends: StorageBackends, settings: StorageSettings, execution: Execution) -> Result<Self> {
        Self::with_catalog_execution(super::ObjectCatalog::new(), backends, settings, execution)
    }
    #[tracing::instrument(name = "storage.manager.new", level = "debug", skip_all)]
    pub fn with_catalog_execution(
        catalog: super::ObjectCatalog, backends: StorageBackends, settings: StorageSettings, execution: Execution,
    ) -> Result<Self> {
        catalog.validate()?;
        settings.validate()?;
        let StorageBackends { primary, state: state_backend } = backends;
        open_layout(primary.as_ref())?;
        open_layout(state_backend.as_ref())?;
        primary.get_history().check(state_backend.get_history())?;
        let history = primary.get_history().clone();
        let position = StorageCursor { history: history.clone(), sequence: 0 };
        let recovery_position = RecoveryPosition { history, sequence: 0 };
        let receipts =
            super::receipts::Receipts::new(settings.policy.mutation_retention, settings.request.max_mutation_receipts, execution.clone())?;
        Ok(Self {
            inner: Arc::new(Inner {
                execution: execution.clone(),
                measurement_admission: tokio::sync::Mutex::new(()),
                control_admission: tokio::sync::Mutex::new(()),
                file_mutation_admission: tokio::sync::Mutex::new(()),
                measurement_waiting: std::sync::atomic::AtomicUsize::new(0),
                control_waiting: std::sync::atomic::AtomicUsize::new(0),
                object_writes: tokio::sync::Mutex::new(()),
                query_active: Arc::new(tokio::sync::Semaphore::new(settings.request.max_active_queries.get())),
                query_pending: Arc::new(tokio::sync::Semaphore::new(settings.request.max_pending_queries.get())),
                settings,
                primary,
                content: Mutex::new(None),
                recovery: state_backend,
                sample_schemas: Mutex::new(Vec::new()),
                has_objects: catalog.definition_count() != 0,
                catalog,
                state: Mutex::new(State {
                    execution: execution.clone(),
                    prefer_measurement: false,
                    journal_required_data: position.clone(),
                    reserved: 0,
                    reserved_batches: 0,
                    journal_limit: 0,
                    journal_saved: None,
                    status: StorageMetrics {
                        accepted: position.clone(),
                        saved: position,
                        recovery_accepted: recovery_position.clone(),
                        recovery_saved: recovery_position,
                        pending_bytes: 0,

                        pending_batches: 0,
                        running: false,
                        closing: false,
                        closed: false,
                        failure: None,
                    },
                    ready: false,
                    service_owner: None,
                    next: 0,
                    persistence: crate::PersistenceWork::default(),
                    queue: PendingQueue::default(),

                    data_attempted: 0,
                    objects_pruned: 0,
                    objects_prune_owed: false,
                    pruning_objects: false,
                    recovery_written: Target::default(),
                    data_accepted: Target::default(),
                    recovery_accepted: Target::default(),
                    data_flushed: 0,
                    recovery_flushed: 0,
                    data_request: None,
                    recovery_request: None,
                    retry: 0,
                    snapshots: BTreeMap::new(),
                    followers: BTreeMap::new(),
                    files: BTreeMap::new(),
                    deletions: BTreeMap::new(),
                    definition_mutations: BTreeMap::new(),
                    receipts,
                    persisting_receipts: false,
                    file_cursor: 0,
                    finishing: None,
                }),
                changed: watch::channel(0).0,
                lifecycle: tokio::sync::RwLock::new(Lifecycle::default()),
            }),
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Refuse a Root Its Backend Could Not Open, and Record Upgrades Completed Before Attachment.
fn open_layout(backend: &dyn crate::StorageLayout) -> Result<()> {
    let format = backend.format();
    format.validate()?;
    let outcome = backend.open_outcome();
    if let crate::OpenOutcome::Upgraded { from, to } = &outcome {
        if *to != format.version || from >= to || *from < format.minimum {
            return Err(Error::InvalidInput {
                field: "storage open outcome",
                reason: "the reported upgrade differs from the declared format",
            });
        }
        tracing::info!(format = %format.id, from = from.get(), to = to.get(), "storage layout upgraded");
    }
    outcome.check()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    struct Opened(crate::OpenOutcome);

    impl crate::StorageLayout for Opened {
        fn format(&self) -> crate::StorageFormat {
            crate::StorageFormat {
                id: crate::Identifier::new("acme.sqlite").unwrap(),
                version: NonZeroU32::new(3).unwrap(),
                minimum: NonZeroU32::new(2).unwrap(),
            }
        }
        fn open_outcome(&self) -> crate::OpenOutcome {
            self.0.clone()
        }
        fn layout_fingerprint(&self) -> crate::StorageFuture<'_, crate::LayoutFingerprint> {
            Box::pin(async { Ok(crate::LayoutFingerprint::of(b"acme")) })
        }
    }

    fn upgraded(from: u32, to: u32) -> crate::OpenOutcome {
        crate::OpenOutcome::Upgraded {
            from: NonZeroU32::new(from).unwrap(),
            to: NonZeroU32::new(to).unwrap(),
        }
    }

    #[test]
    fn attachment_refuses_roots_the_backend_refused() {
        assert!(open_layout(&Opened(crate::OpenOutcome::Current)).is_ok());
        assert!(open_layout(&Opened(upgraded(2, 3))).is_ok());
        let refusal = crate::StorageLayout::format(&Opened(crate::OpenOutcome::Current)).classify(Some(4)).unwrap_err();
        assert!(open_layout(&Opened(crate::OpenOutcome::Refused(refusal))).is_err());
        assert!(open_layout(&Opened(upgraded(1, 3))).is_err(), "upgrades start inside the declared range");
        assert!(open_layout(&Opened(upgraded(2, 4))).is_err(), "upgrades end at the declared version");
    }
}
