/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Failures That Stop the Server or One Request.

/* === Type Aliases === */

pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Enums === */

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Setting(String),

    #[error("the database is from a newer version of this server; Run that version or a later one")]
    NewerDatabase,

    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("network: {0}")]
    Network(#[from] std::io::Error),

    #[error("a database task stopped early")]
    Interrupted,
}
