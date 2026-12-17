/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

mod admission;
mod construction;
mod entry;
mod grants;
mod inspection;
mod lookup;
mod plugin_grpc;
mod registration;
mod registry;
mod retirement;
mod shutdown;
mod staging;
mod submission;

mod discovery;

mod residents;

/* === Re-Exports === */

pub(crate) use plugin_grpc::GrpcAdmission;

/* === Imports === */

// Standard Library Imports
use std::any::Any;
use std::collections::BTreeMap;
#[cfg(feature = "grpc")]
use std::sync::Weak;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
// Third Party Imports
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
// Local Imports
use super::admission::{Admission, Lanes};
use super::binding::Typed;
use super::caller::{Origin, Source};
use super::lane;
use super::{OperationGeneration, OperationInstanceId, Running};
use harmos_operations::clock::WindDown;

use super::instances::Instances;
#[cfg(feature = "plugin-guest")]
use crate::guest::host::plugin::PluginScope;
use crate::operations::{OperationDefinition, RequestShape};
use crate::plugin::grpc::facade;
use crate::supervision::instance::Instance;
use crate::{Error, Identifier, Result, operations::Lane, operations::Scope, state::Position};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone)]
pub struct OperationManager {
    inner: Manager,
}

#[derive(Clone)]
pub struct Manager {
    pub(crate) registry: Arc<Registry>,
    pub(super) schema_settings: Arc<crate::config::SchemaSettings>,
    pub(super) instances: Arc<Instances>,
    pub(super) lanes: Arc<Lanes>,
    pub(crate) preparation: Option<Budget>,
    pub(super) context: Arc<std::sync::OnceLock<super::CallContext>>,
    pub(crate) resident: super::resident::Registry,
}

/// The Operation Preparation Byte Budget and the Total It Started With.
#[derive(Clone)]
pub(crate) struct Budget {
    pub(crate) bytes: Arc<Semaphore>,
    pub(crate) total: usize,
}

#[cfg(feature = "plugin-guest")]
#[derive(Clone)]
pub(crate) struct WeakOperationManager {
    schema_settings: std::sync::Weak<crate::config::SchemaSettings>,
    registry: std::sync::Weak<Registry>,
    instances: std::sync::Weak<Instances>,
    lanes: std::sync::Weak<Lanes>,
    preparation: Option<(std::sync::Weak<Semaphore>, usize)>,
    context: std::sync::Weak<std::sync::OnceLock<super::CallContext>>,
    resident: super::resident::WeakRegistry,
}

pub(crate) struct Registry {
    pub(crate) plugin_calls: OnceLock<facade::Host>,
    /// The Configured `plugins.load` Policy (`GrpcPluginSettings::policy`).
    pub(crate) plugin_load: super::OperationPolicy,
    /// The Standard-Error Tail Bound of Managed Startups (`GrpcPluginSettings::startup_output`).
    pub(crate) startup_output: crate::plugin::grpc::StartupOutput,
    /// The Runtime-Owned Bootstrap Listener Managed Plugins Announce To.
    pub(crate) launches: crate::plugin::grpc::Launches,
    pub(crate) access: Arc<harmos_operations::access::AccessAccess>,
    pub(crate) status: Arc<harmos_operations::status::StatusAccess>,
    pub(crate) status_owner: std::sync::Mutex<Option<Arc<crate::services::status::Status>>>,
    pub(crate) status_started: prost_types::Timestamp,
    pub(crate) service_runner: crate::services::ServiceRunner,
    middleware: super::middleware::Configuration,
    state: Mutex<State>,
}

#[cfg(feature = "plugin-guest")]
pub(crate) struct GenerationCommit<'a> {
    _state: std::sync::MutexGuard<'a, State>,
}

struct State {
    closing: bool,
    entries: BTreeMap<String, BTreeMap<String, Arc<Entry>>>,

    #[cfg(feature = "plugin-guest")]
    staging: Vec<std::sync::Weak<PluginScope>>,

