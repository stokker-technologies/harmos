/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Harmos: Managed State, Undo, Recovery, Background Work and Typed Streams for Stateful Applications.
//!
//! The crate root is the application runtime of [`harmos_runtime`], enabled by the default `runtime` feature:
//! `harmos::Runtime`, `harmos::Application`, `harmos::state`, `harmos::storage` and `harmos::prelude`.
//!
//! [`sdk`] holds plugin authoring and generated-contract clients. It is always available and never needs the
//! runtime, so plugins and clients turn the default features off:
//!
//! ```sh
//! cargo add harmos --no-default-features
//! ```
//!
//! WebAssembly guests add the `wasm` feature.

/* === Modules === */

pub mod sdk;

/* === Re-Exports === */

#[cfg(feature = "runtime")]
#[doc(inline)]
pub use harmos_runtime::*;

/* === Imports === */

// Derives Name This Crate as `::harmos`, Also From Inside It.
extern crate self as harmos;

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
