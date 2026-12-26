/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Explicit Storage Configuration

/* === Modules === */

/* === Re-Exports === */

pub use harmos_protocol::policy::{Backoff, Jitter, RetryPolicy};

/* === Imports === */

use harmos_protocol::model::StorageTransferSettings;

// Standard Library Imports
use std::num::NonZeroUsize;
use std::time::Duration;

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports

/* === Constants === */

// Commit Sizing Is a Private Storage Algorithm Choice; Consumers Own the Flush Cadence (StoragePolicy).
pub(super) const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;
const FLUSH_INTERVAL: Duration = Duration::from_millis(100);
const FLUSH_BYTES: NonZeroUsize = NonZeroUsize::new(1024 * 1024).unwrap();
const CUT_RETENTION: Duration = Duration::from_secs(60);
pub(super) const OBJECT_PRUNE_ENTRIES: NonZeroUsize = NonZeroUsize::new(256).unwrap();
pub(super) const SNAPSHOT_BYTES: usize = 1024 * 1024;

// Internal Scan Pages Amortize Backend Calls On Desktop Storage: 16,384 Rows / 8 MiB.
// Response Sizing And Concurrent Query Counts Remain Explicit Consumer Settings.
// Query Reductions Cache at Most 32 MiB of Arrow Pages and 32 MiB of Coordinates,
// Then Spill To Disk Within The Existing 128 MiB Algorithm Workspace Target.
pub(super) const SCAN_ROWS: NonZeroUsize = NonZeroUsize::new(16_384).unwrap();
pub(super) const SCAN_BYTES: usize = 8 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageSettings {
    pub transfer: StorageTransferSettings,
    pub policy: StoragePolicy,
    pub request: StorageRequestSettings,
    pub response: StorageResponseSettings,
    pub filesystem: StorageFilesystemSettings,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoragePolicy {
    pub io_timeout: Duration,
    pub recovery_timeout: Duration,
    pub retries: RetryPolicy,
    pub file_session_timeout: Duration,
    pub mutation_retention: Duration,
    /// Queued Appends Persist at Least This Often.
    #[serde(default = "flush_interval")]
    pub flush_interval: Duration,
    /// Queued Appends Persist Early Once Their Encoded Size Reaches This, Within the Atomic Batch Ceiling.
    #[serde(default = "flush_bytes")]
    pub flush_bytes: NonZeroUsize,
    /// A Read Cut an Unqualified Read Issued Stays Readable at Least This Long After Its Last Use, Then Stops Pinning History.
    #[serde(default = "cut_retention")]
    pub cut_retention: Duration,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageFilesystemSettings {
    pub poll_interval: Duration,
    pub max_entries: NonZeroUsize,
    pub event_capacity: NonZeroUsize,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageRequestSettings {
    pub max_file_productions: NonZeroUsize,
    pub max_mutation_receipts: NonZeroUsize,
    pub max_pending_queries: NonZeroUsize,
    pub max_active_queries: NonZeroUsize,
    pub max_pending_write_batches: NonZeroUsize,
    pub max_active_file_operations: NonZeroUsize,
    pub max_pending_write_bytes: NonZeroUsize,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageResponseSettings {
    pub batch_rows: NonZeroUsize,
    pub batch_bytes: NonZeroUsize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Default for StoragePolicy {
    fn default() -> Self {
        Self {
            io_timeout: Duration::from_secs(30),
            recovery_timeout: Duration::from_secs(300),
            retries: RetryPolicy::OnTransient {
                total_attempts: 4,
                backoff: Backoff::Exponential {
                    initial: Duration::from_millis(10),
                    maximum: Duration::from_secs(1),
                    jitter: Jitter::None,
                },
            },
            file_session_timeout: Duration::from_secs(60),
            mutation_retention: Duration::from_secs(300),
            flush_interval: FLUSH_INTERVAL,
            flush_bytes: FLUSH_BYTES,
            cut_retention: CUT_RETENTION,
        }
    }
}

impl StorageSettings {
    pub fn validate(&self) -> crate::Result<()> {
        if harmos_protocol::transfer::message_bytes(&self.transfer).is_none_or(|bytes| bytes.get() > u32::MAX as usize) {
            return Err(crate::Error::InvalidInput {
                field: "StorageSettings.transfer.chunk_bytes",
                reason: "Configure Storage: chunk and framing must fit MessageSettings.message_bytes",
            });
        }
        if self.policy.io_timeout.is_zero()
            || self.policy.recovery_timeout.is_zero()
            || self.policy.file_session_timeout.is_zero()
            || self.policy.mutation_retention.is_zero()
            || self.policy.flush_interval.is_zero()
        {
            return Err(crate::Error::InvalidInput {
                field: "Storage policy",
                reason: "I/O, session and flush durations must be positive",
            });
        }
        self.policy
            .retries
            .validate()
            .map_err(|error| crate::Error::backend("configure Storage retries", crate::BackendFailure::Permanent, error))?;

        if self.filesystem.poll_interval.is_zero() || self.filesystem.event_capacity.get() > tokio::sync::Semaphore::MAX_PERMITS {
            return Err(crate::Error::InvalidInput {
                field: "storage filesystem",
                reason: "poll interval must be positive and event capacity bounded",
            });
        }

        if self.request.max_active_queries.get() > tokio::sync::Semaphore::MAX_PERMITS
            || self.request.max_pending_queries.get() > tokio::sync::Semaphore::MAX_PERMITS
        {
            return Err(crate::Error::InvalidInput {
                field: "storage query admission",
                reason: "query counts exceed semaphore capacity",
            });
        }
        Ok(())
    }

    pub fn transfer_chunk_bytes(&self) -> NonZeroUsize {
        NonZeroUsize::new(self.transfer.chunk_bytes() as usize).expect("validated StorageSettings.transfer.chunk_bytes")
    }

    pub fn transfer_message_bytes(&self) -> NonZeroUsize {
        harmos_protocol::transfer::message_bytes(&self.transfer).expect("validated StorageSettings.transfer.chunk_bytes")
    }

    // Largest Atomic Batch: The Private Ceiling Within The Pending Write Budget.
    pub fn max_batch_bytes(&self) -> NonZeroUsize {
        self.request.max_pending_write_bytes.min(NonZeroUsize::new(MAX_BATCH_BYTES).unwrap())
    }

    /// Request an early flush at this queued encoded size. Each commit retains
    /// the existing atomic admission ceiling returned by `max_batch_bytes`.
    pub fn flush_trigger_bytes(&self) -> usize {
        self.policy.flush_bytes.min(self.max_batch_bytes()).get()
    }

    pub(super) fn scan_bytes(&self) -> NonZeroUsize {
        NonZeroUsize::new(SCAN_BYTES).unwrap()
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn flush_interval() -> Duration {
    FLUSH_INTERVAL
}
fn flush_bytes() -> NonZeroUsize {
    FLUSH_BYTES
}
fn cut_retention() -> Duration {
    CUT_RETENTION
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{StorageRequestSettings, StorageResponseSettings, StorageSettings};
    use std::num::NonZeroUsize;

    fn settings() -> StorageSettings {
        StorageSettings {
            transfer: Default::default(),
            policy: Default::default(),
            filesystem: crate::config::StorageFilesystemSettings {
                poll_interval: std::time::Duration::from_millis(100),
                max_entries: std::num::NonZeroUsize::new(100_000).unwrap(),
                event_capacity: std::num::NonZeroUsize::new(1024).unwrap(),
            },

            request: StorageRequestSettings {
                max_file_productions: std::num::NonZeroUsize::new(256).unwrap(),
                max_mutation_receipts: std::num::NonZeroUsize::new(1024).unwrap(),
                max_pending_queries: NonZeroUsize::new(64).unwrap(),
                max_active_queries: NonZeroUsize::new(4).unwrap(),
                max_pending_write_batches: NonZeroUsize::new(256).unwrap(),
                max_active_file_operations: NonZeroUsize::MIN,
                max_pending_write_bytes: NonZeroUsize::new(16 * 1024 * 1024).unwrap(),
            },
            response: StorageResponseSettings {
                batch_rows: NonZeroUsize::new(64).unwrap(),
                batch_bytes: NonZeroUsize::new(64 * 1024).unwrap(),
            },
        }
    }

    #[test]
    fn query_counts_bounded() {
        let mut settings = settings();
        settings.request.max_active_queries = NonZeroUsize::new(tokio::sync::Semaphore::MAX_PERMITS + 1).unwrap();
        assert!(settings.validate().is_err());

        settings.request.max_active_queries = NonZeroUsize::MIN;
        settings.request.max_pending_queries = NonZeroUsize::MIN;
        settings.validate().unwrap();
    }

    #[test]
    fn flush_cadence_is_consumer_policy_within_the_batch_ceiling() {
        let mut settings = settings();
        settings.policy.flush_bytes = NonZeroUsize::new(4096).unwrap();
        assert_eq!(settings.flush_trigger_bytes(), 4096);
        settings.policy.flush_bytes = NonZeroUsize::new(usize::MAX).unwrap();
        assert_eq!(settings.flush_trigger_bytes(), settings.max_batch_bytes().get());
        settings.policy.flush_interval = std::time::Duration::ZERO;
        assert!(settings.validate().is_err());
    }
}
