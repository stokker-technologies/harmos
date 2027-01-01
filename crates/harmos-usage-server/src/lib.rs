/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Server That Collects Opt-In Usage Reports: Daily Entries for 90 Days, Weekly Totals for Good and a Private Page.

/* === Modules === */

pub mod config;
mod error;
mod limits;
mod page;
mod service;
mod store;
mod totals;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use service::{Clock, Service, healthy, run};
pub use store::KEPT_DAYS;
pub use totals::SMALLEST_GROUP;
