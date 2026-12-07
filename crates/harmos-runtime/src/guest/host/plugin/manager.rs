/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

mod retirement;

/* === Re-Exports === */

pub use retirement::{PluginCleanup, PluginCleanupStatus};

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{Arc, Mutex};
// Third Party Imports
use tokio::sync::{broadcast, watch};
// Local Imports
use super::{
    DispatchError, GuestInventory, PluginBackend, PluginCaller, PluginDefinition, PluginDefinitions, PluginEvent, PluginEventKind,
    PluginEvents, PluginFailureClass, PluginGeneration, PluginKind, PluginScope, PluginState, PluginStatus, ReloadImpact, Router,
};
use crate::supervision::cleanup::{Cleanup, Finalize, Resource};
use crate::{Error, Result};

/* === Constants === */

const EVENTS: usize = 64;

/* === Macros === */

/* === Type Aliases === */

type Observer = dyn Fn(&str, Option<PluginStatus>) + Send + Sync;
type CleanupOwner = Arc<Cleanup<Box<dyn Resource>>>;
type Stop<G, E> = for<'a> fn(&'a PluginDefinition, &'a PluginScope, &'a mut PluginBackend<G, E>) -> Finalize<'a>;

/* === Structs === */

pub struct PluginManager<G, E> {
    definitions: BTreeMap<String, PluginDefinition>,
    instances: BTreeMap<String, PluginInstance<G, E>>,
    inventory: GuestInventory,
    router: Router,
    failed: BTreeSet<String>,
    attempts: BTreeMap<String, u64>,
    last_failures: BTreeMap<String, String>,
    failure_classes: BTreeMap<String, PluginFailureClass>,
    restarts: BTreeMap<String, Restart>,
    revision: u64,
    events: broadcast::Sender<PluginEvent>,
    observer: Option<Arc<Observer>>,
    retirement: Option<retirement::Wait>,
    cleanup: PluginCleanup,
    executor: Option<tokio::runtime::Handle>,
    retain: fn(&mut PluginInstance<G, E>),
}

struct Restart {
    settings: crate::config::PluginRestartSettings,
    spent: u32,
    next: Option<tokio::time::Instant>,
}

pub struct PluginInstance<G, E> {
    definition: PluginDefinition,
    generation: PluginGeneration,
    scope: PluginScope,
    state: watch::Sender<PluginState>,
    backend: Option<PluginBackend<G, E>>,
    stop: Stop<G, E>,
    cleanup: Option<CleanupOwner>,
}

struct Retiring<G, E> {
    definition: PluginDefinition,
    scope: PluginScope,
    backend: PluginBackend<G, E>,
    stop: Stop<G, E>,
}

pub struct PluginLifecycleAuthority<'a> {
    scope: &'a PluginScope,
    phase: PluginLifecyclePhase,
    backend_kind: PluginKind,
}

struct Transition {
    candidate: PluginDefinitions,
    impact: ReloadImpact,
}

