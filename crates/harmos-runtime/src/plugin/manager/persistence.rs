/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// In-Memory Plugin Registry

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::fmt::Display;
// Third Party Imports
use prost::Message;
// Local Imports
use super::Error;
use harmos_protocol::host;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The Manager's Entry Set, Held in Memory; the Application Installs Its Entries at Every Start.
#[derive(Clone)]
pub(super) struct Registry {
    pub next_revision: u64,
    pub entries: BTreeMap<String, SavedEntry>,
    pub creates: BTreeMap<String, SavedMutation>,
}

#[derive(Clone)]
pub(super) struct SavedEntry {
    pub entry: Vec<u8>,
    pub state_key: u64,
    pub executable: Option<String>,
    pub executable_digest: Option<[u8; 32]>,
    pub generation: u64,
    pub settings: Vec<u8>,
    pub settings_revision: Vec<u8>,
    pub settings_receipts: BTreeMap<String, SavedMutation>,
    pub replacements: BTreeMap<String, SavedMutation>,
}

#[derive(Clone)]
pub(super) struct SavedMutation {
    pub request: Vec<u8>,
    pub response: Vec<u8>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Registry {
    pub fn empty() -> Result<Self, Error> {
        // Revisions Are Opaque and Live Only for This Process; a Random Start Refuses a Revision Read Before a Restart.
        let mut start = [0_u8; 4];
        getrandom::fill(&mut start).map_err(|error| problem("Create Plugin Revisions", error))?;
        Ok(Self {
            next_revision: u64::from(u32::from_be_bytes(start)) << 32 | 1,
            entries: BTreeMap::new(),
            creates: BTreeMap::new(),
        })
    }
    pub fn revision(&mut self) -> Result<Vec<u8>, Error> {
        let revision = self.next_revision;
        self.next_revision =
            revision.checked_add(1).ok_or_else(|| Error::new("exhausted", "Set Plugin Revision", "restart the plugin manager"))?;
        Ok(revision.to_be_bytes().to_vec())
    }
    pub fn values(&self) -> Result<BTreeMap<String, host::PluginEntry>, Error> {
        self.entries
            .iter()
            .map(|(name, saved)| {
                let entry = host::PluginEntry::decode(saved.entry.as_slice()).map_err(|error| problem("Restore Plugin Entry", error))?;
                Ok((name.clone(), entry))
            })
            .collect()
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(super) fn problem(action: &str, source: impl Display) -> Error {
    Error::new("manager_failure", format!("{action}: {source}"), "correct the reported cause and retry the action")
}

/* === Tests === */
