/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Opt-in usage reports for desktop applications.
//!
//! An application counts use by day and sends a report of fixed fields, only while its user shares it. Turning
//! sharing off discards what was not sent, and [`Usage::delete`] removes what was. [`Report`] is the complete
//! list of what can be sent. The application supplies the consent question, the setting and the HTTP client.

// Opt-In Usage Reports: the Schema Applications and the Server Share, and the Client That Sends Them

/* === Modules === */

mod client;
mod schema;

/* === Re-Exports === */

pub use client::{Config, Error, IDLE, Post, Usage};
pub use schema::{ActiveTime, App, Day, Deletion, Installation, Invalid, MAX_AGE, MAX_COUNT, MAX_DAYS, Report, SCHEMA, UsageDay, Version};
