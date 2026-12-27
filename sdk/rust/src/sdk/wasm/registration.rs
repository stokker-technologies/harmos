/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// WebAssembly Component Adapter

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use crate::sdk::{
    Context, Error, Plugin, Result,
    operation::{Handler, LocalFuture},
    plugin::{Cleanup, Hook},
};

use std::{result, sync::Arc};
use tonic::Status;

// Standard Library Imports

// Third Party Imports

// Local Imports
use harmos_protocol::model::OperationPolicy;
use harmos_protocol::plugin::GuestRegistration;
use harmos_protocol::plugin::GuestRequirement;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A Guest Component's Plugin and Lifecycle; Compose It With `..Registration::new(plugin)`.
pub struct Registration {
    pub plugin: Plugin,
    /// How Many Operations Run at Once.
    pub capacity: usize,
    pub initialization_policy: Option<OperationPolicy>,
    pub shutdown_policy: Option<OperationPolicy>,
    pub on_initialize: Option<Initialize>,
    pub on_shutdown: Option<Hook>,
    /// Runs After Shutdown Settles, Including a Cancelled or Failed Shutdown.
    pub on_cleanup: Vec<Cleanup>,
}

/// Receives the Guest's Configuration Before Any Operation Runs.
pub struct Initialize(pub(crate) Arc<dyn Handler>);

struct Configure<H>(H);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Initialize {
    pub fn new<H>(initialize: H) -> Self
    where
        H: for<'a> AsyncFn(&'a Context, Vec<u8>) -> Result<()> + Send + Sync + 'static,
    {
        Self(Arc::new(Configure(initialize)))
    }
}

impl Registration {
    pub fn new(mut plugin: Plugin) -> Self {
        // A Guest Runs Inside the Host, Which Reads Its Own Files; Native Builds of a Guest Declare the Same.
        plugin.catalog.files.clear();
        Self {
            plugin,
            capacity: 1,
            initialization_policy: None,
            shutdown_policy: None,
            on_initialize: None,
            on_shutdown: None,
            on_cleanup: Vec::new(),
        }
    }

    /// Inspect metadata without entering any lifecycle or operation callback.
    pub fn metadata(&self) -> Result<GuestRegistration> {
        if self.capacity == 0 {
            return Err(Error::Invalid("Guest Operation Capacity Must Be Positive".into()));
        }
        if !self.plugin.catalog.files.is_empty() {
            return Err(Error::Invalid("Register Guest: Give the Plugin to Registration::new".into()));
        }
        if !self.plugin.catalog.observers.is_empty() || self.plugin.catalog.streams.iter().any(|stream| stream.producer.is_some()) {
            return Err(Error::Invalid("Guest Streams Publish Through Their Invocation Context".into()));
        }
        let declarations = self.plugin.declarations()?;
        let requirements = self
            .plugin
            .catalog
            .requirements
            .iter()
            .zip(&declarations.requires)
            .map(|(required, contract)| GuestRequirement {
                id: required.id.clone(),
                request: required.request.clone(),
                response: required.response.clone(),
                fingerprint: contract.fingerprint.clone(),
            })
            .collect();
        Ok(GuestRegistration {
            id: self.plugin.id.clone(),
            version: self.plugin.version.clone(),
            declarations: Some(declarations),
            initialization: self.initialization_policy,
            shutdown: self.shutdown_policy,
            requirements,
            message_bytes: harmos_protocol::transfer::message_bytes(&self.plugin.transfer)
                .filter(|bytes| bytes.get() <= u32::MAX as usize)
                .ok_or_else(|| {
                    Error::Invalid(
                        "Register Guest: MessageSettings.message_bytes cannot carry StorageTransferSettings.chunk_bytes plus framing"
                            .into(),
                    )
                })
                .map(|_| harmos_protocol::transfer::default_message_bytes().get() as u64)?,
        })
    }
}
impl<H> Handler for Configure<H>
where
    H: for<'a> AsyncFn(&'a Context, Vec<u8>) -> Result<()> + Send + Sync + 'static,
{
    fn validate(&self, _: &[u8]) -> result::Result<(), Status> {
        Ok(())
    }

    fn execute<'a>(&'a self, context: &'a Context, configuration: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move { (self.0)(context, configuration).await.map(|()| Vec::new()) })
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
