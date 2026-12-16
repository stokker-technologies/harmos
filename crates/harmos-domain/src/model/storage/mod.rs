/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Storage Values: Cursors, Keys, Selections, Query Plans, Files, Objects And
// Write Batches. The Runtime Owns Admission, Persistence And Execution.

/* === Modules === */

pub mod arrow;
pub mod catalog;
#[doc(hidden)]
pub mod codec;
pub mod compound;
pub mod data;
pub mod directory;
pub mod files;
pub mod identities;
pub mod keys;
pub mod mutations;
pub mod objects;
pub mod position;
pub mod query;
pub mod read_batch;
mod schema_encoding;
pub mod time;
pub mod writes;

/* === Re-Exports === */

pub use arrow::ArrowIpc;
pub use catalog::{ObjectCatalog, ObjectDefinition, ObjectHandle, StoredObject, Superseded};
pub use compound::{CompoundOutcome, CompoundReceipt, MutationItem};
pub use data::{RecordInput, RecordWrite, StoredRecord, StoredRow, StreamInput, StreamWrite};
pub use directory::{DirectoryCompletion, DirectoryEntry, DirectoryEvent, DirectoryRule, DirectorySelection};
pub use files::{
    ByteRange, CaptureConsistency, FileBatch, FileCompletion, FileEvent, FileHash, FileMetadata, FilePhase, FileProgress, FileReference,
    FileSession, FileSource, FollowStart, StagedFile,
};
pub use identities::{IdentityKind, IdentitySelection, StoredIdentity};
pub use keys::{ObjectKey, ObjectRetention, ObjectValue, PayloadEncoding, SchemaKey, check_length, invalid, object_key};
pub use mutations::{FileProducer, MutationId, MutationWindow, StorageInfo};
pub use objects::{ObjectEntry, ObjectPoint, ObjectReceipt, ObjectRevision, ObjectVersion, ObjectVersionToken};
pub use position::{RecoveryPosition, StorageCursor, StoreHistory};
pub use query::{
    FileSelection, ObjectSelection, ObjectVersions, QueryCompletion, RecordSelection, RowSlice, SchemaSelection, Source, StreamSelection,
};
pub use read_batch::{ReadBatch, ReadPages};
pub use writes::{BackendSnapshot, DataBatch, ReadLimits, StorageSchema};

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
