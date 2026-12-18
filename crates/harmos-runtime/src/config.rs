/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Externally Supplied Runtime, Storage, Transport And Tooling Settings.

/* === Modules === */

/* === Re-Exports === */

pub use harmos_domain::config::*;

/* === Imports === */

// Standard Library Imports
#[cfg(feature = "plugin-guest")]
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
#[cfg(any(feature = "grpc", feature = "plugin-guest"))]
use std::time::Duration;

// Third Party Imports

// Local Imports
pub use crate::storage::config::{StorageRequestSettings, StorageResponseSettings, StorageSettings};
use crate::{Error, Result};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[cfg(feature = "grpc")]
#[derive(Clone, Copy, Debug)]
pub struct DecodeSettings {
    pub message_bytes: NonZeroUsize,
    pub retained_bytes: NonZeroUsize,
}

#[cfg(feature = "grpc")]
#[derive(Clone, Copy, Debug)]
pub struct EncodeSettings {
    pub message_bytes: NonZeroUsize,
    pub buffer_bytes: NonZeroUsize,
}

#[cfg(feature = "grpc")]
#[derive(Clone, Copy, Debug)]
pub struct GrpcServerSettings {
    pub calls: std::num::NonZeroUsize,
    pub decode: DecodeSettings,
    pub encode: EncodeSettings,
    pub input: crate::operations::StreamSettings,
    pub output: crate::operations::StreamSettings,
    pub opening_timeout: Duration,
}

#[cfg(feature = "grpc")]
#[derive(Clone, Debug)]
pub struct GrpcSettings {
    pub address: std::net::SocketAddr,
    pub operations: GrpcServerSettings,
    pub reflection: bool,
    pub tls: Option<tonic::transport::ServerTlsConfig>,
    pub connections: NonZeroUsize,
    pub calls_per_connection: NonZeroUsize,
    pub request_timeout: Duration,
    pub shutdown_timeout: Duration,
    // Browser Access Through gRPC-Web; None Serves Native gRPC Only.
    pub web: Option<GrpcWebSettings>,
}

// Browser Origins Admitted By CORS; gRPC-Web Request And Response Headers Are Always Allowed.
#[cfg(feature = "grpc")]
#[derive(Clone, Debug)]
pub struct GrpcWebSettings {
    // Exact Origins Such As https://app.example.com; Other Origins Receive No CORS Grant.
    pub origins: Vec<String>,
    // Extra Request Metadata Browsers May Send Beyond The gRPC-Web And Authorization Headers.
    pub request_headers: Vec<String>,
    // Extra Response Metadata Browsers May Read Beyond The gRPC Status Headers.
    pub response_headers: Vec<String>,
    pub preflight_max_age: Duration,
}

#[derive(Clone, Debug)]
pub struct ManagedStorageSettings {
    pub replay: crate::storage::ReadLimits,
    pub capture: crate::storage::ReadLimits,
    pub snapshots: Option<crate::state::SnapshotPolicy>,
    pub journal_tail: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct OperationSettings {
    pub queued: NonZeroUsize,
    pub lifecycle_queued: NonZeroUsize,
    pub preparation_bytes: Option<NonZeroUsize>,
}

#[cfg(feature = "plugin-guest")]
#[derive(Clone, Debug)]
pub struct PluginSettings {
    pub configuration: Vec<u8>,
    pub requires: Vec<harmos_operations::Requirement>,
    pub host_operations: Vec<crate::Identifier>,
    pub grants: Vec<harmos_operations::plugin::Grant>,
    pub initialization_timeout: Duration,
    pub shutdown_timeout: Duration,
    pub encoding_memory_bytes: NonZeroUsize,
    pub restart: PluginRestartSettings,
}

#[cfg(feature = "plugin-guest")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginRestartSettings {
    // Automatic Restarts Allowed Per Explicit Activation Cycle.
    pub retries: u32,
    pub backoff_base: Duration,
    pub backoff_cap: Duration,
}

#[cfg(feature = "plugin-guest")]
#[derive(Clone, Copy, Debug)]
pub struct PluginGuestSettings {
    pub stream_window: Option<NonZeroUsize>,
    pub component_bytes: NonZeroUsize,
    pub memory_bytes: NonZeroUsize,
    pub fuel: NonZeroU64,
    pub memories: NonZeroUsize,
    pub table_elements: NonZeroUsize,
    pub tables: NonZeroUsize,
    pub instances: NonZeroUsize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

#[cfg(feature = "plugin-guest")]
impl Default for PluginRestartSettings {
    fn default() -> Self {
        Self {
            retries: 0,
            backoff_base: Duration::from_millis(100),
            backoff_cap: Duration::from_secs(5),
        }
    }
}

#[cfg(feature = "plugin-guest")]
impl PluginRestartSettings {
    pub fn validate(&self) -> Result<()> {
        if self.backoff_base.is_zero()
            || self.backoff_cap < self.backoff_base
            || crate::clock::current().now().checked_add(self.backoff_cap).is_none()
        {
            return Err(Error::InvalidInput {
                field: "plugin restart backoff",
                reason: "requires positive representable bounds with base no greater than cap",
            });
        }
        Ok(())
    }
}

#[cfg(feature = "plugin-guest")]
impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            configuration: b"null".to_vec(),
            requires: Vec::new(),
            host_operations: Vec::new(),
            grants: Vec::new(),
            initialization_timeout: Duration::from_secs(5),
            shutdown_timeout: Duration::from_secs(30),
            encoding_memory_bytes: NonZeroUsize::new(4096).unwrap(),
            restart: PluginRestartSettings::default(),
        }
    }
}

