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
use std::sync::Arc;
// Third Party Imports

// Local Imports

use super::Manager;
#[cfg(feature = "plugin-guest")]
use super::manager::Entry;

#[cfg(feature = "plugin-guest")]
use crate::guest::host::plugin::PluginScope;

#[cfg(feature = "plugin-guest")]
use crate::Error;
use crate::{Result, operations::Lane};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type BindCatalog = dyn Fn(&Manager) -> Result<()> + Send + Sync;

/* === Structs === */

#[derive(Clone)]
pub(crate) struct CatalogBinding {
    bind: Arc<BindCatalog>,
    pub(crate) factories: Vec<harmos_operations::execution::operations::OperationFactory>,
    lane: &'static str,
}

#[cfg(feature = "plugin-guest")]
pub struct Bindings<'a> {
    pub(super) operations: &'a Manager,
    pub(super) owner: &'a str,

    #[cfg(feature = "plugin-guest")]
    pub(super) scope: Option<&'a PluginScope>,

    pub(super) entries: Vec<Arc<Entry>>,
}

#[must_use = "retain plugin operation registration until shutdown settles its invocations"]
#[cfg(feature = "plugin-guest")]
pub struct PluginRegistration {
    scope: Arc<PluginScope>,
    operations: Manager,
    entries: Vec<Arc<Entry>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl CatalogBinding {
    pub(crate) fn new(catalog: crate::operations::Catalog, lane: Lane) -> Self {
        let factories = catalog.operations.clone();
        Self {
            bind: Arc::new(move |operations| operations.register_native(catalog.clone(), lane)),
            factories,
            lane: lane.name(),
        }
    }

    pub(crate) fn validate(
        &self, resources: &harmos_operations::execution::__private::ResourceSet, lanes: &crate::operations::LaneSet,
    ) -> Vec<harmos_operations::execution::StartupError> {
        let provided = Manager::provided_resources();
        let mut errors = Vec::new();
        for factory in &self.factories {
            errors.extend(factory.missing_resources(resources, &provided));
        }
        if !self.factories.is_empty() && !lanes.contains(self.lane) {
            errors.push(harmos_operations::execution::StartupError::UnknownLane { lane: self.lane });
        }
        errors
    }
    pub(crate) fn bind(&self, operations: &Manager) -> Result<()> {
        (self.bind)(operations)
    }
}

impl Manager {
    #[cfg(feature = "plugin-guest")]
    pub fn stage_plugin(&self, scope: &PluginScope, configure: impl FnOnce(&mut Bindings<'_>) -> Result<()>) -> Result<PluginRegistration> {
        if scope.is_closed() {
            return Err(Error::Closing { domain: "plugin scope" });
        }
        if scope.has_committed() {
            return Err(Error::InvalidInput {
                field: "operation catalog",
                reason: "plugin generation is already committed",
            });
        }
        let mut bindings = Bindings {
            operations: self,
            owner: scope.owner(),
            scope: Some(scope),
            entries: Vec::new(),
        };
        configure(&mut bindings)?;
        scope.validate_operations(bindings.entries.iter().map(|entry| entry.declared()))?;
        scope.validate_wire_contracts(bindings.entries.iter().filter_map(|entry| entry.contract.as_ref()))?;
        self.reserve(&bindings.entries)?;

        let receipt_scope = Arc::new(scope.clone());
        let staged = self
            .track_staging(&receipt_scope)
            .and_then(|_| self.validate_staging(&bindings.entries))
            .and_then(|_| scope.bind_operations())
            .and_then(|_| self.validate_staging(&bindings.entries));
        if let Err(error) = staged {
            scope.close_staging();
            self.fence(&bindings.entries, true);
            self.remove_settled(&bindings.entries);
            return Err(error);
        }
        Ok(PluginRegistration {
            scope: receipt_scope,
            operations: self.clone(),
            entries: bindings.entries,
        })
    }
}

#[cfg(feature = "plugin-guest")]
impl Bindings<'_> {
    pub fn catalog(&mut self, catalog: crate::operations::Catalog, lane: Lane) -> Result<()> {
        let entries = self.operations.native_entries(catalog, lane, self.owner, self.scope)?;
        self.entries.extend(entries);
        Ok(())
    }
}

#[cfg(feature = "plugin-guest")]
impl PluginRegistration {
    pub async fn shutdown(&mut self) -> Result<()> {
        self.scope.close();
        self.entries = self.operations.scope_entries(&self.scope);
        self.scope.unbind_operations();
        self.operations.fence(&self.entries, false);
        self.operations.settle_entries(&self.entries).await?;
        self.operations.resident.shutdown_plugin(&self.scope).await?;
        self.entries.clear();
        Ok(())
    }
}

#[cfg(feature = "plugin-guest")]
impl Drop for PluginRegistration {
    fn drop(&mut self) {
        self.scope.close();
        self.entries = self.operations.scope_entries(&self.scope);
        self.scope.unbind_operations();
        self.operations.fence(&self.entries, true);
        self.operations.remove_settled(&self.entries);
        // Running entries remain fenced and reserved in the manager. A later
        // reservation prunes settled tombstones; runtime shutdown drains all.
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
