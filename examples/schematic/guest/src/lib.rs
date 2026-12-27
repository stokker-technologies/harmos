/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// WebAssembly Component Adapter

#![allow(unsafe_code, reason = "The Author Supplies One Named Component Registration Symbol")]

/* === Modules === */

mod operations;
#[cfg(feature = "benchmark")]
mod transfer;

/* === Re-Exports === */

#[cfg(not(feature = "benchmark"))]
pub(crate) use operations::catalog;
#[cfg(feature = "benchmark")]
pub(crate) use transfer::catalog;

/* === Imports === */

use harmos::sdk::OperationPolicy;
use harmos::sdk::plugin::{Context, Plugin};
use harmos::sdk::wasm::{Initialize, Registration};

/* === Constants === */

const POLICY: OperationPolicy = OperationPolicy {
    timeout: Some(harmos::sdk::encoding::Duration { seconds: 10, nanos: 0 }),
    attempt_timeout: Some(harmos::sdk::encoding::Duration { seconds: 10, nanos: 0 }),
    cancellation_timeout: None,
    retries: None,
};

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

#[unsafe(no_mangle)]
pub fn harmos_register() -> Registration {
    let plugin = Plugin::new("schematic", env!("CARGO_PKG_VERSION"), |ctx| ctx.register(catalog())).expect("Register Plugin Declarations");
    Registration {
        capacity: 8,
        initialization_policy: Some(POLICY),
        shutdown_policy: Some(POLICY),
        on_initialize: Some(Initialize::new(async |_: &Context, configuration: Vec<u8>| {
            serde_json::from_slice::<()>(&configuration).map_err(|error| harmos::sdk::Error::Invalid(error.to_string()))?;
            Ok(())
        })),
        ..Registration::new(plugin)
    }
}

/* === Private Functions === */

/* === Tests === */
