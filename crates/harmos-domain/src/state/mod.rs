/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

mod entry;
mod envelope;
mod record;
mod record_registry;
mod state_catalog;
mod transaction;

/* === Re-Exports === */

pub use entry::{At, CausationId, CorrelationId, Entry, Link, Metadata, Position, PrincipalId, Receipt, RequestKey, Timestamp};
pub use envelope::{DefinitionId, Envelope, FactSource, Kind, SystemFact};
pub use record::{CatalogCodec, PreparationError, Prepared, Record, RecordEntry, Records};
pub use record_registry::{RecordRegistry, RegistryEntry};
pub use state_catalog::{StateCatalog, StateDecoder, StateEntry, StateInverse, TransactionEntry, Undo, UndoInverse};
pub use transaction::{DecodeError, Invertible, Never, Transaction};

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// One Restoration Step: the Current Value, or a Superseded Payload Upgraded to the Next Revision.
pub(crate) enum Restored<C> {
    Value(C),
    Upgraded { version: u32, payload: serde_json::Value },
}

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Upgrade One Superseded Payload to Its Successor's Revision and Encoding.
pub(crate) fn upgrade_payload<T>(payload: &serde_json::Value) -> Result<serde_json::Value, serde_json::Error>
where
    T: crate::Superseded + serde::de::DeserializeOwned,
    T::Next: serde::Serialize,
{
    let old = <T as serde::Deserialize>::deserialize(payload)?;
    let next = old.upgrade().map_err(serde::de::Error::custom)?;
    serde_json::to_value(next)
}

/* === Private Functions === */

/* === Tests === */
