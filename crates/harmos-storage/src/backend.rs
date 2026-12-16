/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Storage Backend Contract

/* === Modules === */

/* === Re-Exports === */

pub use harmos_domain::model::storage::{BackendSnapshot, ReadLimits};

/* === Imports === */

// Standard Library Imports
use std::any::Any;
use std::future::Future;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;

// Third Party Imports

// Local Imports
use super::query::{FileSelection, ObjectSelection, RecordSelection, SchemaSelection, StreamSelection};
use super::state::StateBackend;
use super::{
    FileCheckpoint, FileChunk, FileMetadata, FileProgress, FileReference, MutationId, MutationReceipt, ObjectCatalog, ObjectEntry,
    ObjectKey, ObjectPoint, SchemaKey, StagedFile, StorageBatch, StorageCursor, StorageSchema, StoreHistory, StoredRecord, StoredRow,
};
use crate::BackendFailure;
use crate::CompareExchange;
use crate::CompoundExchange;
use crate::DefinitionOutcome;
use crate::Identifier;
use crate::MutationHeader;
use crate::ObjectExchange;
use crate::RecordView;
use crate::SchemaWrite;
use crate::SchemaWriteReceipt;
use crate::execution::Execution;
use crate::memory::Backend;
use crate::memory::RecoveryBackend;
use crate::query::columnar::StorageCapabilities;
use crate::query::projection::ProjectionDefinition;
use crate::query::projection::ProjectionPage;
use crate::query::projection::ProjectionPublication;
use crate::query::projection::ProjectionRead;
use crate::query::projection::ProjectionStatus;
use crate::writes::SampleAppend;
use crate::{Error, Result};
use harmos_domain::model::storage::{IdentitySelection, StoredIdentity};
use harmos_query::columnar::ArrowPage;
use harmos_query::columnar::ArrowScan;
use harmos_query::columnar::Cancellation;
use harmos_query::index::IndexDefinition;
use harmos_query::index::IndexPage;
use harmos_query::index::IndexRead;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type StorageFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/* === Structs === */

pub struct StorageBackends {
    pub primary: Arc<dyn StorageBackend>,
    pub state: Arc<dyn StateBackend>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanPage {
    pub after: u64,
    pub rows: NonZeroUsize,
    pub bytes: NonZeroUsize,
}

/// Cumulative physical work on one backend owner; differences describe an isolated operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct StorageWork {
    pub synchronous_commits: u64,
    pub synchronous_commit_ns: u64,
    pub maximum_synchronous_commit_ns: u64,
    pub writing_ns: u64,
    pub maximum_writing_ns: u64,
    pub source_rows: u64,
    pub source_bytes: u64,
    pub decoded_chunks: u64,
    pub bucket_rows: u64,
    pub bucket_steps: u64,
    pub buckets: u64,
    pub index_entries: u64,
    pub index_steps: u64,
    pub index_prepares: u64,
}

/* === Enums === */

/* === Traits === */

