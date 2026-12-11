/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

pub(crate) mod accumulate;
mod boxes;
pub(crate) mod buckets;
mod grid;
mod histogram;
mod order_stats;
mod quantiles;
#[cfg(test)]
mod reference;
mod summary;
mod totals;

/* === Re-Exports === */

pub use accumulate::Accumulator;
pub(crate) use accumulate::sort_values;
pub(crate) use boxes::BoxSummary;
pub use buckets::{Buckets, OrderedSummary, Point};
pub use grid::{Grid, GridBin};
pub(crate) use histogram::Histogram;
pub use quantiles::Quantiles;
#[cfg(test)]
pub use reference::{decimate, extrema, lttb, lttb_log};
pub(crate) use summary::Summary;
pub use totals::{Number, Totals};

/* === Imports === */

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
