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
use std::{
    fs::File,
    io,
    path::PathBuf,
    sync::{
        RwLock,
        atomic::{AtomicUsize, Ordering},
    },
};

// Third Party Imports
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

// Local Imports

/* === Constants === */

static WORKSPACE: RwLock<Option<QueryWorkspace>> = RwLock::new(None);

/// Bytes Held in Memory by Query Spools Across the Process, Within [`QueryWorkspace::memory_bytes`].
static HELD: AtomicUsize = AtomicUsize::new(0);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryAccumulatorSettings {
    pub memory_bytes: usize,
}

/// The Process-Wide Query Workspace: How Much Memory Queries Hold Before Spilling, and Where Spills Go.
///
/// Consumers own it and set it once with [`configure`]; the defaults hold 128 MiB and spill to the OS temporary directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryWorkspace {
    /// Memory All Query Spools Share Before Spilling to Files; One Spool Holds at Most a Quarter of It.
    pub memory_bytes: usize,
    /// Memory Each Order-Statistic Accumulator (Median, Percentiles) Holds Before Spilling.
    pub accumulator_bytes: usize,
    /// Directory for Spill Files; None Selects the OS Temporary Directory.
    #[serde(default)]
    pub directory: Option<PathBuf>,
}

/// Memory a Spool Holds; Dropping It Returns the Bytes to the Workspace.
#[derive(Debug, Default)]
pub(crate) struct Held(usize);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Default for QueryAccumulatorSettings {
    fn default() -> Self {
        Self { memory_bytes: 64 * 1024 }
    }
}

impl Default for QueryWorkspace {
    fn default() -> Self {
        Self {
            memory_bytes: 128 * 1024 * 1024,
            accumulator_bytes: QueryAccumulatorSettings::default().memory_bytes,
            directory: None,
        }
    }
}

impl Held {
    /// Hold `bytes` More Unless the Workspace Would Exceed Its Memory; a Refused Hold Means Spill.
    pub(crate) fn grow(&mut self, bytes: usize) -> bool {
        let limit = workspace().memory_bytes;
        let held = HELD.try_update(Ordering::AcqRel, Ordering::Acquire, |held| held.checked_add(bytes).filter(|total| *total <= limit));
        if held.is_ok() {
            self.0 += bytes;
        }
        held.is_ok()
    }

    pub(crate) fn held(&self) -> usize {
        self.0
    }

    pub(crate) fn release(&mut self) {
        HELD.fetch_sub(std::mem::take(&mut self.0), Ordering::AcqRel);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.release();
    }
}

/* === Public Functions === */

/// Set the Process-Wide Query Workspace; Queries Started Afterwards Use It.
pub fn configure(workspace: QueryWorkspace) {
    *WORKSPACE.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(workspace);
}

/// The Configured Query Workspace, or the Default.
pub fn workspace() -> QueryWorkspace {
    WORKSPACE.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone().unwrap_or_default()
}

/// An Anonymous Spill File in the Workspace Directory.
pub(crate) fn spill_file() -> io::Result<File> {
    match workspace().directory {
        Some(directory) => tempfile::tempfile_in(directory),
        None => tempfile::tempfile(),
    }
}

/// A Named Spill File, Reopened by Readers, in the Workspace Directory.
pub(crate) fn named_spill_file() -> io::Result<NamedTempFile> {
    match workspace().directory {
        Some(directory) => NamedTempFile::new_in(directory),
        None => NamedTempFile::new(),
    }
}

/* === Private Functions === */

/* === Tests === */
