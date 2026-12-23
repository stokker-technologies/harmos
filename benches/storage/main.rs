/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// System Storage Benchmark: The Shared Storage Workloads On The In-Memory Reference Adapter.
// Consumers run the same workloads on their own adapter under the same case names.

/* === Modules === */

mod carrier;
mod durable_lag;
mod files;
mod model;
mod opened;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{num::NonZeroUsize, sync::Arc, time::Duration};

// Third Party Imports
use tokio::{sync::Mutex, task::JoinHandle};

// Local Imports
use harmos_storage::bench_support::{self, TrackingAllocator, append, report, workload};
use harmos_storage::*;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Joins The Storage Worker When The Manager Closes.
pub struct Task(Mutex<Option<JoinHandle<Result<()>>>>);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl WorkerOwner for Task {
    fn stop(&self) -> StorageFuture<'_, ()> {
        Box::pin(async move {
            if let Some(task) = self.0.lock().await.take() {
                task.await.map_err(|source| Error::OperationFailed {
                    operation: "join storage benchmark worker".into(),
                    source: Arc::new(source),
                })??;
            }
            Ok(())
        })
    }
}

/* === Public Functions === */

/// Consumer Budgets For Every Storage Case.
pub fn settings() -> StorageSettings {
    StorageSettings {
        transfer: Default::default(),
        policy: Default::default(),
        filesystem: StorageFilesystemSettings {
            poll_interval: Duration::from_millis(100),
            max_entries: nz(100_000),
            event_capacity: nz(1024),
        },
        request: StorageRequestSettings {
            max_file_productions: nz(256),
            max_mutation_receipts: nz(2048),
            max_pending_queries: nz(64),
            max_active_queries: nz(4),
            max_pending_write_batches: nz(256),
            max_active_file_operations: nz(1),
            max_pending_write_bytes: nz(16 * 1024 * 1024),
        },
        response: StorageResponseSettings {
            batch_rows: nz(1024),
            batch_bytes: nz(64 * 1024),
        },
    }
}

/// Start A Manager Whose Worker Runs On The Current Runtime.
pub async fn start(backends: StorageBackends) -> StorageManager {
    let storage = StorageManager::new(backends, settings()).unwrap();
    storage
        .start_with(Arc::new(()), |mut worker| {
            let task = tokio::spawn(async move {
                worker.run().await?;
                worker.cleanup().await
            });
            Ok(Box::new(Task(Mutex::new(Some(task)))))
        })
        .await
        .unwrap();
    storage
}

/* === Private Functions === */

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

fn main() {
    report::adapter("memory");
    let filter = std::env::args().skip(1).find(|argument| !argument.starts_with('-'));
    let selected = |group: &str| filter.as_deref().is_none_or(|filter| group.contains(filter) || filter.contains(group));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    if selected("workload") {
        // Two Million Rows Through Ingest, Reads, Projections, Indexes, Objects And Restart.
        let workload = workload::Workload::new(workload::ROWS);
        let catalog = ObjectCatalog {
            entries: vec![ObjectDefinition::of::<workload::Sample>()],
        };
        let owner = Arc::new(memory::Backend::with_catalog(catalog, workload.history.clone()));
        bench_support::run_with_reopen(&runtime, &workload, || owner.clone());
    }
    if selected("append") {
        runtime.block_on(async {
            let storage = start(StorageBackends::in_memory(ObjectCatalog::default(), execution::Execution::default()).unwrap()).await;
            append::run(&storage).await;
            storage.close().await.unwrap();
        });
    }
    if selected("durable_lag") {
        durable_lag::run(&runtime);
    }
    if selected("files") {
        files::run(&runtime);
        opened::run(&runtime);
    }
}

fn nz(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}

/* === Tests === */
