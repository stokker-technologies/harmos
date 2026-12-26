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
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
// Third Party Imports
use tokio::sync::watch;
// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

// The cursor each live feed has taken in. A plugin publication never evicts
// a row past the slowest feed or past what storage consumers have drained,
// and a sidecar publication waits for the feeds.
pub(crate) struct Ingest {
    taken: watch::Sender<BTreeMap<u64, u64>>,
    drained: AtomicU64,
    next: AtomicU64,
    work: Mutex<BTreeMap<u64, Vec<crate::clock::Activity>>>,
}

#[derive(Debug)]
pub(crate) struct Intake {
    ingest: Arc<Ingest>,
    id: u64,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl std::fmt::Debug for Ingest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Ingest").field("taken", &self.taken).finish_non_exhaustive()
    }
}

impl Ingest {
    /// Hold Each Clock's Activity Until Every Feed Has Drained the Row at `cursor`.
    pub(crate) fn track(&self, cursor: u64, activities: Vec<crate::clock::Activity>) {
        self.work.lock().expect("stream work lock is healthy").insert(cursor, activities);
    }

    pub(crate) fn drained(&self, cursor: u64) {
        self.drained.store(cursor, Ordering::Release);
        self.work.lock().expect("stream work lock is healthy").retain(|pending, _| *pending > cursor);
        self.wake();
    }

    /// Whether a Tracked Row at or Before `cursor` Has Not Drained Yet.
    pub(crate) fn pending_through(&self, cursor: u64) -> bool {
        self.work.lock().expect("stream work lock is healthy").first_key_value().is_some_and(|(pending, _)| *pending <= cursor)
    }

    pub(crate) fn pending(&self, cursor: u64) -> bool {
        self.work.lock().expect("stream work lock is healthy").contains_key(&cursor)
    }

    pub(crate) fn new(drained: u64) -> Self {
        Self {
            taken: watch::channel(BTreeMap::new()).0,
            drained: AtomicU64::new(drained),
            next: AtomicU64::new(0),
            work: Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) fn engage(self: &Arc<Self>, resume: u64) -> Intake {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.taken.send_modify(|taken| {
            taken.insert(id, resume);
        });
        Intake { ingest: Arc::clone(self), id }
    }

    // Every row at or below this cursor is in every live feed's and every storage consumer's hands.
    pub(crate) fn taken(&self) -> u64 {
        let fed = self.taken.borrow().values().min().copied().unwrap_or(u64::MAX);
        fed.min(self.drained.load(Ordering::Acquire))
    }

    pub(crate) fn watch(&self) -> watch::Receiver<BTreeMap<u64, u64>> {
        self.taken.subscribe()
    }

    // Revocation and close re-evaluate every waiting publication.
    pub(crate) fn wake(&self) {
        self.taken.send_modify(|_| {});
    }
}

impl Intake {
    pub(crate) fn took(&self, cursor: u64) {
        self.ingest.taken.send_if_modified(|taken| {
            let entry = taken.entry(self.id).or_default();
            let advanced = *entry < cursor;
            *entry = (*entry).max(cursor);
            advanced
        });
    }
}

impl Drop for Intake {
    fn drop(&mut self) {
        self.ingest.taken.send_modify(|taken| {
            taken.remove(&self.id);
        });
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
