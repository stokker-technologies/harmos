/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Conditional Plugin Registry

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::Arc;
// Third Party Imports
use prost::Message;
// Local Imports
use super::Error;
use harmos_protocol::host;
use harmos_protocol::model::SettingValues;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What the Application Keeps for Its Plugins Outside Evidence Storage.
///
/// Managed plugins are the bundles in the manager directory; this names their enabled flag, origin and
/// settings, and the remote entries that have no bundle. Guest entries register at every start and are absent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginsConfig {
    pub entries: BTreeMap<String, ConfiguredPlugin>,
}

/// One Entry's Durable Configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfiguredPlugin {
    /// The gRPC URL of a remote entry; `None` for a bundle in the manager directory.
    pub remote: Option<String>,
    pub enabled: bool,
    pub origin: String,
    pub settings: SettingValues,
}

/// The In-Memory Entry Set; Its Durable Projection Is the Plugin Directory and the Application's Configuration.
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

pub(super) struct Store {
    config: Arc<dyn PluginStore>,
    saved: PluginsConfig,
}

/* === Enums === */

/* === Traits === */

/// Loads and Saves the Plugin Configuration Wherever the Application Keeps It.
pub trait PluginStore: Send + Sync {
    fn load(&self) -> Result<PluginsConfig, String>;
    fn save(&self, config: &PluginsConfig) -> Result<(), String>;
}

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

impl Store {
    pub fn open(config: Arc<dyn PluginStore>) -> Result<(Self, PluginsConfig), Error> {
        let saved = config.load().map_err(|error| problem("Load Plugin Configuration", error))?;
        Ok((Self { config, saved: saved.clone() }, saved))
    }
    /// Save the Registry's Durable Projection When It Changed; Entries Whose Bundle Was Removed Keep Their Configuration.
    pub fn save(&mut self, registry: &Registry) -> Result<(), Error> {
        let next = self.project(registry)?;
        self.write(next)
    }
    fn project(&self, registry: &Registry) -> Result<PluginsConfig, Error> {
        let mut next = PluginsConfig::default();
        for (name, saved) in &registry.entries {
            let entry = host::PluginEntry::decode(saved.entry.as_slice()).map_err(|error| problem("Save Plugin Configuration", error))?;
            let remote = match entry.placement.as_ref().and_then(|placement| placement.kind.as_ref()) {
                Some(host::plugin_placement::Kind::Remote(remote)) => Some(remote.url.clone()),
                Some(host::plugin_placement::Kind::Managed(_)) => None,
                _ => continue,
            };
            let settings = if saved.settings.is_empty() {
                SettingValues::default()
            } else {
                SettingValues::decode(saved.settings.as_slice()).map_err(|error| problem("Save Plugin Settings", error))?
            };
            next.entries.insert(
                name.clone(),
                ConfiguredPlugin {
                    remote,
                    enabled: entry.value.is_some_and(|value| value.enabled),
                    origin: entry.origin,
                    settings,
                },
            );
        }
        for (name, dormant) in &self.saved.entries {
            if dormant.remote.is_none() && !registry.entries.contains_key(name) {
                next.entries.insert(name.clone(), dormant.clone());
            }
        }
        Ok(next)
    }
    /// The Configuration an Entry Has Now: Its Current Values, Else What Was Kept While Its Bundle Was Away.
    pub fn configured(&self, registry: &Registry, name: &str) -> Result<Option<ConfiguredPlugin>, Error> {
        let mut current = if registry.entries.contains_key(name) { self.project(registry)? } else { self.saved.clone() };
        Ok(current.entries.remove(name))
    }
    /// Forget an Entry the Operator Deleted, Rather Than Keep It for a Bundle That May Return.
    pub fn forget(&mut self, registry: &Registry, name: &str) -> Result<(), Error> {
        let mut next = self.saved.clone();
        next.entries.remove(name);
        self.saved = next;
        self.save(registry)
    }
    fn write(&mut self, next: PluginsConfig) -> Result<(), Error> {
        if next == self.saved {
            return Ok(());
        }
        self.config.save(&next).map_err(|error| problem("Save Plugin Configuration", error))?;
        self.saved = next;
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(super) fn problem(action: &str, source: impl Display) -> Error {
    Error::new("manager_failure", format!("{action}: {source}"), "correct the reported cause and retry the action")
}

/* === Tests === */
