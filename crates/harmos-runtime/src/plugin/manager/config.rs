/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Plugin Manager Policy

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{num::NonZeroUsize, path::PathBuf};
// Third Party Imports
use prost::Message;
// Local Imports
use super::Error;
use crate::{bundle::Limits, plugin::grpc::PlacementSettings};
use harmos_protocol::host;
use harmos_protocol::model;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug)]
pub struct PluginManagerSettings {
    pub namespace: String,
    pub state: PluginStateSettings,
    /// Where Verified Bundles Unpack; Disposable, Since the Application Installs Its Entries at Every Start.
    pub directory: PathBuf,
    pub target: String,
    pub placement: PlacementSettings,
    pub bundle: Limits,
    pub entries: NonZeroUsize,
    pub create_receipts: NonZeroUsize,
    pub command_capacity: NonZeroUsize,
    pub retained_cuts: NonZeroUsize,
    pub watch_capacity: NonZeroUsize,
    pub response_bytes: NonZeroUsize,
}

/// Policy of the Durable Plugin State Operations.
#[derive(Clone, Copy, Debug)]
pub struct PluginStateSettings {
    /// Maximum Encoded Replacement Value Accepted by Put.
    pub max_bytes: NonZeroUsize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Default for PluginStateSettings {
    fn default() -> Self {
        Self {
            max_bytes: NonZeroUsize::new(1024 * 1024).expect("positive plugin state bound"),
        }
    }
}

impl PluginManagerSettings {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if self.namespace.is_empty() || self.target.is_empty() || !self.directory.is_absolute() {
            return Err(Error::new(
                "invalid_settings",
                "Configure Plugin Management",
                "supply a namespace, native target and absolute installation directory",
            ));
        }
        if self.placement.reconnect_delay.is_zero() || self.placement.stop_grace.is_zero() {
            return Err(Error::new("invalid_settings", "Configure Plugin Placement", "supply positive placement durations"));
        }
        if self.command_capacity.get() > tokio::sync::Semaphore::MAX_PERMITS
            || self.watch_capacity.get() > tokio::sync::Semaphore::MAX_PERMITS
        {
            return Err(Error::new(
                "invalid_settings",
                "Configure Plugin Queues",
                "supply capacities representable by the runtime channels",
            ));
        }
        let boundary = model::ReadCut {
            positions: vec![model::Position {
                history: Some(model::History {
                    store: self.namespace.clone(),
                    epoch: crate::bundle::digest(&[]),
                }),
                sequence: u64::MAX,
            }],
            revisions: vec![],
        };
        for action in [super::actor::CAPACITY_ACTION, super::actor::GAP_ACTION] {
            let response = host::PluginsWatchResponse {
                resolved_at: Some(boundary.clone()),
                event: Some(host::plugins_watch_response::Event::ResyncRequired(action.into())),
            };
            if response.encoded_len() > self.response_bytes.get() {
                return Err(Error::new(
                    "invalid_settings",
                    "Configure Plugin Read Responses",
                    "provide capacity for a position and its resynchronization action",
                ));
            }
        }
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