#[cfg(feature = "plugin-guest")]
impl PluginSettings {
    pub fn validate(&self) -> Result<()> {
        self.restart.validate()?;
        for timeout in [self.initialization_timeout, self.shutdown_timeout] {
            if timeout.is_zero() || crate::clock::current().now().checked_add(timeout).is_none() {
                return Err(Error::InvalidInput {
                    field: "plugin lifecycle timeout",
                    reason: "must be positive and representable",
                });
            }
        }
        let grants: std::collections::BTreeSet<_> = self.host_operations.iter().collect();
        if grants.len() != self.host_operations.len() {
            return Err(Error::InvalidInput {
                field: "plugin host operations",
                reason: "grants must be unique",
            });
        }
        Ok(())
    }
}

#[cfg(feature = "plugin-guest")]
impl Default for PluginGuestSettings {
    fn default() -> Self {
        Self {
            stream_window: None,
            component_bytes: NonZeroUsize::new(64 * 1024 * 1024).unwrap(),
            memory_bytes: NonZeroUsize::new(64 * 1024 * 1024).unwrap(),
            fuel: NonZeroU64::new(10_000_000).unwrap(),
            memories: NonZeroUsize::new(1).unwrap(),
            table_elements: NonZeroUsize::new(65_536).unwrap(),
            tables: NonZeroUsize::new(8).unwrap(),
            instances: NonZeroUsize::new(8).unwrap(),
        }
    }
}
#[cfg(feature = "grpc")]
impl Default for GrpcServerSettings {
    fn default() -> Self {
        let message = harmos_protocol::transfer::default_message_bytes();
        // Wire Bytes, Conservative Protobuf Allocation and the Retained Attempt Clone.
        let bytes = message.checked_mul(std::num::NonZeroUsize::new(6).unwrap()).expect("representable default decoded transfer budget");
        let items = std::num::NonZeroUsize::new(16).unwrap();
        Self {
            calls: std::num::NonZeroUsize::new(64).unwrap(),
            decode: DecodeSettings {
                message_bytes: message,
                retained_bytes: bytes,
            },
            encode: EncodeSettings {
                message_bytes: message,
                buffer_bytes: std::num::NonZeroUsize::new(8192).unwrap(),
            },
            input: crate::operations::StreamSettings { items, bytes },
            output: crate::operations::StreamSettings { items, bytes },
            opening_timeout: Duration::from_secs(5),
        }
    }
}

#[cfg(feature = "grpc")]
impl Default for GrpcSettings {
    fn default() -> Self {
        Self {
            address: ([127, 0, 0, 1], 0).into(),
            operations: GrpcServerSettings::default(),
            reflection: false,

            tls: None,
            connections: NonZeroUsize::new(64).unwrap(),
            calls_per_connection: NonZeroUsize::new(32).unwrap(),
            request_timeout: Duration::from_secs(60),
            shutdown_timeout: Duration::from_secs(10),
            web: None,
        }
    }
}

impl OperationSettings {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.queued.get() > tokio::sync::Semaphore::MAX_PERMITS || self.lifecycle_queued.get() > tokio::sync::Semaphore::MAX_PERMITS {
            return Err(Error::InvalidInput {
                field: "operation queue capacity",
                reason: "capacity exceeds the semaphore claim limit",
            });
        }
        if self.preparation_bytes.is_some_and(|bytes| bytes.get() > tokio::sync::Semaphore::MAX_PERMITS || bytes.get() > u32::MAX as usize)
        {
            return Err(Error::InvalidInput {
                field: "operation preparation bytes",
                reason: "budget exceeds the semaphore byte-claim limit",
            });
        }
        Ok(())
    }
}

impl Default for OperationSettings {
    fn default() -> Self {
        Self {
            queued: NonZeroUsize::new(256).expect("nonzero ordinary admission bound"),
            lifecycle_queued: NonZeroUsize::new(256).expect("nonzero lifecycle admission bound"),
            preparation_bytes: None,
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
