/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Stored Entry Kinds Shared by Scans and Live Subscriptions

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::borrow::Cow;
use std::time::SystemTime;
use std::{iter, slice};

// Third Party Imports
use serde::Serialize;
use tracing::Instrument;

// Local Imports
use super::backend::{BackendSnapshot, ScanPage, StorageBackend};
use super::manager::Operation;
use super::query::{FileSelection, ObjectSelection, RecordSelection, SchemaSelection, StreamSelection};
use super::{FileReference, ObjectEntry, Result, StorageCursor, StorageFuture, StorageSchema, StoredRecord, StoredRow};
use crate::{CompoundWrite, Identifier};
use harmos_domain::model::storage::{IdentitySelection, StoredIdentity};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct Queued<'a>(&'a Operation);

/* === Enums === */

/* === Traits === */

pub trait Entry: Clone + Serialize + Send + Sync + 'static + sealed::Sealed {
    type Selection: Send + Sync;

    fn position(&self) -> &StorageCursor;
    fn matches(&self, selection: &Self::Selection) -> bool;

    fn start(_selection: &Self::Selection) -> u64 {
        0
    }

    fn pending(queued: Queued<'_>) -> Result<impl Iterator<Item = Cow<'_, Self>>>;
    fn scan<'a>(
        backend: &'a dyn StorageBackend, snapshot: &'a BackendSnapshot, selection: &'a Self::Selection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<Self>>;
}

/* === Implementations === */

impl<'a> Queued<'a> {
    pub(super) fn new(operation: &'a Operation) -> Self {
        Self(operation)
    }
}

impl sealed::Sealed for ObjectEntry {}

impl sealed::Sealed for StoredRecord {}

impl sealed::Sealed for StoredRow {}

impl sealed::Sealed for StorageSchema {}

impl sealed::Sealed for FileReference {}

impl sealed::Sealed for StoredIdentity {}

impl Entry for ObjectEntry {
    type Selection = ObjectSelection;

    fn position(&self) -> &StorageCursor {
        &self.position
    }

    // Latest selection is resolved by the backend; matching checks identity only.
    fn matches(&self, selection: &ObjectSelection) -> bool {
        self.version.check_position(&self.position).is_ok()
            && selection.selects(&self.value.schema)
            && selection.key.as_ref().is_none_or(|key| key == &self.value.item)
    }

    fn pending(queued: Queued<'_>) -> Result<impl Iterator<Item = Cow<'_, Self>>> {
        let values: &[Self] = match queued.0 {
            Operation::ObjectGroup { objects, .. } => objects.as_slice(),
            Operation::Conditional(exchange) => slice::from_ref(&exchange.value),
            _ => &[],
        };
        let compound = match queued.0 {
            Operation::Compound(exchange) => exchange.items.as_slice(),
            _ => &[],
        };
        let entries = values.iter().chain(compound.iter().filter_map(|item| match item {
            CompoundWrite::Object { value, .. } => Some(value),
            _ => None,
        }));
        Ok(entries.map(Cow::Borrowed))
    }

    fn scan<'a>(
        backend: &'a dyn StorageBackend, snapshot: &'a BackendSnapshot, selection: &'a ObjectSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<Self>> {
        let future = backend.list_object_revisions(snapshot, selection, page);
        let span = tracing::trace_span!("storage.backend.scan", method = "primary.list_object_revisions");
        Box::pin(future.instrument(span))
    }
}

impl Entry for StoredRecord {
    type Selection = RecordSelection;

    fn position(&self) -> &StorageCursor {
        &self.position
    }

    fn matches(&self, selection: &RecordSelection) -> bool {
        selection.selects(&self.schema)
            && optional(&selection.scope, self.scope.as_ref())
            && optional(&selection.item, Some(&self.item))
            && within(selection.source_start, selection.source_end, self.source_time)
    }

    fn pending(queued: Queued<'_>) -> Result<impl Iterator<Item = Cow<'_, Self>>> {
        let values: &[Self] = match queued.0 {
            Operation::Records(values) => values.as_slice(),
            _ => &[],
        };
        let compound = match queued.0 {
            Operation::Compound(exchange) => exchange.items.as_slice(),
            _ => &[],
        };
        let entries = values.iter().chain(compound.iter().filter_map(|item| match item {
            CompoundWrite::Record(record) => Some(record),
            _ => None,
        }));
        Ok(entries.map(Cow::Borrowed))
    }

    fn scan<'a>(
        backend: &'a dyn StorageBackend, snapshot: &'a BackendSnapshot, selection: &'a RecordSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<Self>> {
        let future = backend.list_records(snapshot, selection, page);
        let span = tracing::trace_span!("storage.backend.scan", method = "primary.list_records");
        Box::pin(future.instrument(span))
    }
}

impl Entry for StoredRow {
    type Selection = StreamSelection;

    fn position(&self) -> &StorageCursor {
        &self.record.position
    }

    fn matches(&self, selection: &StreamSelection) -> bool {
        let record = &self.record;
        record.schema == selection.schema
            && record.position.sequence > selection.after
            && optional(&selection.scope, record.scope.as_ref())
            && optional(&selection.item, Some(&record.item))
            && optional(&selection.stream, Some(&self.stream))
            && within(selection.source_start, selection.source_end, record.source_time)
    }

