/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Unary File Uploads And Downloads Through A Runtime Host.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{num::NonZeroUsize, sync::Arc};

// Third Party Imports

// Local Imports
use harmos_protocol::transfer::default_message_bytes;
use harmos_runtime::{
    Runtime,
    operations::{Lane, Settings},
    storage::StorageManager,
};
use harmos_storage::bench_support::file_transfer;
use harmos_storage::{Identifier, StorageBackends, StoreHistory, memory};

/* === Constants === */

const REPETITIONS: usize = 3;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Measure Upload And Download, Including Publication And Integrity, On Isolated Hosts.
pub fn run(runtime: &tokio::runtime::Runtime) {
    let mut runs = Vec::new();
    for _ in 0..REPETITIONS {
        runs.extend(runtime.block_on(once()));
    }
    file_transfer::report(&runs);
}

/* === Private Functions === */

async fn once() -> [file_transfer::Measurement; 2] {
    let history = StoreHistory {
        store: Identifier::new("files").unwrap(),
        epoch: Identifier::new("benchmark").unwrap(),
    };
    let settings = super::settings();
    let chunk_bytes = settings.transfer_chunk_bytes();
    let backends = StorageBackends {
        primary: Arc::new(memory::Backend::new(history.clone())),
        state: Arc::new(memory::RecoveryBackend::new(history)),
    };
    let storage = StorageManager::new(backends, settings).unwrap();
    let host = Runtime::<super::model::Model>::start_with((), (), |setup| {
        setup.settings().storage(&storage).operation_settings(Settings {
            preparation_bytes: Some(default_message_bytes().checked_mul(NonZeroUsize::new(6).unwrap()).unwrap()),
            ..Default::default()
        });
        setup.catalog(harmos_operations::storage_catalog(), Lane::default());
    })
    .await
    .unwrap();
    let carrier = super::carrier::Native::new(host.operations.clone(), storage.mutation_window().unwrap().id);
    let measurements = file_transfer::run(&carrier, chunk_bytes).await.unwrap();
    // Settle Owned Work And Release The Isolated Dataset.
    drop(carrier);
    host.stop().await.unwrap();
    measurements
}

/* === Tests === */
