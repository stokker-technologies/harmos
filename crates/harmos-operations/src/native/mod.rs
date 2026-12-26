/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Native Built-In Operations

/* === Modules === */

pub mod access;
pub mod clock;
mod error;
pub mod facilities;
pub mod lifecycle;
pub mod plugins;
pub mod status;

/* === Re-Exports === */

pub use crate::host::host_catalog;
pub use crate::storage::storage_catalog;
pub use crate::streams::streams_catalog;
pub use error::Error;
pub use lifecycle::lifecycle_catalog;

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Result<T> = std::result::Result<T, Error>;

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub fn builtins_catalog() -> crate::execution::operations::Catalog {
    let catalogs = [host_catalog(), lifecycle_catalog(), storage_catalog(), streams_catalog()];
    crate::execution::operations::Catalog {
        name: "harmos.builtins",
        operations: catalogs.into_iter().flat_map(|catalog| catalog.operations).collect(),
        services: vec![],
    }
}

/* === Private Functions === */

/* === Tests === */