    fn start(selection: &StreamSelection) -> u64 {
        selection.after
    }

    fn pending(queued: Queued<'_>) -> Result<impl Iterator<Item = Cow<'_, Self>>> {
        let values: &[Self] = match queued.0 {
            Operation::Stream(values) => values.as_slice(),
            _ => &[],
        };
        let columns = match queued.0 {
            Operation::SampleColumns(appends) => {
                let mut rows = Vec::new();
                for append in appends {
                    rows.extend(append.rows()?);
                }
                rows
            }
            _ => Vec::new(),
        };
        Ok(values.iter().map(Cow::Borrowed).chain(columns.into_iter().map(Cow::Owned)))
    }

    fn scan<'a>(
        backend: &'a dyn StorageBackend, snapshot: &'a BackendSnapshot, selection: &'a StreamSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<Self>> {
        let future = backend.list_samples(snapshot, selection, page);
        let span = tracing::trace_span!("storage.backend.scan", method = "primary.list_samples");
        Box::pin(future.instrument(span))
    }
}

impl Entry for StorageSchema {
    type Selection = SchemaSelection;

    fn position(&self) -> &StorageCursor {
        &self.position
    }

    fn matches(&self, selection: &SchemaSelection) -> bool {
        selection.schema.as_ref().is_none_or(|key| key == &self.key)
    }

    fn pending(queued: Queued<'_>) -> Result<impl Iterator<Item = Cow<'_, Self>>> {
        let values: &[Self] = match queued.0 {
            Operation::Schema(value) => value.as_slice(),
            Operation::ObjectGroup { schemas, .. } => schemas.as_slice(),
            Operation::Conditional(exchange) => slice::from_ref(&exchange.schema),
            _ => &[],
        };
        let compound = match queued.0 {
            Operation::Compound(exchange) => exchange.items.as_slice(),
            _ => &[],
        };
        let entries = values.iter().chain(compound.iter().filter_map(|item| match item {
            CompoundWrite::Object { schema, .. } => Some(schema),
            _ => None,
        }));
        Ok(entries.map(Cow::Borrowed))
    }

    fn scan<'a>(
        backend: &'a dyn StorageBackend, snapshot: &'a BackendSnapshot, selection: &'a SchemaSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<Self>> {
        let future = backend.list_schemas(snapshot, selection, page);
        let span = tracing::trace_span!("storage.backend.scan", method = "primary.list_schemas");
        Box::pin(future.instrument(span))
    }
}

impl Entry for FileReference {
    type Selection = FileSelection;

    fn position(&self) -> &StorageCursor {
        &self.position
    }

    fn matches(&self, selection: &FileSelection) -> bool {
        optional(&selection.scope, self.metadata.scope.as_ref()) && optional(&selection.item, Some(&self.metadata.id))
    }

    fn pending(queued: Queued<'_>) -> Result<impl Iterator<Item = Cow<'_, Self>>> {
        let values: &[Self] = match queued.0 {
            Operation::File(value) => value.as_slice(),
            _ => &[],
        };
        Ok(values.iter().map(Cow::Borrowed))
    }

    fn scan<'a>(
        backend: &'a dyn StorageBackend, snapshot: &'a BackendSnapshot, selection: &'a FileSelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<Self>> {
        let future = backend.list_files(snapshot, selection, page);
        let span = tracing::trace_span!("storage.backend.scan", method = "primary.list_files");
        Box::pin(future.instrument(span))
    }
}

// Identities Are Catalogued From Durable Storage Only; None Wait In The Queue.
impl Entry for StoredIdentity {
    type Selection = IdentitySelection;

    fn position(&self) -> &StorageCursor {
        self.first()
    }

    fn matches(&self, selection: &IdentitySelection) -> bool {
        selection.matches(self)
    }

    fn pending(_: Queued<'_>) -> Result<impl Iterator<Item = Cow<'_, Self>>> {
        Ok(iter::empty())
    }

    fn scan<'a>(
        backend: &'a dyn StorageBackend, snapshot: &'a BackendSnapshot, selection: &'a IdentitySelection, page: ScanPage,
    ) -> StorageFuture<'a, Vec<Self>> {
        let future = backend.list_identities(snapshot, selection, page);
        let span = tracing::trace_span!("storage.backend.scan", method = "primary.list_identities");
        Box::pin(future.instrument(span))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn optional(expected: &Option<Identifier>, actual: Option<&Identifier>) -> bool {
    expected.as_ref().is_none_or(|expected| Some(expected) == actual)
}

// Half-Open Source Windows Select Only Records Carrying A Source Time.
fn within(start: Option<SystemTime>, end: Option<SystemTime>, time: Option<SystemTime>) -> bool {
    match (start, end) {
        (Some(start), Some(end)) => time.is_some_and(|time| time >= start && time < end),
        _ => true,
    }
}

mod sealed {
    /* === Modules === */

    /* === Re-Exports === */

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

    pub trait Sealed {}

    /* === Implementations === */

    /* === Public Functions === */

    /* === Private Functions === */

    /* === Tests === */
}

/* === Tests === */