pub trait StorageBackend: crate::StorageLayout + Any + Send + Sync + 'static {
    /// Copy One Retained Cut to an Empty, Offline Backend of a Supported Kind.
    fn copy_to<'a>(&'a self, _snapshot: &'a BackendSnapshot, _target: &'a dyn StorageBackend) -> StorageFuture<'a, ()> {
        unsupported("copy backend; register a backend implementing consistent copies")
    }

    /// Dispose an Offline Backend; Refuse While Any Session or Snapshot Is Live.
    fn dispose(&self) -> StorageFuture<'_, ()> {
        unsupported("dispose backend; register a backend implementing offline disposal")
    }

    /// Optional immutable record pages. Views retain their data and checked encoded size.
    fn list_record_views<'a>(
        &'a self, _snapshot: &'a BackendSnapshot, _selection: &'a RecordSelection, _page: ScanPage,
    ) -> StorageFuture<'a, Option<Vec<RecordView>>> {
        Box::pin(async { Ok(None) })
    }

    /// Optionally locate the exclusive source position after skipping selected records.
    /// None retains sequential execution; an exhausted selection returns the saved cut.
    fn get_record_position<'a>(
        &'a self, _snapshot: &'a BackendSnapshot, _selection: &'a RecordSelection, _offset: u64,
    ) -> StorageFuture<'a, Option<u64>> {
        Box::pin(async { Ok(None) })
    }

    /// Optional work evidence. Backends without instrumentation return zero counters.
    fn get_work(&self) -> StorageFuture<'_, StorageWork> {
        Box::pin(async { Ok(StorageWork::default()) })
    }

    /// Advance natively when supported, or return None for the shared bounded executor.
    /// None Retains The Shared Executor; Expected Revision Is Checked Atomically.
    fn advance_projection<'a>(
        &'a self, _snapshot: &'a BackendSnapshot, _name: &'a Identifier, _expected_revision: Option<u64>, _work: ReadLimits,
        _cancel: &'a Cancellation,
    ) -> StorageFuture<'a, Option<u64>> {
        Box::pin(async { Ok(None) })
    }

    /// Commit ordered conditional objects and records with their receipt in one transaction.
    /// No item may become visible when any condition fails; replays return the original receipt.
    fn mutate<'a>(&'a self, _exchange: &'a CompoundExchange) -> StorageFuture<'a, MutationReceipt> {
        unsupported("compound mutations; register a backend implementing atomic compound commits")
    }

    fn set_object<'a>(&'a self, _exchange: &'a ObjectExchange) -> StorageFuture<'a, CompareExchange> {
        unsupported("conditional objects")
    }

    fn delete_object_receipts<'a>(&'a self, _through: &'a StorageCursor) -> StorageFuture<'a, ()> {
        unsupported("conditional object receipt retention")
    }

    fn set_projection_definition<'a>(
        &'a self, _definition: &'a ProjectionDefinition, _expected: Option<u64>, _rebuild: bool, _mutation: Option<&'a MutationHeader>,
    ) -> StorageFuture<'a, DefinitionOutcome> {
        unsupported("projection registration")
    }

    /// Resolve The Current Definition Or An Explicit Retained Revision.
    fn get_projection_definition<'a>(
        &'a self, _name: &'a Identifier, _revision: Option<u64>,
    ) -> StorageFuture<'a, (ProjectionDefinition, u64)> {
        unsupported("get projection definition")
    }

    /// None Selects The Newest Readable Durable Frontier For This Revision.
    fn get_projection_status<'a>(
        &'a self, _name: &'a Identifier, _revision: u64, _frontier: Option<&'a StorageCursor>,
    ) -> StorageFuture<'a, Option<ProjectionStatus>> {
        unsupported("get projection status")
    }

    fn set_projection_output(&self, _publication: ProjectionPublication) -> StorageFuture<'_, ()> {
        unsupported("projection publication")
    }

    fn list_projection_rows<'a>(&'a self, _read: &'a ProjectionRead) -> StorageFuture<'a, ProjectionPage> {
        unsupported("projection read")
    }

    fn delete_projection_history<'a>(
        &'a self, _name: &'a Identifier, _revision: u64, _through: &'a StorageCursor,
    ) -> StorageFuture<'a, ()> {
        unsupported("projection retention")
    }

    fn set_index_definition<'a>(
        &'a self, _definition: &'a IndexDefinition, _expected: Option<u64>, _rebuild: bool, _work: ReadLimits, _cancel: &'a Cancellation,
        _mutation: Option<&'a MutationHeader>,
    ) -> StorageFuture<'a, DefinitionOutcome> {
        unsupported("storage index registration")
    }

    fn get_index_definition<'a>(&'a self, name: &'a Identifier) -> StorageFuture<'a, (IndexDefinition, u64)> {
        Box::pin(async move { Err(Error::IndexNotFound { name: name.clone() }) })
    }

    fn list_index_entries<'a>(
        &'a self, _snapshot: &'a BackendSnapshot, _read: &'a IndexRead, _cancel: &'a Cancellation,
    ) -> StorageFuture<'a, IndexPage> {
        unsupported("native index scan")
    }

    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }

    /// Apply the Scan at the Issued Snapshot, Including Its Numeric or TEXT Predicate.
    /// Read Predicate Columns Before Other Selected Columns of Matching Rows.
    /// Use `harmos_query::columnar::finish_scan` to Share Paging and Plan Validation.
    fn list_column_rows<'a>(
        &'a self, _snapshot: &'a BackendSnapshot, _read: &'a ArrowScan, _cancel: &'a Cancellation,
    ) -> StorageFuture<'a, ArrowPage> {
        unsupported("native Arrow scan")
    }

    // Lifecycle
    fn get_history(&self) -> &StoreHistory;
    fn create_session(&self) -> StorageFuture<'_, StorageCursor>;
    fn get_saved_position(&self) -> StorageFuture<'_, StorageCursor>;
    fn delete_session(&self) -> StorageFuture<'_, ()>;

    // Independent Durable Writes; Replayed Positions Must Be Idempotent.
    fn append_schemas(&self, write: SchemaWrite) -> StorageFuture<'_, SchemaWriteReceipt>;
    fn append_object_revisions(&self, batch: StorageBatch<ObjectEntry>) -> StorageFuture<'_, StorageCursor>;
    fn append_records(&self, batch: StorageBatch<StoredRecord>) -> StorageFuture<'_, StorageCursor>;
    fn append_samples(&self, batch: StorageBatch<StoredRow>) -> StorageFuture<'_, StorageCursor>;
    fn append_file_references(&self, batch: StorageBatch<FileReference>) -> StorageFuture<'_, StorageCursor>;

    /// Commit Contiguous Arrow Sample Appends in One Atomic Transaction, With the Receipt of Each
    /// Identified Append; Unidentified Appends Store None. The Manager Groups Appends Queued Across
    /// Streams Into One Writer Turn, in Position Order. Admission Is Only Acceptance. This Future
    /// Succeeds Only After Every Batch and Receipt Are Durable; Its Cursor Covers the Last `through`.
    /// An Already Committed Append Replays: Check an Identified One Against Its Stored Receipt and an
    /// Unidentified One Against Its Committed Range. Never Publish a Partial Group or Acknowledge
    /// Merely Buffered Data as Durable.
    fn append_sample_columns<'a>(&'a self, _appends: &'a [Arc<SampleAppend>]) -> StorageFuture<'a, StorageCursor> {
        unsupported("append sample columns; register a backend implementing atomic columnar appends")
    }

    // Historical Reads

    /// Open a Session Reader at a Complete Durable Frontier; Refuse Partial Compound or Conditional Ranges.
    fn create_snapshot<'a>(&'a self, at: &'a StorageCursor) -> StorageFuture<'a, BackendSnapshot>;

    /// Release Only This Reader Lease, Independently of Durable Ownership.
    fn delete_snapshot<'a>(&'a self, snapshot: &'a BackendSnapshot) -> StorageFuture<'a, ()>;

    /// Persist Ownership of an Image, Independently of Sessions and Reader Leases.
    /// A Scope Retains Only Its Own Rows and Files; Scope Deletion Atomically Releases That Ownership.
    /// None Creates Independent Ownership Without Widening the Input Image's Data Scope.
    fn retain_snapshot<'a>(&'a self, _snapshot: &'a BackendSnapshot, _scope: Option<&'a Identifier>) -> StorageFuture<'a, BackendSnapshot> {
        unsupported("retain snapshot; implement durable, scope-qualified snapshot ownership")
    }

    /// Reopen a Durable Handle as an Independent Reader Lease, Including After Restart.
    fn open_retained_snapshot<'a>(&'a self, _retained: &'a BackendSnapshot) -> StorageFuture<'a, BackendSnapshot> {
        unsupported("open retained snapshot; implement durable snapshot ownership")
    }

    /// Release Durable Ownership Idempotently; Existing Reader Leases Remain Readable.
    fn release_retained_snapshot<'a>(&'a self, _retained: &'a BackendSnapshot) -> StorageFuture<'a, ()> {
        unsupported("release retained snapshot; implement durable snapshot ownership")
    }

    /// Validate Observation of (After, Through] and Round Through Down to a Complete Frontier.
    /// Deletion or Lost History Must Return a Gap, Never Silently Advance an Observer.
    fn watch_frontier<'a>(&'a self, _after: &'a StorageCursor, _through: &'a StorageCursor) -> StorageFuture<'a, StorageCursor> {
        unsupported("watch rows; implement committed observation and complete mutation frontiers")
    }

    fn list_schemas<'a>(
        &'a self, snapshot: &'a BackendSnapshot, selection: &'a SchemaSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<StorageSchema>>;
    fn list_object_revisions<'a>(
        &'a self, snapshot: &'a BackendSnapshot, selection: &'a ObjectSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<ObjectEntry>>;
    fn list_records<'a>(
        &'a self, snapshot: &'a BackendSnapshot, selection: &'a RecordSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<StoredRecord>>;
    fn list_samples<'a>(
        &'a self, snapshot: &'a BackendSnapshot, selection: &'a StreamSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<StoredRow>>;
    fn list_files<'a>(
        &'a self, snapshot: &'a BackendSnapshot, selection: &'a FileSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<FileReference>>;
    fn get_object<'a>(&'a self, snapshot: &'a BackendSnapshot, point: &'a ObjectPoint) -> StorageFuture<'a, Option<ObjectEntry>>;
    fn get_file_bytes<'a>(
        &'a self, snapshot: &'a BackendSnapshot, file: &'a FileReference, offset: u64, max_bytes: NonZeroUsize,
    ) -> StorageFuture<'a, Vec<u8>>;

    // Object Lifecycle Retention
    fn delete_object_history<'a>(&'a self, schema: &'a SchemaKey, item: &'a ObjectKey, through: &'a StorageCursor)
    -> StorageFuture<'a, ()>;

    fn delete_expired_object_revisions<'a>(
        &'a self, through: &'a StorageCursor, max_entries: NonZeroUsize, retention: &'a ObjectCatalog,
    ) -> StorageFuture<'a, bool>;

    // Finished File Publication
    fn create_file_staging<'a>(&'a self, metadata: &'a FileMetadata) -> StorageFuture<'a, StagedFile>;
    fn append_file_bytes<'a>(&'a self, staging: &'a StagedFile, offset: u64, bytes: FileChunk) -> StorageFuture<'a, ()>;
    fn publish_file_production<'a>(
        &'a self, staging: &'a StagedFile, position: &'a StorageCursor, length: u64, sha256: [u8; 32],
    ) -> StorageFuture<'a, FileReference>;
    fn delete_file_staging<'a>(&'a self, staging: &'a StagedFile) -> StorageFuture<'a, ()>;

    // Resumable File Sessions

    fn create_file_production<'a>(&'a self, _metadata: &'a FileMetadata) -> StorageFuture<'a, StagedFile> {
        unsupported("file session")
    }
    fn set_file_writer_generation<'a>(&'a self, _file: &'a StagedFile, _expected: u64, _next: u64) -> StorageFuture<'a, ()> {
        unsupported("file session")
    }
    fn set_file_production_checkpoints(&self, _checkpoint: StorageBatch<FileCheckpoint>) -> StorageFuture<'_, ()> {
        unsupported("file checkpoint")
    }
    fn list_file_production_checkpoints(&self, _limits: ReadLimits) -> StorageFuture<'_, Vec<FileCheckpoint>> {
        unsupported("file recovery")
    }
    fn get_file_production<'a>(&'a self, _file: &'a StagedFile) -> StorageFuture<'a, FileProgress> {
        unsupported("file following")
    }
    fn get_file_production_bytes<'a>(
        &'a self, _file: &'a StagedFile, _offset: u64, _max_bytes: NonZeroUsize,
    ) -> StorageFuture<'a, Vec<u8>> {
        unsupported("file following")
    }
    fn delete_file_production<'a>(&'a self, _staging: &'a StagedFile) -> StorageFuture<'a, ()> {
        unsupported("file session")
    }

    fn delete_file<'a>(&'a self, _file: &'a StagedFile) -> StorageFuture<'a, ()> {
        unsupported("file deletion")
    }

    // Idempotent Mutation Receipts

    fn append_mutation_receipts(&self, _receipts: StorageBatch<MutationReceipt>) -> StorageFuture<'_, ()> {
        unsupported("storage mutations")
    }

    /// Return the original unexpired receipt independently of recovery listing bounds.
    /// Only unknown or expired identities return None; lookup failures remain errors.
    fn get_mutation_receipt<'a>(&'a self, id: &'a MutationId) -> StorageFuture<'a, Option<MutationReceipt>>;

    fn list_mutation_receipts(&self, _limits: ReadLimits) -> StorageFuture<'_, Vec<MutationReceipt>> {
        unsupported("storage mutations")
    }

    // Stored Identity Catalog
    fn list_identities<'a>(
        &'a self, _snapshot: &'a BackendSnapshot, _selection: &'a IdentitySelection, _page: ScanPage,
    ) -> StorageFuture<'a, Vec<StoredIdentity>> {
        unsupported("storage identity catalog")
    }
}

/* === Implementations === */

impl StorageBackends {
    pub fn in_memory(catalog: ObjectCatalog, clock: Execution) -> Result<Self> {
        let mut identity = [0u8; 32];
        getrandom::fill(&mut identity)
            .map_err(|source| Error::backend("create in-memory storage identity", BackendFailure::Permanent, source))?;
        let store = identity[..16].iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let epoch = identity[16..].iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let history = StoreHistory {
            store: Identifier::new(store).map_err(harmos_domain::Error::from)?,
            epoch: Identifier::new(epoch).map_err(harmos_domain::Error::from)?,
        };
        Ok(Self {
            primary: Arc::new(Backend::with_execution(catalog, history.clone(), clock)),
            state: Arc::new(RecoveryBackend::new(history)),
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn unsupported<'a, T>(field: &'static str) -> StorageFuture<'a, T> {
    Box::pin(async move {
        Err(Error::backend(
            field,
            BackendFailure::Unsupported,
            std::io::Error::new(std::io::ErrorKind::Unsupported, "backend does not support this capability"),
        ))
    })
}

/* === Tests === */
