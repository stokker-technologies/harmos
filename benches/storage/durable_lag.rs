/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Saved-Position Lag From Admission To Durability.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{num::NonZeroU32, sync::Arc};

// Third Party Imports

// Local Imports
use harmos_storage::bench_support::durable_lag::{self, Load};
use harmos_storage::*;

/* === Constants === */

const REPETITIONS: usize = 5;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Run Each Load On A Fresh Isolated Store, Then Publish Its Repetitions.
pub fn run(runtime: &tokio::runtime::Runtime) {
    for load in [Load::SmallHighRate, Load::MultiMegabyte, Load::Mixed] {
        let runs = (0..REPETITIONS).map(|_| runtime.block_on(once(load))).collect::<Vec<_>>();
        durable_lag::report(load, &runs);
    }
}

/* === Private Functions === */

async fn once(load: Load) -> durable_lag::Measurement {
    let history = StoreHistory {
        store: Identifier::new("durable-lag").unwrap(),
        epoch: Identifier::new("benchmark").unwrap(),
    };
    let storage = super::start(StorageBackends {
        primary: Arc::new(memory::Backend::new(history.clone())),
        state: Arc::new(memory::RecoveryBackend::new(history)),
    })
    .await;
    let schema = SchemaKey {
        id: Identifier::new("payload").unwrap(),
        version: NonZeroU32::MIN,
        payload_encoding: PayloadEncoding::PostcardV1,
    };
    // Persist The Same Payload Schema Used By Every Load.
    let graph = schema::graph::Schema::from_declaration(
        <durable_lag::Payload as schema::Described>::DEFINITION,
        &harmos_domain::config::SchemaSettings::default(),
    )
    .unwrap();
    storage.write_schema(schema.clone(), graph).await.unwrap();
    storage.flush().await.unwrap();
    let measurement = durable_lag::run(&storage, &schema, load).await.unwrap();
    storage.close().await.unwrap();
    measurement
}

/* === Tests === */
