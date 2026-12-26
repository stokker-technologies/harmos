/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::any::Any;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;
// Third Party Imports
use harmos_domain::message::postcard::{Reader, Value};
use harmos_protocol::columns::batch;
use prost_types::Timestamp;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
// Local Imports
use super::window::Window;
use super::{Definition, PublicationRow, StreamPublicationError};
use crate::clock::Clock;

/* === Constants === */

/// Bytes the Shared Plugin Publication Pool Retains Across Every Stream.
pub(crate) const RETAINED_BYTES: usize = 64 * 1024 * 1024;
/// Rows the Shared Plugin Publication Pool Retains Across Every Stream.
pub(crate) const RETAINED_ROWS: usize = 65_536;

// Includes requested row/receipt headers, queue cell and Arc counters.
const OWNER_BYTES: usize = 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug)]
pub struct ManagedPublication(Arc<Owned>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    // Deliberately Skipped Sample Ticks, Including Across Empty Collector Windows.
    pub missed: u64,
    // From the First Skipped Tick Until One Period Past the Last, Including Any Intervening Empty Windows.
    pub time: Range<SystemTime>,
}

#[derive(Debug)]
struct Owned {
    stream: Arc<str>,
    owner: Arc<str>,
    schema: u32,
    generation: Option<u64>,
    wire_sequence: u64,
    logical_sequence: OnceLock<u64>,
    missed: Missed,
    units: u64,
    row: PublicationRow,
    received: Timestamp,
    _bytes: OwnedSemaphorePermit,
    _slot: OwnedSemaphorePermit,
}

pub(super) struct Pool {
    bytes: Arc<Semaphore>,
    rows: Arc<Semaphore>,
    admission: Mutex<()>,
    clock: Clock,
}

/* === Enums === */

#[derive(Clone, Debug)]
pub(crate) enum Missed {
    Rows(u64),
    Gap(Gap),
}

/* === Traits === */

/* === Implementations === */

impl Pool {
    pub(super) fn new(clock: Clock) -> Self {
        Self {
            bytes: Arc::new(Semaphore::new(RETAINED_BYTES)),
            rows: Arc::new(Semaphore::new(RETAINED_ROWS)),
            admission: Mutex::new(()),
            clock,
        }
    }

    pub(super) fn retain(
        &self, definition: &Definition, generation: Option<u64>, row: PublicationRow, wire_sequence: u64, missed: Missed,
        window: Option<(&Window, u64)>,
    ) -> Result<ManagedPublication, StreamPublicationError> {
        let received = self.clock.date().into();
        let fields = &definition.schema().definitions[definition.schema().root];
        let interval = fields.len() == 4
            && fields.iter().any(|field| field.tag == batch::START_UNIX_NANOS && field.name == "start_unix_nanos")
            && fields.iter().any(|field| field.tag == batch::PERIOD_NANOS && field.name == "period_nanos")
            && fields.iter().any(|field| field.tag == batch::COUNT && field.name == "count")
            && fields.iter().any(|field| field.tag == batch::COLUMNS && field.name == "columns");
        let units = if interval {
            let mut reader = Reader::new(&row.payload);
            i64::read(&mut reader).map_err(|_| StreamPublicationError::Sequence)?;
            u64::read(&mut reader).map_err(|_| StreamPublicationError::Sequence)?;
            u64::read(&mut reader).map_err(|_| StreamPublicationError::Sequence)?
        } else {
            1
        };
        let bytes = row
            .payload
            .capacity()
            .checked_add(row.context.as_ref().map_or(0, String::capacity))
            .and_then(|bytes| bytes.checked_add(row.scope.as_ref().map_or(0, String::capacity)))
            .and_then(|bytes| bytes.checked_add(OWNER_BYTES))
            .filter(|bytes| *bytes <= RETAINED_BYTES)
            .ok_or(StreamPublicationError::Capacity)?;
        let _admission = self.admission.lock().expect("publication budget poisoned");
        let missing_bytes = bytes.saturating_sub(self.bytes.available_permits());
        let missing_rows = usize::from(self.rows.available_permits() == 0);
        if missing_bytes > 0 || missing_rows > 0 {
            let (window, taken) = window.ok_or(StreamPublicationError::Capacity)?;
            window.reclaim(missing_bytes, missing_rows, taken).ok_or(StreamPublicationError::Capacity)?;
        }
        let slot = self.rows.clone().try_acquire_owned().map_err(|_| StreamPublicationError::Capacity)?;
        let bytes = self.bytes.clone().try_acquire_many_owned(bytes as u32).map_err(|_| StreamPublicationError::Capacity)?;
        Ok(ManagedPublication(Arc::new(Owned {
            stream: Arc::<str>::from(definition.id()),
            owner: Arc::from(definition.owner().expect("plugin publication owner")),
            schema: definition.version(),
            generation,
            wire_sequence,
            logical_sequence: OnceLock::new(),
            missed,
            units,
            row,
            received,
            _bytes: bytes,
            _slot: slot,
        })))
    }
}

