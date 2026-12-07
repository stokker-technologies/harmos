/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/// Shrink Rust Executables, the Usual Cause of an Oversized Bundle.
const SHRINK: &str = "Build With `--release` or Turn Off Dependency Debug Info With `[profile.dev.package.\"*\"] debug = false`";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid plugin bundle: {0}")]
    Invalid(String),

    #[error("Bundle Plugin File `{path}`: {} MiB Exceeds the {} MiB File Limit; {SHRINK}", mebibytes(*.size), mebibytes(*.limit))]
    FileBytes { path: String, size: usize, limit: usize },

    #[error("Bundle Plugin Files: Their {} MiB Exceed the {} MiB Total Limit; {SHRINK}", mebibytes(*.size), mebibytes(*.limit))]
    TotalBytes { size: usize, limit: usize },

    #[error("Bundle Plugin Archive: {} MiB Exceeds the {} MiB Archive Limit; {SHRINK}", mebibytes(*.size), mebibytes(*.limit))]
    ArchiveBytes { size: usize, limit: usize },

    #[error(
        "Bundle Plugin Manifest: {} MiB Exceeds the {} MiB Manifest Limit; Declare Fewer Files or Smaller Registration Payloads",
        mebibytes(*.size),
        mebibytes(*.limit)
    )]
    ManifestBytes { size: usize, limit: usize },

    #[error("Bundle Plugin Files: {count} Files Exceed the {limit} File Limit; Combine Small Files Into One Data File")]
    FileCount { count: usize, limit: usize },

    #[error(
        "Bundle Plugin File `{path}`: {count} Registrations Exceed the {limit} Registration Limit; Split Them Across Several Executables"
    )]
    RegistrationCount { path: String, count: usize, limit: usize },

    #[error(
        "Bundle Guest Registration: {} MiB Exceeds the {} MiB Registration Limit; Declare Fewer Operations or Smaller Schemas",
        mebibytes(*.size),
        mebibytes(*.limit)
    )]
    GuestRegistrationBytes { size: usize, limit: usize },

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// Render Bytes as MiB With One Decimal; Rust Formatting Never Groups Digits or Follows the Locale.
fn mebibytes(bytes: usize) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/* === Tests === */