    #[cfg(feature = "grpc")]
    grpc: BTreeMap<String, std::sync::Weak<Entry>>,

    #[cfg(feature = "grpc")]
    grpc_services: std::collections::BTreeSet<String>,
}

pub(super) struct Entry {
    pub(super) carrier: harmos_operations::execution::__private::ResourceSet,
    owner: Identifier,
    definition: OperationDefinition,
    pub(super) contract: Option<crate::operations::Contract>,

    #[cfg(feature = "grpc")]
    pub(super) grpc: Option<crate::grpc::routing::Handler>,

    pub(super) generation: OperationGeneration,
    lane: lane::Admission,

    // A resident control runs until cancelled, even while its plugin retires.
    active: AtomicBool,
    publication: Arc<AtomicBool>,
    retirement: AtomicU8,
    pending: Mutex<BTreeMap<OperationInstanceId, Arc<Instance>>>,
    pub(in crate::operations) binding: Arc<dyn Any + Send + Sync>,

    pub(super) wire: Option<super::wire::Dispatch>,

    #[cfg(feature = "plugin-guest")]
    plugin: Option<PluginScope>,

    #[cfg(feature = "plugin-guest")]
    pub(super) sdk: Option<harmos_operations::lifecycle::Action>,
}

pub(super) struct Submission {
    pub(super) submitted: tokio::time::Instant,
    pub(super) entry: Arc<Entry>,
    pub(super) cause: Option<Position>,
    pub(super) preparation: Option<OwnedSemaphorePermit>,
}

// The caller's grant authority for one admitted request. Typed bindings check
// the request grant at admission; encoded bindings learn it from the provider
// while preparing and check it before any attempt runs.
#[derive(Clone, Debug)]
pub(super) struct GrantAuthority {
    owner: String,
    operation: String,

    // A cross-owner plugin caller and its declared requirement for this operation.
    #[cfg(feature = "plugin-guest")]
    plugin: Option<(String, Option<harmos_operations::inventory::contracts::Required>)>,

    // External Authority Never Replaces A Plugin Caller's Own Requirement.
    external: Option<crate::operations::authorization::Authorization>,
}

/* === Enums === */

#[repr(u8)]
enum Retirement {
    Retained,
    Abandoned,
    Explicit,
    Runtime,
}

/* === Traits === */

/* === Implementations === */

impl Manager {
    pub(crate) fn clock(&self) -> &crate::clock::Clock {
        &self.instances.clock
    }

    pub(crate) fn transfer_message_bytes(&self) -> std::num::NonZeroUsize {
        self.resources().resource::<harmos_storage::StorageManager>().map_or_else(
            |_| harmos_protocol::transfer::message_bytes(&Default::default()).expect("valid default transfer size"),
            |storage| storage.settings().transfer_message_bytes(),
        )
    }

    pub(crate) fn resources(&self) -> &harmos_operations::execution::__private::ResourceSet {
        &self.instances.resources
    }

    pub(super) fn resources_for(&self, entry: &Entry) -> harmos_operations::execution::__private::ResourceSet {
        let mut resources = harmos_operations::execution::ExecutionContext::new(entry.carrier.clone(), super::CallContext::default())
            .with_resources(self.resources().clone())
            .resources()
            .clone();
        resources.replace(self.registry.access.clone());
        resources.replace(self.registry.status.clone());
        resources.replace(Arc::new(self.resources().resource::<harmos_storage::StorageManager>().ok()));
        // A Scoped Unit Gives Each Call Its Own Clock So Admission Can Register Its Wait.
        let clock = match self.call_context().get::<Arc<super::clock::Unit>>() {
            Some(unit) => {
                let windows = self.call_context().get::<super::clock::WindowCall>().is_none().then(|| unit.windows.clone());
                harmos_operations::clock::ClockAccess(Arc::new(super::clock::Registered::new(
                    unit.clock.clone(),
                    windows,
                    unit.wind_down.clone(),
                )))
            }
            None if self.call_context().get::<WindDown>().is_some() => {
                let wind_down = self.call_context().get::<WindDown>().expect("scope wind-down").clone();
                harmos_operations::clock::ClockAccess(Arc::new(super::clock::Registered::new(self.clock().clone(), None, wind_down)))
            }
            None => self
                .call_context()
                .get::<harmos_operations::clock::ClockAccess>()
                .cloned()
                .unwrap_or_else(|| harmos_operations::clock::ClockAccess(Arc::new(super::clock::Clock(self.clock().clone())))),
        };
        resources.replace(Arc::new(clock));
        resources
    }
}