impl ManagedPublication {
    pub(super) fn received(&self) -> Timestamp {
        self.0.received
    }

    pub(super) fn units(&self) -> u64 {
        self.0.units
    }

    pub fn stream(&self) -> &str {
        &self.0.stream
    }

    pub fn owner(&self) -> &str {
        &self.0.owner
    }

    pub fn schema(&self) -> u32 {
        self.0.schema
    }

    pub fn generation(&self) -> Option<u64> {
        self.0.generation
    }

    pub fn sequence(&self) -> u64 {
        *self.0.logical_sequence.get().expect("committed publication")
    }

    pub(super) fn assign_sequence(&self, sequence: u64) {
        self.0.logical_sequence.set(sequence).expect("one original publication append");
    }

    pub(super) fn reclaimable_bytes(&self) -> Option<usize> {
        (Arc::strong_count(&self.0) == 1).then(|| self.0._bytes.num_permits())
    }

    pub fn wire_sequence(&self) -> u64 {
        self.0.wire_sequence
    }

    pub fn missed(&self) -> u64 {
        self.0.missed.count()
    }

    pub fn gaps(&self) -> &[Gap] {
        match &self.0.missed {
            Missed::Rows(_) => &[],
            Missed::Gap(gap) => std::slice::from_ref(gap),
        }
    }

    pub fn payload(&self) -> &[u8] {
        &self.0.row.payload
    }

    pub fn published_unix_micros(&self) -> Option<i64> {
        self.0.row.published_unix_micros
    }

    pub fn context(&self) -> Option<&str> {
        self.0.row.context.as_deref()
    }

    pub fn scope(&self) -> Option<&str> {
        self.0.row.scope.as_deref()
    }

    pub fn source_unix_nanos(&self) -> Option<i64> {
        self.0.row.source_unix_nanos
    }

    pub fn row(&self) -> &PublicationRow {
        &self.0.row
    }
}

impl Missed {
    pub(crate) fn count(&self) -> u64 {
        match self {
            Self::Rows(count) => *count,
            Self::Gap(gap) => gap.missed,
        }
    }
}

/* === Public Functions === */

/// The Bytes `rows` Rows of `payload` Payload Bytes Claim, and Whether Even the Empty Pool Holds Them.
pub(crate) fn claim(rows: u64, payload: u128) -> (u128, bool) {
    let bytes = payload.saturating_add(u128::from(rows).saturating_mul(OWNER_BYTES as u128));
    (bytes, rows <= RETAINED_ROWS as u64 && bytes <= RETAINED_BYTES as u128)
}

pub(crate) fn row_value<S: 'static>(row: &dyn Any) -> Option<&S> {
    row.downcast_ref::<S>().or_else(|| {
        let managed = row.downcast_ref::<ManagedPublication>()?;
        (managed.row() as &dyn Any).downcast_ref::<S>()
    })
}

/* === Private Functions === */

/* === Tests === */