#[derive(Debug)]
pub struct PluginCleanupFailure {
    pub artifact: String,
    pub error: Error,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginLifecyclePhase {
    Initialize,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginTransition {
    Initialize,
    Reload,
    Shutdown,
}

#[derive(Clone, Copy)]
enum FailureScope {
    Instance,
    Group,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginFailure {
    #[error(transparent)]
    Plan(#[from] super::Error),

    #[error(transparent)]
    Routing(#[from] DispatchError),

    #[error("the application could not fence affected plugin work: {0}")]
    Fence(#[source] Error),

    #[error("{} plugin cleanup operations failed", .0.len())]
    Cleanup(Vec<PluginCleanupFailure>),

    #[error("plugin `{artifact}` could not initialize: {source}")]
    Start {
        artifact: String,

        #[source]
        source: Error,

        cleanup: Vec<PluginCleanupFailure>,
    },
}

/* === Traits === */

pub trait PluginLifecycle {
    type Guest: Send + 'static;

    type Embedded: Send + 'static;

    fn preflight(&mut self, candidate: &PluginDefinitions) -> Result<()> {
        if candidate.host_requirements().next().is_some() {
            return Err(Error::InvalidInput {
                field: "host provider",
                reason: "host lifecycle must preflight host-routed requirements against its original operation manager",
            });
        }
        Ok(())
    }

    fn prepare(&mut self, definition: &PluginDefinition) -> Result<PluginBackend<Self::Guest, Self::Embedded>>;

    fn fence(&mut self, transition: PluginTransition, affected: &[PluginDefinition]) -> impl Future<Output = Result<()>> + Send;
    fn start(
        &mut self, definition: &PluginDefinition, router: &Router, authority: &PluginLifecycleAuthority<'_>,
        backend: &mut PluginBackend<Self::Guest, Self::Embedded>,
    ) -> impl Future<Output = Result<()>> + Send;
    fn stop(
        definition: &PluginDefinition, authority: &PluginLifecycleAuthority<'_>, backend: &mut PluginBackend<Self::Guest, Self::Embedded>,
    ) -> impl Future<Output = Result<()>> + Send;
}

/* === Implementations === */

impl<G: Send + 'static, E: Send + 'static> Resource for Retiring<G, E> {
    fn finalize(&mut self) -> Finalize<'_> {
        (self.stop)(&self.definition, &self.scope, &mut self.backend)
    }
}

impl PluginLifecycleAuthority<'_> {
    pub fn owner(&self) -> &str {
        self.scope.owner()
    }

    pub fn generation(&self) -> PluginGeneration {
        self.scope.generation()
    }

    pub fn phase(&self) -> PluginLifecyclePhase {
        self.phase
    }

    pub fn backend_kind(&self) -> PluginKind {
        self.backend_kind
    }

    pub fn declaration(&self) -> Option<&harmos_operations::lifecycle::Descriptor> {
        let pair = self.scope.lifecycle()?;
        Some(match self.phase {
            PluginLifecyclePhase::Initialize => &pair[0],
            PluginLifecyclePhase::Shutdown => &pair[1],
        })
    }

    pub fn matches_scope(&self, scope: &PluginScope, kind: PluginKind, phase: PluginLifecyclePhase) -> bool {
        self.scope.same_activation(scope) && self.backend_kind == kind && self.phase == phase
    }
}

impl From<PluginFailure> for Error {
    fn from(source: PluginFailure) -> Self {
        Self::PluginLifecycle { source: Box::new(source) }
    }
}

impl Transition {
    pub fn stopping(&self) -> &[PluginDefinition] {
        self.impact.stopping()
    }

    pub fn starting(&self) -> &[PluginDefinition] {
        self.impact.starting()
    }
}

impl<G, E> PluginInstance<G, E> {
    fn ready(&self) -> bool {
        *self.state.borrow() == PluginState::Ready && self.scope.is_ready()
    }
}

impl<G: Send + 'static, E: Send + 'static> PluginManager<G, E> {
    pub fn new(candidate: PluginDefinitions) -> Result<Self> {
        let definitions = by_id(&candidate.inventory);
        Ok(Self {
            definitions,
            instances: BTreeMap::new(),
            router: Router::new(candidate.inventory.clone()),
            inventory: candidate.inventory,
            failed: BTreeSet::new(),
            attempts: BTreeMap::new(),
            last_failures: BTreeMap::new(),
            failure_classes: BTreeMap::new(),
            restarts: BTreeMap::new(),
            revision: 0,
            events: broadcast::channel(EVENTS).0,
            observer: None,
            retirement: None,
            cleanup: PluginCleanup::new(),
            executor: None,
            retain: retain_backend::<G, E>,
        })
    }

    // Admit Additional Validated Definitions Without Preparing Any Backend.
    pub fn register(&mut self, candidate: PluginDefinitions) -> Result<()> {
        if self.retirement.is_some() {
            return Err(Error::NotReady { domain: "plugin retirement" });
        }
        if !candidate.rebuilt.is_empty() {
            return Err(Error::InvalidInput {
                field: "plugin registration",
                reason: "replacement generations require reload",
            });
        }
        let definitions = by_id(&candidate.inventory);
        for (id, original) in &self.definitions {
            if definitions.get(id) != Some(original) {
                return Err(Error::InvalidInput {
                    field: "plugin registration",
                    reason: "registration cannot replace or remove an existing definition",
                });
            }
        }
        let changed: Vec<_> = candidate
            .inventory
            .ordered()
            .iter()
            .filter(|definition| !self.inventory.same_contract(&definition.id, &candidate.inventory))
            .map(|definition| definition.id.clone())
            .collect();
        if changed.is_empty() {
            return Ok(());
        }
        let revision = self.next_revision()?;
        self.router.reconfigure(candidate.inventory.clone()).map_err(PluginFailure::Routing)?;
        self.inventory = candidate.inventory;
        self.definitions = definitions;
        self.revision = revision;
        for id in changed {
            self.notify(&id, PluginEventKind::DefinitionChanged);
        }
        Ok(())
    }

    pub(crate) fn current_revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn restart_policy(&mut self, id: &str, settings: crate::config::PluginRestartSettings) {
        self.restarts.insert(id.to_owned(), Restart { settings, spent: 0, next: None });
    }

    pub(crate) fn activation_cycle(&mut self, selected: Option<&BTreeSet<String>>) {
        for (id, restart) in &mut self.restarts {
            if selected.is_none_or(|selected| selected.contains(id)) {
                restart.spent = 0;
                restart.next = None;
            }
        }
    }

    pub(crate) fn cancel_retry(&mut self, id: &str) {
        if let Some(restart) = self.restarts.get_mut(id) {
            restart.next = None;
        }
    }

    pub(crate) fn schedule_retry(&mut self, id: &str) {
        let Some(status) = self.status(id) else {
            return;
        };
        if status.cleanup_pending || status.failure_class != Some(PluginFailureClass::Recoverable) {
            return;
        }
        let Some(restart) = self.restarts.get_mut(id) else {
            return;
        };
        if restart.next.is_some() || restart.spent >= restart.settings.retries {
            return;
        }
        let delay =
            crate::supervision::Backoff::duration(restart.spent as usize, restart.settings.backoff_base, restart.settings.backoff_cap)
                .min(restart.settings.backoff_cap);
        restart.spent += 1;
        restart.next = Some(crate::supervision::executor::now() + delay);
        self.notify(id, PluginEventKind::Failed);
    }

    pub(crate) fn scheduled_retry(&self) -> Option<(String, tokio::time::Instant)> {
        self.restarts.iter().filter_map(|(id, restart)| restart.next.map(|next| (id.clone(), next))).min_by_key(|(_, next)| *next)
    }

    pub(crate) async fn reload_selected<L: PluginLifecycle<Guest = G, Embedded = E>>(
        &mut self, candidate: PluginDefinitions, selected: &BTreeSet<String>, lifecycle: &mut L,
    ) -> Result<()> {
        self.resume_retirement().await?;
        let mut plan = self.collect_transition(candidate)?;
        plan.impact.select(selected);
        self.apply_transition(plan, lifecycle).await
    }

    pub(crate) async fn initialize_selected<L: PluginLifecycle<Guest = G, Embedded = E>>(
        &mut self, selected: &BTreeSet<String>, lifecycle: &mut L,
    ) -> Result<()> {
        self.resume_retirement().await?;
        self.resolve()?;
        let candidate = PluginDefinitions {
            inventory: self.inventory.clone(),
            rebuilt: self.failed.intersection(selected).cloned().collect(),
        };
        let mut plan = self.collect_transition(candidate)?;
        plan.impact.select(selected);
        self.transition(plan, FailureScope::Instance, lifecycle).await
    }

    pub(crate) fn observe(&mut self, observer: Arc<Observer>) {
        self.observer = Some(observer);
    }

    pub(crate) async fn cancel_initialization(&mut self, previous: &BTreeMap<String, PluginGeneration>) -> Result<()> {
        let stopping: Vec<_> = self
            .inventory
            .ordered()
            .iter()
            .rev()
            .filter(|definition| {
                self.instances.get(&definition.id).is_some_and(|instance| previous.get(&definition.id) != Some(&instance.generation))
            })
            .cloned()
            .collect();
        for definition in &stopping {
            self.last_failures.insert(definition.id.clone(), "initialization wait was cancelled".to_owned());
            self.failed.insert(definition.id.clone());
            self.failure_classes.insert(definition.id.clone(), PluginFailureClass::Cancelled);
            self.cancel_retry(&definition.id);
        }
        let failures = self.stop(&stopping).await;
        if failures.is_empty() { Ok(()) } else { Err(PluginFailure::Cleanup(failures).into()) }
    }

    pub(crate) fn poll_backends(
        &mut self, context: &mut std::task::Context<'_>,
        mut poll: impl FnMut(&mut PluginBackend<G, E>, &mut std::task::Context<'_>) -> std::task::Poll<Result<()>>,
    ) -> std::task::Poll<(String, Result<()>)> {
        let mut quiescing = Vec::new();
        let mut exited = None;
        for (id, instance) in &mut self.instances {
            let state = *instance.state.borrow();
            if !matches!(state, PluginState::Ready | PluginState::Stopping) {
                continue;
            }
            if let Some(backend) = &mut instance.backend {
                if let std::task::Poll::Ready(outcome) = poll(backend, context) {
                    exited = Some((id.clone(), outcome));
                    break;
                }
                if state == PluginState::Ready && !instance.scope.is_ready() {
                    instance.state.send_replace(PluginState::Stopping);
                    quiescing.push(id.clone());
                }
            }
        }
        for id in quiescing {
            self.notify(&id, PluginEventKind::Stopping);
        }
        exited.map_or(std::task::Poll::Pending, std::task::Poll::Ready)
    }

    pub(crate) async fn retire_exit(&mut self, id: &str, outcome: Result<()>) -> Result<()> {
        let class = outcome.as_ref().err().map_or(PluginFailureClass::Recoverable, classify);
        let reason = outcome.err().map_or_else(|| "plugin backend exited without shutdown".to_owned(), |error| error.to_string());
        let stopping = self.stopping_dependents(id)?;
        let failures = self.stop(&stopping).await;
        for definition in &stopping {
            self.failed.insert(definition.id.clone());
            self.failure_classes.insert(definition.id.clone(), class);
            self.last_failures.insert(definition.id.clone(), reason.clone());
            self.notify(&definition.id, PluginEventKind::Failed);
        }
        if failures.is_empty() { Ok(()) } else { Err(PluginFailure::Cleanup(failures).into()) }
    }

    pub(crate) async fn stop_plugin(&mut self, id: &str) -> Result<()> {
        let stopping = self.stopping_dependents(id)?;
        for definition in &stopping {
            self.cancel_retry(&definition.id);
        }
        let failures = self.stop(&stopping).await;
        if !failures.is_empty() {
            return Err(PluginFailure::Cleanup(failures).into());
        }
        for definition in stopping {
            self.failed.remove(&definition.id);
            self.notify(&definition.id, PluginEventKind::Stopped);
        }
        Ok(())
    }

    fn stopping_dependents(&self, id: &str) -> Result<Vec<PluginDefinition>> {
        if !self.definitions.contains_key(id) {
            return Err(unknown(id));
        }
        Ok(self.inventory.ordered().iter().filter(|definition| definition.id == id).cloned().collect())
    }

    pub fn resolve(&self) -> Result<GuestInventory> {
        GuestInventory::resolve(self.definitions.values().cloned()).map_err(|error| PluginFailure::Plan(error).into())
    }

    pub fn cleanup(&self) -> PluginCleanup {
        self.cleanup.clone()
    }

    pub fn router(&self) -> &Router {
        &self.router
    }

    pub fn definition(&self, id: &str) -> Option<&PluginDefinition> {
        self.definitions.get(id)
    }

    pub fn definitions(&self) -> impl Iterator<Item = &PluginDefinition> {
        self.definitions.values()
    }

    pub fn status(&self, id: &str) -> Option<PluginStatus> {
        let definition = self.definitions.get(id);
        let instance = self.instances.get(id).and_then(|instance| {
            let state = *instance.state.borrow();
            (state != PluginState::Registered).then_some((instance, state))
        });
        if definition.is_none() && instance.is_none() {
            return None;
        }
        Some(PluginStatus {
            id: id.to_owned(),
            definition: definition.cloned(),
            active_definition: instance.map(|(instance, _)| instance.definition.clone()),
            generation: instance.map(|(instance, _)| instance.generation),
            attempts: self.attempts.get(id).copied().unwrap_or(0),
            last_failure: self.last_failures.get(id).cloned(),
            failure_class: self.failure_classes.get(id).copied(),
            next_retry: self.restarts.get(id).and_then(|restart| restart.next),
            cleanup_pending: self.instances.get(id).is_some_and(|instance| {
                instance.cleanup.is_some() || (*instance.state.borrow() == PluginState::Stopping && instance.backend.is_some())
            }),
            state: instance.map_or_else(
                || {
                    if self.failed.contains(id) && !self.instances.contains_key(id) { PluginState::Failed } else { PluginState::Registered }
                },
                |(instance, state)| {
                    if state == PluginState::Ready && !instance.scope.is_ready() { PluginState::Failed } else { state }
                },
            ),
        })
    }

    pub fn statuses(&self) -> impl Iterator<Item = PluginStatus> {
        let ids: BTreeSet<_> = self.definitions.keys().chain(self.instances.keys()).collect();
        ids.into_iter().filter_map(|id| self.status(id))
    }

    pub fn caller(&self, id: &str) -> Result<PluginCaller> {
        if !self.instances.get(id).is_some_and(|instance| instance.ready()) {
            return Err(Error::NotReady { domain: "plugin activation" });
        }
        self.router.caller(id).map_err(|error| PluginFailure::Routing(error).into())
    }

    pub fn subscribe(&self) -> PluginEvents {
        PluginEvents { receiver: self.events.subscribe() }
    }

    pub fn ready(&self) -> impl Iterator<Item = &str> {
        self.instances.iter().filter(|(_, instance)| instance.ready()).map(|(id, _)| id.as_str())
    }

    pub(crate) fn ready_generations(&self) -> BTreeMap<String, PluginGeneration> {
        self.instances.iter().filter(|(_, instance)| instance.ready()).map(|(id, instance)| (id.clone(), instance.generation)).collect()
    }

    fn collect_transition(&self, candidate: PluginDefinitions) -> Result<Transition> {
        if self.retirement.is_some() {
            return Err(Error::NotReady { domain: "plugin retirement" });
        }
        let current = self.router.inventory();
        let mut changed = candidate.rebuilt.clone();
        for definition in self.inventory.ordered().iter().chain(candidate.inventory.ordered()) {
            if !current.same_contract(&definition.id, &candidate.inventory)
                || (!self.instances.get(&definition.id).is_some_and(|instance| instance.ready())
                    && !self.instances.get(&definition.id).is_some_and(|instance| instance.cleanup.is_some()))
            {
                changed.insert(definition.id.clone());
            }
        }
        let impact = self.inventory.reload(candidate.inventory.clone(), changed).map_err(PluginFailure::Plan)?;
        Ok(Transition { candidate, impact })
    }

    pub async fn initialize<L: PluginLifecycle<Guest = G, Embedded = E>>(&mut self, lifecycle: &mut L) -> Result<()> {
        self.resume_retirement().await?;
        self.resolve()?;
        let candidate = PluginDefinitions {
            inventory: self.inventory.clone(),
            rebuilt: self.failed.clone(),
        };
        let plan = self.collect_transition(candidate)?;
        self.transition(plan, FailureScope::Instance, lifecycle).await
    }

    pub async fn reload<L: PluginLifecycle<Guest = G, Embedded = E>>(
        &mut self, candidate: PluginDefinitions, lifecycle: &mut L,
    ) -> Result<()> {
        self.resume_retirement().await?;
        let plan = self.collect_transition(candidate)?;
        self.apply_transition(plan, lifecycle).await
    }

    async fn apply_transition<L: PluginLifecycle<Guest = G, Embedded = E>>(&mut self, plan: Transition, lifecycle: &mut L) -> Result<()> {
        self.transition(plan, FailureScope::Group, lifecycle).await
    }

    async fn transition<L: PluginLifecycle<Guest = G, Embedded = E>>(
        &mut self, plan: Transition, failure_scope: FailureScope, lifecycle: &mut L,
    ) -> Result<()> {
        lifecycle.preflight(&plan.candidate)?;
        if plan.stopping().is_empty() && plan.starting().is_empty() {
            return Ok(());
        }
        let revision = self.next_revision()?;
        lifecycle
            .fence(
                match failure_scope {
                    FailureScope::Instance => PluginTransition::Initialize,
                    FailureScope::Group => PluginTransition::Reload,
                },
                &affected(&plan.impact),
            )
            .await
            .map_err(PluginFailure::Fence)?;

        // Advance before the first mutation, including cancellable teardown.
        self.revision = revision;
        let failures = self.stop(plan.stopping()).await;
        if !failures.is_empty() {
            return Err(PluginFailure::Cleanup(failures).into());
        }
        let current_graph = self.router.inventory();
        let changed: Vec<_> = plan
            .candidate
            .inventory
            .ordered()
            .iter()
            .filter(|definition| {
                self.definitions.get(&definition.id) != Some(*definition)
                    || !current_graph.same_contract(&definition.id, &plan.candidate.inventory)
                    || plan.candidate.rebuilt.contains(&definition.id)
            })
            .map(|definition| definition.id.clone())
            .collect();
        self.router.reconfigure(plan.candidate.inventory.clone()).map_err(PluginFailure::Routing)?;
        let removed: Vec<_> = self
            .definitions
            .keys()
            .filter(|id| !plan.candidate.inventory.ordered().iter().any(|definition| definition.id == **id))
            .cloned()
            .collect();
        self.inventory = plan.candidate.inventory;
        self.definitions = by_id(&self.inventory);
        self.failed.retain(|id| self.definitions.contains_key(id) || self.instances.contains_key(id));
        for id in removed {
            self.attempts.remove(&id);
            self.last_failures.remove(&id);
            self.failure_classes.remove(&id);
            self.restarts.remove(&id);
            self.emit(&id, None, PluginState::Registered, PluginEventKind::Removed);
        }
        for id in changed {
            self.notify(&id, PluginEventKind::DefinitionChanged);
        }

        let mut attempted = Vec::new();
        for definition in plan.impact.starting() {
            let generation = self.stage_generation::<L>(definition)?;
            attempted.push(definition.clone());
            let setup = self.initialize_generation(definition, generation, lifecycle).await;
            if let Err(source) = setup {
                self.failure_classes.insert(definition.id.clone(), classify(&source));
                self.last_failures.insert(definition.id.clone(), source.to_string());
                self.failed.insert(definition.id.clone());
                let stopping = match failure_scope {
                    FailureScope::Instance => vec![definition.clone()],
                    FailureScope::Group => {
                        attempted.reverse();
                        attempted
                    }
                };
                let cleanup = self.stop(&stopping).await;
                self.failed.insert(definition.id.clone());
                self.notify(&definition.id, PluginEventKind::Failed);
                return Err(PluginFailure::Start {
                    artifact: definition.id.clone(),
                    source,
                    cleanup,
                }
                .into());
            }
        }
        Ok(())
    }

    fn stage_generation<L: PluginLifecycle<Guest = G, Embedded = E>>(&mut self, definition: &PluginDefinition) -> Result<PluginGeneration> {
        self.executor.get_or_insert_with(tokio::runtime::Handle::current);
        let generation = PluginGeneration::fresh()?;
        let scope = self.router.prepare_generation(definition, generation).map_err(PluginFailure::Routing)?;
        let attempts = self.attempts.entry(definition.id.clone()).or_default();
        *attempts = attempts.checked_add(1).ok_or(Error::ResourceExhausted { resource: "plugin startup attempts" })?;
        self.failed.remove(&definition.id);
        if let Some(restart) = self.restarts.get_mut(&definition.id) {
            restart.next = None;
        }
        self.instances.insert(
            definition.id.clone(),
            PluginInstance {
                definition: definition.clone(),
                generation,
                scope,
                state: watch::channel(PluginState::Initializing).0,
                backend: None,
                stop: stop_backend::<L>,
                cleanup: None,
            },
        );
        self.notify(&definition.id, PluginEventKind::Initializing);
        Ok(generation)
    }

    async fn initialize_generation<L: PluginLifecycle<Guest = G, Embedded = E>>(
        &mut self, definition: &PluginDefinition, generation: PluginGeneration, lifecycle: &mut L,
    ) -> Result<()> {
        let setup = match lifecycle.prepare(definition) {
            Ok(backend) => {
                let kind = backend.kind();
                let instance = self.instances.get_mut(&definition.id).expect("tracked before backend preparation");
                instance.backend = Some(backend);
                if kind != definition.kind() {
                    Err(Error::InvalidInput {
                        field: "plugin backend",
                        reason: "backend kind does not match its definition",
                    })
                } else {
                    lifecycle
                        .start(
                            definition,
                            &self.router,
                            &PluginLifecycleAuthority {
                                scope: &instance.scope,
                                phase: PluginLifecyclePhase::Initialize,
                                backend_kind: kind,
                            },
                            instance.backend.as_mut().expect("retained before setup"),
                        )
                        .await
                }
            }
            Err(error) => Err(error),
        };
        let setup: Result<()> = setup
            .and_then(|()| self.router.commit_generation(&definition.id, generation).map_err(|error| PluginFailure::Routing(error).into()));
        setup?;
        self.instances.get_mut(&definition.id).expect("tracked before initialization").state.send_replace(PluginState::Ready);
        self.notify(&definition.id, PluginEventKind::Available);
        Ok(())
    }

    pub async fn shutdown<L: PluginLifecycle<Guest = G, Embedded = E>>(&mut self, lifecycle: &mut L) -> Result<()> {
        self.resume_retirement().await?;
        let stopping: Vec<_> =
            self.inventory.ordered().iter().rev().filter(|definition| self.instances.contains_key(&definition.id)).cloned().collect();
        let revision = self.next_revision()?;
        lifecycle.fence(PluginTransition::Shutdown, &stopping).await.map_err(PluginFailure::Fence)?;
        self.revision = revision;
        let failures = self.stop(&stopping).await;
        if failures.is_empty() { Ok(()) } else { Err(PluginFailure::Cleanup(failures).into()) }
    }

    async fn stop(&mut self, stopping: &[PluginDefinition]) -> Vec<PluginCleanupFailure> {
        if self.retirement.is_some() {
            let failures = self.join_retirement().await;
            if !failures.is_empty() {
                return failures;
            }
        }
        let selected: Vec<_> = stopping
            .iter()
            .filter_map(|definition| self.instances.get(&definition.id).map(|instance| (definition.id.clone(), instance.generation)))
            .collect();
        if selected.is_empty() {
            return Vec::new();
        }
        let schedule = selected.iter().map(|(id, _)| id.clone()).collect();
        let mut owners = BTreeMap::new();
        for (id, generation) in &selected {
            let instance = self.instances.get_mut(id).expect("selected original owner");
            (self.retain)(instance);
            let mut owner = retirement::Owner {
                generation: *generation,
                state: instance.state.clone(),
                cleanup: instance.cleanup.clone(),
                notice: None,
            };
            owner.notice = self.observer.as_ref().map(|observer| {
                let original = self.status(id).expect("selected original owner");
                let observer = observer.clone();
                let id = id.clone();
                Arc::new(move |state| {
                    if !matches!(state, PluginState::Stopping | PluginState::Failed) {
                        return;
                    }
                    let mut status = original.clone();
                    status.state = state;
                    observer(&id, Some(status));
                }) as retirement::Notice
            });
            owners.insert(id.clone(), owner);
        }
        let outcomes = Arc::new(Mutex::new(BTreeMap::new()));
        let driver = retirement::Driver {
            previous: None,
            schedule,
            owners,
            router: self.router.clone(),
            events: self.events.clone(),
            revision: self.revision,
            outcomes: outcomes.clone(),
        };
        self.retirement = Some(retirement::Wait {
            cleanup: Arc::new(Cleanup::new(driver)),
            selected,
            outcomes,
        });
        self.join_retirement().await
    }

    async fn resume_retirement(&mut self) -> Result<()> {
        if self.retirement.is_none() {
            return Ok(());
        }
        let failures = self.join_retirement().await;
        if failures.is_empty() { Ok(()) } else { Err(PluginFailure::Cleanup(failures).into()) }
    }

    async fn join_retirement(&mut self) -> Vec<PluginCleanupFailure> {
        let retained = self.retirement.as_ref().expect("original retirement pass");
        let result = retained.cleanup.settle().await;
        let mut failures = Vec::new();
        if let Err(source) = result {
            for (id, _) in &retained.selected {
                failures.push(PluginCleanupFailure {
                    artifact: id.clone(),
                    error: Error::TaskFailed {
                        domain: "plugin retirement",
                        source: source.clone(),
                    },
                });
            }
            return failures;
        }
        let retained = self.retirement.take().expect("joined original pass");
        let mut outcomes = std::mem::take(&mut *retained.outcomes.lock().expect("retirement outcomes are healthy"));
        for (id, generation) in retained.selected {
            let Some(result) = outcomes.remove(&id) else {
                continue;
            };
            assert_eq!(self.instances[&id].generation, generation, "retirement belongs to the original generation");
            match result {
                Ok(()) => {
                    self.instances.remove(&id);
                    self.failed.remove(&id);
                }
                Err(source) => {
                    self.failure_classes.insert(id.clone(), classify(source.as_ref()));
                    self.cancel_retry(&id);
                    self.last_failures
                        .insert(id.clone(), format!("plugin cleanup: {}", harmos_operations::failure::Report(source.as_ref())));
                    self.failed.insert(id.clone());
                    failures.push(PluginCleanupFailure {
                        artifact: id,
                        error: Error::TaskFailed { domain: "plugin cleanup", source },
                    });
                }
            }
        }
        failures
    }

    fn next_revision(&self) -> Result<u64> {
        self.revision.checked_add(1).ok_or(Error::ResourceExhausted { resource: "plugin lifecycle revisions" })
    }

    fn notify(&self, id: &str, kind: PluginEventKind) {
        let instance = self.instances.get(id);
        let state = instance.map_or_else(
            || {
                if self.failed.contains(id) { PluginState::Failed } else { PluginState::Registered }
            },
            |instance| *instance.state.borrow(),
        );
        self.emit(id, instance.map(|instance| instance.generation), state, kind);
    }

    fn emit(&self, id: &str, generation: Option<PluginGeneration>, state: PluginState, kind: PluginEventKind) {
        if let Some(observer) = &self.observer {
            observer(id, self.status(id));
        }
        let _ = self.events.send(PluginEvent::Changed {
            id: id.to_owned(),
            generation,
            state,
            revision: self.revision,
            kind,
        });
    }
}

impl<G, E> Drop for PluginManager<G, E> {
    fn drop(&mut self) {
        if self.instances.is_empty() {
            self.cleanup.settled();
            return;
        }
        let mut owners = BTreeMap::new();
        for (id, instance) in &mut self.instances {
            (self.retain)(instance);
            owners.insert(
                id.clone(),
                retirement::Owner {
                    generation: instance.generation,
                    state: instance.state.clone(),
                    cleanup: instance.cleanup.clone(),
                    notice: None,
                },
            );
        }
        let _execution = self.executor.as_ref().expect("active instances retain their executor").enter();
        self.cleanup.start(retirement::Closing {
            owners,
            previous: self.retirement.take().map(Arc::new),
            router: self.router.clone(),
            events: self.events.clone(),
            revision: self.revision,
        });
    }
}

/* === Public Functions === */

/* === Private Functions === */

#[cfg(feature = "plugin-guest")]
fn remote_failure(failure: crate::operations::FailureKind) -> PluginFailureClass {
    match failure {
        crate::operations::FailureKind::Transient | crate::operations::FailureKind::Ambiguous => PluginFailureClass::Recoverable,
        crate::operations::FailureKind::Cancelled => PluginFailureClass::Cancelled,
        _ => PluginFailureClass::Terminal,
    }
}

fn classify(error: &Error) -> PluginFailureClass {
    match error {
        Error::InvalidInput { .. }
        | Error::Unauthenticated
        | Error::PermissionDenied
        | Error::OperationUnauthorized { .. }
        | Error::OperationDeclaration { .. }
        | Error::OperationPayload { .. }
        | Error::HostRequirementDiffers { .. }
        | Error::PluginRequirementDiffers { .. }
        | Error::OperationRefused(_) => PluginFailureClass::Terminal,
        Error::Closing { .. } => PluginFailureClass::Cancelled,
        Error::PluginLifecycle { source } => match source.as_ref() {
            PluginFailure::Start { source, .. } | PluginFailure::Fence(source) => classify(source),
            PluginFailure::Plan(_) | PluginFailure::Routing(_) => PluginFailureClass::Terminal,
            PluginFailure::Cleanup(_) => PluginFailureClass::Recoverable,
        },
        Error::OperationFailed { source, .. } | Error::TaskFailed { source, .. } => {
            if let Some(error) = source.downcast_ref::<Error>() {
                return classify(error);
            }

            #[cfg(feature = "plugin-guest")]
            if let Some(error) = source.downcast_ref::<crate::operations::ComponentError>() {
                return remote_failure(error.classification());
            }
            PluginFailureClass::Recoverable
        }
        _ => PluginFailureClass::Recoverable,
    }
}

fn retain_backend<G: Send + 'static, E: Send + 'static>(instance: &mut PluginInstance<G, E>) {
    if instance.cleanup.is_none()
        && let Some(backend) = instance.backend.take()
    {
        let original = Retiring {
            definition: instance.definition.clone(),
            scope: instance.scope.clone(),
            backend,
            stop: instance.stop,
        };
        let resource: Box<dyn Resource> = Box::new(original);
        instance.cleanup = Some(Arc::new(Cleanup::new(resource)));
    }
}

fn stop_backend<'a, L: PluginLifecycle>(
    definition: &'a PluginDefinition, scope: &'a PluginScope, backend: &'a mut PluginBackend<L::Guest, L::Embedded>,
) -> Finalize<'a> {
    Box::pin(async move {
        let authority = PluginLifecycleAuthority {
            scope,
            phase: PluginLifecyclePhase::Shutdown,
            backend_kind: backend.kind(),
        };
        L::stop(definition, &authority, backend).await.map_err(Arc::new)
    })
}

fn by_id(inventory: &GuestInventory) -> BTreeMap<String, PluginDefinition> {
    inventory.ordered().iter().map(|definition| (definition.id.clone(), definition.clone())).collect()
}

fn unknown(id: &str) -> Error {
    Error::NotRegistered { domain: "plugins", name: id.to_owned() }
}

fn affected(impact: &ReloadImpact) -> Vec<PluginDefinition> {
    let mut definitions = BTreeMap::new();
    for definition in impact.stopping().iter().chain(impact.starting()) {
        definitions.insert(definition.id.clone(), definition.clone());
    }
    definitions.into_values().collect()
}

/* === Tests === */