#[cfg(feature = "plugin-guest")]
impl std::fmt::Debug for WeakOperationManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("WeakOperationManager").finish_non_exhaustive()
    }
}

#[cfg(feature = "plugin-guest")]
impl WeakOperationManager {
    pub(crate) fn upgrade(&self) -> Option<Manager> {
        Some(Manager {
            schema_settings: self.schema_settings.upgrade()?,
            registry: self.registry.upgrade()?,
            instances: self.instances.upgrade()?,
            lanes: self.lanes.upgrade()?,
            preparation: match &self.preparation {
                Some((bytes, total)) => Some(Budget { bytes: bytes.upgrade()?, total: *total }),
                None => None,
            },
            context: self.context.upgrade()?,
            resident: self.resident.upgrade()?,
        })
    }
}

#[cfg(feature = "plugin-guest")]
impl Manager {
    pub(crate) fn downgrade(&self) -> WeakOperationManager {
        WeakOperationManager {
            schema_settings: Arc::downgrade(&self.schema_settings),
            registry: Arc::downgrade(&self.registry),
            instances: Arc::downgrade(&self.instances),
            lanes: Arc::downgrade(&self.lanes),
            preparation: self.preparation.as_ref().map(|budget| (Arc::downgrade(&budget.bytes), budget.total)),
            context: Arc::downgrade(&self.context),
            resident: self.resident.downgrade(),
        }
    }
}

impl OperationManager {
    pub fn clock(&self) -> &crate::clock::Clock {
        self.inner.clock()
    }

    pub(crate) fn new(inner: Manager) -> Self {
        Self { inner }
    }

    pub(crate) fn execution(&self) -> Manager {
        self.inner.clone()
    }

    pub async fn register_operation(
        &self, operation: crate::operations::OperationFactory, lane: crate::operations::Lane,
    ) -> ::core::result::Result<(), crate::Error> {
        self.register_batch(crate::operations::Registration::new(lane).entry(operation)).await
    }

    pub async fn register_catalog(&self, catalog: crate::operations::Catalog, lane: crate::operations::Lane) -> Result<()> {
        self.register_batch(crate::operations::Registration::catalog(catalog, lane)?).await
    }

    pub async fn register_batch(&self, registration: crate::operations::Registration) -> Result<()> {
        self.inner.register_native(registration)
    }

    pub async fn unregister(&self, id: &harmos_domain::QualifiedId) -> Result<()> {
        self.inner.unregister(id).await
    }

    pub fn with_context(&self, context: super::CallContext) -> Self {
        Self::new(self.inner.with_context(context))
    }
}

impl std::ops::Deref for OperationManager {
    type Target = Manager;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/* === Public Functions === */

/* === Private Functions === */

#[cfg(feature = "plugin-guest")]
fn grant_allowed(
    required: Option<&harmos_operations::inventory::contracts::Required>, grant: Option<&harmos_operations::plugin::Grant>,
) -> bool {
    match grant {
        None => true,
        Some(grant) => required.is_some_and(|required| required.grants(grant)),
    }
}

async fn settle(entry: &Entry) -> Result<()> {
    let pending = entry.pending.lock().expect("operation settlement lock is healthy").clone();
    for settled in pending.into_values() {
        settled.settle().await.map_err(|source| Error::OperationSettlement { source })?;
    }
    Ok(())
}

/* === Tests === */
