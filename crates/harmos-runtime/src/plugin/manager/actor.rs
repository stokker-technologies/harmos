/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Plugin Lifecycle and Durable Read Boundaries

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    future::Future,
    mem,
    pin::Pin,
    sync::Arc,
    time::Duration,
};
// Third Party Imports
use prost::Message;
use sha2::{Digest, Sha256};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};
use tonic::transport::Endpoint;
// Local Imports
use harmos_protocol::host::PluginDescription;

use super::{
    Error, Install, InstallSource, PluginManagerSettings,
    content::Installation,
    persistence::{Registry, SavedEntry, SavedMutation, problem},
};
use crate::bundle::{self, Manifest};
use crate::clock::Activity;
use crate::plugin::grpc::{self, Activation, Attached, Managed, Placement, PreparedPlugin, Status};
use crate::runtime::StopParticipant;
use crate::state::plugin::Persistence;
use harmos_protocol::host;
use harmos_protocol::host::PluginChange;
use harmos_protocol::host::PluginEntry;
use harmos_protocol::host::PluginProcess;
use harmos_protocol::host::PluginSnapshot;
use harmos_protocol::host::PluginState;
use harmos_protocol::host::PluginsCreateRequest;
use harmos_protocol::host::PluginsCreateResponse;
use harmos_protocol::host::PluginsDeleteRequest;
use harmos_protocol::host::PluginsDeleteResponse;
use harmos_protocol::host::PluginsGetRequest;
use harmos_protocol::host::PluginsGetResponse;
use harmos_protocol::host::PluginsListRequest;
use harmos_protocol::host::PluginsListResponse;
use harmos_protocol::host::PluginsReplaceRequest;
use harmos_protocol::host::PluginsReplaceResponse;
use harmos_protocol::host::PluginsRestartRequest;
use harmos_protocol::host::PluginsRestartResponse;
use harmos_protocol::host::PluginsSetRequest;
use harmos_protocol::host::PluginsSetResponse;
use harmos_protocol::host::PluginsWatchRequest;
use harmos_protocol::host::PluginsWatchResponse;
use harmos_protocol::model;
use harmos_storage::StorageManager;

/* === Constants === */

pub(super) const CAPACITY_ACTION: &str = "Watch Plugins: event exceeds response capacity; open a bounded selection";
pub(super) const GAP_ACTION: &str = "Watch Plugins: event history expired; open a new snapshot";
/// A Stopped Activation Whose Process May Still Run; Its Worker Stays Until the Process Is Gone.
const UNREAPED: &str = "plugin_unreaped";
/// A Managed Process That Ended Is Started Again After This Delay, Doubled for Each Consecutive Failure.
const FIRST_REVIVAL: Duration = Duration::from_secs(1);
/// The Longest Wait Between Restarts of a Managed Process That Keeps Ending.
const LONGEST_REVIVAL: Duration = Duration::from_secs(60);

/* === Macros === */

/* === Type Aliases === */

pub(super) type GuestControl = Arc<dyn Fn(String, GuestAction) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send>> + Send + Sync>;

type Reply<T> = oneshot::Sender<Result<T, Error>>;
type Attachment = Pin<Box<dyn Future<Output = Result<Attached, grpc::Error>> + Send>>;
pub(super) type Attach = Arc<dyn Fn(String, Placement, Option<model::SettingValues>, oneshot::Receiver<()>) -> Attachment + Send + Sync>;
pub(super) type Stage = Arc<
    dyn Fn(String, Placement, Option<model::SettingValues>) -> Pin<Box<dyn Future<Output = Result<PreparedPlugin, grpc::Error>> + Send>>
        + Send
        + Sync,
>;
pub(super) type Activate = Arc<dyn Fn(PreparedPlugin) -> Attachment + Send + Sync>;

/* === Structs === */

pub(super) struct Lifecycle {
    pub(super) attach: Attach,
    pub(super) stage: Stage,
    pub(super) activate: Activate,
}

pub(super) struct Actor {
    pub(super) storage: StorageManager,
    pub(super) states: Arc<dyn Persistence>,
    pub(super) guest_control: Option<GuestControl>,
    pub(super) registry: Registry,
    pub(super) settings: PluginManagerSettings,
    attach: Attach,
    pub(super) stage: Stage,
    pub(super) activate: Activate,
    commands: mpsc::Sender<Command>,
    participant: StopParticipant,
    queries: mpsc::Receiver<Command>,
    history: model::History,
    sequence: u64,
    snapshots: VecDeque<Snapshot>,
    pub(super) issued: BTreeSet<u64>,
    changes: broadcast::Sender<PluginsWatchResponse>,
    workers: BTreeMap<String, Worker>,
    revivals: BTreeMap<String, Revival>,
}

#[derive(Clone)]
pub(super) struct Snapshot {
    pub(super) cut: model::ReadCut,
    entries: BTreeMap<String, PluginEntry>,
    event: Option<PluginChange>,
    pub(super) settings: BTreeMap<String, super::settings::Snapshot>,
}

struct Worker {
    activation: Option<Activation>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Result<(), Error>>>,
    failure: Option<model::Failure>,
}

/// A Bundle Verified and Unpacked Before Its Install Reached the Actor, With the Archive's SHA-256.
pub(super) struct Unpacked {
    pub(super) installation: Installation,
    pub(super) sha256: [u8; 32],
}

/// Consecutive Ended Activations of a Managed Entry and the Restart Waiting for It.
struct Revival {
    failures: u32,
    pending: Option<(u64, JoinHandle<()>)>,
}

/* === Enums === */

pub(super) enum GuestAction {
    Restart,
    Stop,
    Remove,
}

pub(super) enum Command {
    StateKey(String, Reply<String>),
    Activation(String, Reply<Activation>),
    Admitted(Box<Activation>, Reply<()>),
    #[cfg(feature = "plugin-guest")]
    Guest(Box<PluginDescription>, Reply<PluginEntry>),
    #[cfg(feature = "plugin-guest")]
    GuestHealth {
        name: String,
        state: PluginState,
        activation: u64,
        failure: Option<String>,
    },
    Replace(PluginsReplaceRequest, Reply<PluginsReplaceResponse>),
    SettingsList(host::plugins::SettingsListRequest, Reply<host::plugins::SettingsListResponse>),
    SettingsSet(host::plugins::SettingsSetRequest, Reply<host::plugins::SettingsSetResponse>),
    Get(PluginsGetRequest, Reply<PluginsGetResponse>),
    List(PluginsListRequest, Reply<PluginsListResponse>),
    Watch(PluginsWatchRequest, Reply<mpsc::Receiver<PluginsWatchResponse>>),
    Create(Box<PluginsCreateRequest>, Reply<PluginsCreateResponse>),
    Set(PluginsSetRequest, Reply<PluginsSetResponse>),
    Delete(PluginsDeleteRequest, Reply<PluginsDeleteResponse>),
    Restart(PluginsRestartRequest, Reply<PluginsRestartResponse>),
    Install(Box<Install>, Option<Box<Unpacked>>, Reply<PluginEntry>),
    Health {
        name: String,
        activation: u64,
        status: Box<Result<Status, Arc<grpc::Error>>>,
    },
    /// Start a Managed Entry Again Whose Activation Ended, Unless Something Replaced That Activation Since.
    Revive {
        name: String,
        activation: u64,
    },
}

/* === Traits === */

/* === Implementations === */

impl Command {
    pub(super) fn is_query(&self) -> bool {
        matches!(
            self,
            Self::StateKey(..) | Self::Activation(..) | Self::SettingsList(..) | Self::Get(..) | Self::List(..) | Self::Watch(..)
        )
    }
}

impl Actor {
    pub async fn open(
        storage: StorageManager, settings: PluginManagerSettings, states: Arc<dyn Persistence>, lifecycle: Lifecycle,
        mailboxes: (mpsc::Sender<Command>, mpsc::Receiver<Command>), participant: StopParticipant,
    ) -> Result<Self, Error> {
        let Lifecycle { attach, stage, activate } = lifecycle;
        let (commands, queries) = mailboxes;
        super::content::sweep(&settings);
        let mut epoch = [0_u8; 16];
        getrandom::fill(&mut epoch).map_err(|error| problem("Create Plugin Read History", error))?;
        let history = model::History {
            store: settings.namespace.clone(),
            epoch: bundle::digest(&epoch),
        };
        let changes = broadcast::channel(settings.watch_capacity.get()).0;
        let mut actor = Self {
            storage,
            states,
            guest_control: None,
            registry: Registry::empty()?,
            settings,
            attach,
            stage,
            activate,
            commands,
            participant,
            queries,
            history,
            sequence: 0,
            snapshots: VecDeque::new(),
            issued: BTreeSet::new(),
            changes,
            workers: BTreeMap::new(),
            revivals: BTreeMap::new(),
        };
        actor.publish(None)?;
        Ok(actor)
    }

    pub async fn run(mut self, mut receiver: mpsc::Receiver<Command>, startup: Activity) {
        let names = self.registry.entries.keys().cloned().collect::<Vec<_>>();
        for name in names {
            self.start(&name);
        }
        drop(startup);
        loop {
            let command = tokio::select! {
                biased;
                () = self.participant.stopping() => break,
                command = self.queries.recv() => match command { Some(command) => command, None => break },
                command = receiver.recv() => match command { Some(command) => command, None => break },
            };
            let Some(command) = self.query(command) else {
                continue;
            };
            match command {
                #[cfg(feature = "plugin-guest")]
                Command::Guest(description, reply) => {
                    let _ = reply.send(self.guest(*description).await);
                }
                #[cfg(feature = "plugin-guest")]
                Command::GuestHealth { name, state, activation, failure } => {
                    if let Err(error) = self.guest_health(name, state, activation, failure).await {
                        tracing::error!(%error, "guest entry state persistence failed");
                    }
                }
                Command::Admitted(activation, reply) => {
                    if !reply.is_closed() {
                        let _ = reply.send(self.admitted(*activation).await);
                    }
                }
                Command::Replace(request, reply) => {
                    let name = request.name.clone();
                    let _ = reply.send(attributed(&name, self.replace(request).await));
                }
                Command::SettingsSet(request, reply) => {
                    let name = request.name.clone();
                    let _ = reply.send(attributed(&name, self.settings_set(request).await));
                }
                Command::Create(request, reply) => {
                    let name = request.name.clone();
                    let _ = reply.send(attributed(&name, self.create(*request).await));
                }
                Command::Set(request, reply) => {
                    let name = request.name.clone();
                    let _ = reply.send(attributed(&name, self.set(request).await));
                }
                Command::Delete(request, reply) => {
                    let name = request.name.clone();
                    let _ = reply.send(attributed(&name, self.delete(request).await));
                }
                Command::Restart(request, reply) => {
                    let name = request.name.clone();
                    let _ = reply.send(attributed(&name, self.restart(request).await));
                }
                Command::Install(install, unpacked, reply) => {
                    let name = install.name.clone();
                    let _ = reply.send(attributed(&name, self.install(*install, unpacked.map(|unpacked| *unpacked)).await));
                }
                Command::StateKey(..)
                | Command::Activation(..)
                | Command::SettingsList(..)
                | Command::Get(..)
                | Command::List(..)
                | Command::Watch(..) => {
                    unreachable!("queries are handled before mutations");
                }
                Command::Health { name, activation, status } => {
                    if let Err(error) = self.health(name, activation, *status).await {
                        tracing::error!(%error, "plugin state persistence failed; stopping manager");
                        let _ = self.changes.send(PluginsWatchResponse {
                            resolved_at: Some(self.cut()),
                            event: Some(host::plugins_watch_response::Event::ResyncRequired(error.to_string())),
                        });
                        break;
                    }
                }
                Command::Revive { name, activation } => {
                    if let Err(error) = self.revive_ended(&name, activation).await {
                        tracing::warn!(target: "harmos::plugin", plugin = %name, %error, "restart of an ended plugin failed");
                        // A Process That Could Not Be Ended Needs the Operator; Any Other Failed Restart Is Tried Again.
                        let entry = self.snapshots.back().and_then(|snapshot| snapshot.entries.get(&name)).cloned();
                        let generation = self.registry.entries.get(&name).map(|saved| saved.generation);
                        if error.0.code != UNREAPED
                            && let (Some(entry), Some(generation)) = (entry, generation)
                            && revivable(&entry)
                        {
                            self.schedule_revival(&entry, generation);
                        }
                    }
                }
            }
        }
        receiver.close();
        for (_, revival) in mem::take(&mut self.revivals) {
            if let Some((_, task)) = revival.pending {
                task.abort();
            }
        }
        let workers = mem::take(&mut self.workers);
        for (_, mut worker) in workers {
            if let Some(stop) = worker.stop.take() {
                let _ = stop.send(());
            }
            let Some(task) = worker.task else {
                continue;
            };
            match self.wait(task).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "plugin manager shutdown reported a failure"),
                Err(error) => tracing::error!(%error, "plugin manager settlement task failed"),
            }
        }
    }

    fn query(&mut self, command: Command) -> Option<Command> {
        match command {
            Command::StateKey(name, reply) => {
                let result = self
                    .registry
                    .entries
                    .get(&name)
                    .map(|entry| format!("{}{}", super::state_prefix(&self.settings.namespace), entry.state_key))
                    .ok_or_else(|| Error::new("entry_missing", "Access Plugin State", "load an existing plugin entry"));
                let _ = reply.send(result);
            }
            Command::Activation(name, reply) => {
                let activation = self.workers.get(&name).and_then(|worker| worker.activation.clone());
                let result = activation
                    .filter(Activation::is_connected)
                    .ok_or_else(|| Error::new("activation_unavailable", "Get Plugin Activation", "select a ready gRPC plugin entry"));
                let _ = reply.send(result);
            }
            Command::SettingsList(request, reply) => {
                let _ = reply.send(self.settings_list(request));
            }
            Command::Get(request, reply) => {
                let _ = reply.send(self.get(request));
            }
            Command::List(request, reply) => {
                let _ = reply.send(self.list(request));
            }
            Command::Watch(request, reply) => {
                let _ = reply.send(self.watch(request));
            }
            command => return Some(command),
        }
        None
    }

    pub(super) async fn wait<T>(&mut self, mut task: JoinHandle<T>) -> Result<T, Error> {
        loop {
            tokio::select! {
                result = &mut task => return result.map_err(|error| problem("Join Plugin Transition", error)),
                Some(command) = self.queries.recv() => {
                    assert!(self.query(command).is_none(), "the read mailbox only carries queries");
                }
            }
        }
    }

    pub(super) fn cut(&self) -> model::ReadCut {
        model::ReadCut {
            positions: vec![model::Position {
                history: Some(self.history.clone()),
                sequence: self.sequence,
            }],
            revisions: vec![],
        }
    }

    pub(super) fn publish(&mut self, event: Option<PluginChange>) -> Result<(), Error> {
        self.sequence =
            self.sequence.checked_add(1).ok_or_else(|| Error::new("history_exhausted", "Publish Plugin State", "restart the host"))?;
        let cut = self.cut();
        let snapshot = Snapshot {
            cut: cut.clone(),
            entries: self.registry.values()?,
            event: event.clone(),
            settings: super::settings::snapshots(&self.registry)?,
        };
        for retained in &mut self.snapshots {
            retained.settings.retain(|name, _| self.registry.entries.contains_key(name));
        }
        self.snapshots.push_back(snapshot);
        while self.snapshots.len() > self.settings.retained_cuts.get() {
            self.snapshots.pop_front();
        }
        let first = self.snapshots.front().expect("current snapshot exists").cut.positions[0].sequence;
        self.issued.retain(|sequence| *sequence >= first);
        if let Some(event) = event {
            if self.changes.receiver_count() > 0 {
                self.issued.insert(self.sequence);
            }
            let _ = self.changes.send(PluginsWatchResponse {
                resolved_at: Some(cut),
                event: Some(host::plugins_watch_response::Event::Change(event)),
            });
        }
        Ok(())
    }

    pub(super) fn snapshot(&self, at: Option<&model::ReadCut>) -> Result<&Snapshot, Error> {
        match at {
            Some(at) => self
                .snapshots
                .iter()
                .find(|snapshot| &snapshot.cut == at && self.issued.contains(&snapshot.cut.positions[0].sequence))
                .ok_or_else(|| {
                    Error::new(
                        "position_unavailable",
                        "Read Plugin Entries",
                        "open a new read; the supplied cut is unissued, expired or foreign",
                    )
                }),
            None => self.snapshots.back().ok_or_else(|| Error::new("not_started", "Read Plugin Entries", "start the manager")),
        }
    }

    fn get(&mut self, request: PluginsGetRequest) -> Result<PluginsGetResponse, Error> {
        let snapshot = self.snapshot(request.at.as_ref())?;
        let entry = snapshot.entries.get(&request.name).cloned().ok_or_else(missing)?;
        let cut = snapshot.cut.clone();
        let response = PluginsGetResponse {
            entry: Some(entry),
            resolved_at: Some(cut.clone()),
        };
        if response.encoded_len() > self.settings.response_bytes.get() {
            return Err(Error::new("entry_capacity", "Get Plugin Entry", "configure read response capacity for the complete entry"));
        }
        self.issued.insert(cut.positions[0].sequence);
        Ok(response)
    }

    fn list(&mut self, request: PluginsListRequest) -> Result<PluginsListResponse, Error> {
        let snapshot = self.snapshot(request.at.as_ref())?.clone();
        let response = PluginsListResponse {
            entries: snapshot.entries.into_values().collect(),
            resolved_at: Some(snapshot.cut.clone()),
        };
        self.issued.insert(snapshot.cut.positions[0].sequence);
        Ok(response)
    }

    fn watch(&mut self, request: PluginsWatchRequest) -> Result<mpsc::Receiver<PluginsWatchResponse>, Error> {
        let snapshot = self.snapshot(request.at.as_ref())?.clone();
        let name = request.name.unwrap_or_default();
        let entries = snapshot.entries.values().filter(|entry| name.is_empty() || entry.name == name).cloned().collect();
        let opening = PluginsWatchResponse {
            resolved_at: Some(snapshot.cut.clone()),
            event: Some(host::plugins_watch_response::Event::Snapshot(PluginSnapshot { entries })),
        };
        if opening.encoded_len() > self.settings.response_bytes.get() {
            return Err(Error::new(
                "watch_capacity",
                "Watch Plugins",
                "select one entry or configure enough response bytes for the opening snapshot",
            ));
        }
        let sequence = snapshot.cut.positions[0].sequence;
        self.issued.extend(
            self.snapshots
                .iter()
                .filter(|snapshot| snapshot.cut.positions[0].sequence >= sequence)
                .map(|snapshot| snapshot.cut.positions[0].sequence),
        );
        let replay = self
            .snapshots
            .iter()
            .filter(|snapshot| snapshot.cut.positions[0].sequence > sequence)
            .filter_map(|snapshot| {
                snapshot.event.clone().map(|event| PluginsWatchResponse {
                    resolved_at: Some(snapshot.cut.clone()),
                    event: Some(host::plugins_watch_response::Event::Change(event)),
                })
            })
            .collect::<Vec<_>>();
        let mut changes = self.changes.subscribe();
        let (sender, receiver) = mpsc::channel(self.settings.watch_capacity.get());
        let response_bytes = self.settings.response_bytes.get();
        tokio::spawn(async move {
            let mut resolved_at = opening.resolved_at.clone();
            if sender.send(opening).await.is_err() {
                return;
            }
            for event in replay {
                if selected(&event, &name) && !watch_event(&sender, event, response_bytes, &mut resolved_at).await {
                    return;
                }
            }
            loop {
                tokio::select! {
                    biased;
                    () = sender.closed() => return,
                    event = changes.recv() => match event {
                        Ok(event) if selected(&event, &name) => if !watch_event(&sender, event, response_bytes, &mut resolved_at).await { return; },
                        Ok(_) => {},
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let event = PluginsWatchResponse { resolved_at, event: Some(host::plugins_watch_response::Event::ResyncRequired(GAP_ACTION.into())) };
                            let _ = sender.send(event).await;
                            return;
                        },
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                }
            }
        });
        Ok(receiver)
    }

    pub(super) async fn commit(&mut self, mut registry: Registry, change: PluginChange) -> Result<(), Error> {
        super::settings::materialize(&mut registry)?;
        self.registry = registry;
        self.publish(Some(change))
    }

    pub(super) fn receipt(&mut self, request_id: String) -> model::Receipt {
        let position = model::Position {
            history: Some(self.history.clone()),
            sequence: self.sequence + 1,
        };
        self.issued.insert(position.sequence);
        model::Receipt {
            request_id,
            accepted_at: Some(position.clone()),
            durable_at: Some(position),
            completed: true,
        }
    }

    async fn create(&mut self, request: PluginsCreateRequest) -> Result<PluginsCreateResponse, Error> {
        if request.request_id.is_empty() || request.name.is_empty() {
            return Err(Error::new("identity_required", "Create Plugin", "supply a nonempty request identifier and entry name"));
        }
        let encoded = request.encode_to_vec();
        if let Some(original) = self.registry.creates.get(&request.request_id) {
            if original.request != encoded {
                return Err(Error::new("request_conflict", "Create Plugin", "resend the original payload or use a new request identifier"));
            }
            return PluginsCreateResponse::decode(original.response.as_slice()).map_err(|error| problem("Replay Plugin Create", error));
        }
        if self.registry.entries.contains_key(&request.name) {
            return Err(Error::new("entry_exists", "Create Plugin", "choose an unused entry name"));
        }
        let receipts = self.registry.creates.len()
            + self.registry.entries.values().map(|entry| entry.settings_receipts.len() + entry.replacements.len()).sum::<usize>();
        if self.registry.entries.len() >= self.settings.entries.get() || receipts >= self.settings.create_receipts.get() {
            return Err(Error::new("manager_capacity", "Create Plugin", "configure capacity for entries and retained mutation receipts"));
        }
        let placement = request
            .placement
            .as_ref()
            .and_then(|placement| placement.kind.as_ref())
            .ok_or_else(|| Error::new("placement_required", "Create Plugin", "choose remote or managed placement"))?;
        let value = request.value.ok_or_else(|| Error::new("value_required", "Create Plugin", "supply the complete writable value"))?;
        let installation = match placement {
            host::plugin_placement::Kind::Remote(remote) => {
                let endpoint = Endpoint::from_shared(remote.url.clone()).map_err(|error| problem("Create Remote Plugin", error))?;
                let uri = endpoint.uri();
                if uri.scheme_str() != Some("http")
                    || uri.host().is_none()
                    || uri.authority().is_none_or(|authority| authority.as_str().contains('@'))
                {
                    return Err(Error::new("invalid_endpoint", "Create Remote Plugin", "supply a plain gRPC URL without credentials"));
                }
                None
            }
            host::plugin_placement::Kind::Guest(_) => {
                return Err(Error::new(
                    "host_registration_required",
                    "Create Guest Plugin",
                    "register the loaded module through PluginHost.register_guest",
                ));
            }
            host::plugin_placement::Kind::Managed(managed) => {
                Some(Installation::upload(&request.name, &self.storage, managed, &self.settings).await?)
            }
        };
        let mut registry = self.registry.clone();
        let entry = PluginEntry {
            name: request.name.clone(),
            origin: request.origin.unwrap_or_default(),
            placement: request.placement.clone(),
            value: Some(value),
            revision: registry.revision()?,
            state: if value.enabled { PluginState::Connecting } else { PluginState::Stopped } as i32,
            failure: None,
            description: None,
            declarations_digest: vec![],
            process: None,
            activation: u64::from(value.enabled),
        };
        let response = PluginsCreateResponse {
            entry: Some(entry.clone()),
            receipt: Some(self.receipt(request.request_id.clone())),
        };
        registry.entries.insert(
            entry.name.clone(),
            SavedEntry {
                entry: entry.encode_to_vec(),
                state_key: state_key(&entry.name),
                executable: installation.as_ref().map(|installation| installation.executable().to_owned()),
                executable_digest: installation.as_ref().map(Installation::digest),
                generation: entry.activation,
                settings: Vec::new(),
                settings_revision: Vec::new(),
                settings_receipts: BTreeMap::new(),
                replacements: BTreeMap::new(),
            },
        );
        registry.creates.insert(
            request.request_id,
            SavedMutation {
                request: encoded,
                response: response.encode_to_vec(),
            },
        );
        self.commit(registry, changed(entry.clone())).await?;
        if let Some(installation) = installation {
            installation.commit();
        }
        self.start(&entry.name);
        Ok(response)
    }

    /// Add an Entry the Application Keeps Itself, Such as a Bundle From Its Plugin Folder, and Start It.
    async fn install(&mut self, install: Install, unpacked: Option<Unpacked>) -> Result<PluginEntry, Error> {
        if install.name.is_empty() || self.registry.entries.contains_key(&install.name) {
            return Err(Error::new("entry_exists", "Install Plugin", "choose an unused, nonempty entry name"));
        }
        if self.registry.entries.len() >= self.settings.entries.get() {
            return Err(Error::new("manager_capacity", "Install Plugin", "configure capacity for every installed entry"));
        }
        let (placement, installation) = match &install.source {
            InstallSource::Bundle(_) => {
                let Unpacked { installation, sha256 } = unpacked
                    .ok_or_else(|| Error::new("bundle_unpacked", "Install Plugin", "unpack the bundle through Manager::install"))?;
                let managed = host::PluginManaged { content: None, sha256: sha256.to_vec() };
                (host::plugin_placement::Kind::Managed(managed), Some(installation))
            }
            InstallSource::Remote(url) => (host::plugin_placement::Kind::Remote(host::PluginRemote { url: url.clone() }), None),
        };
        let mut registry = self.registry.clone();
        restore(&mut registry, &install, placement, installation.as_ref())?;
        let entry = registry.values()?.remove(&install.name).expect("installed entry exists");
        self.commit(registry, changed(entry.clone())).await?;
        if let Some(installation) = installation {
            installation.commit();
        }
        self.start(&install.name);
        Ok(entry)
    }

    pub(super) fn entry(&self, name: &str, revision: &[u8], action: &str) -> Result<PluginEntry, Error> {
        let entry = self.snapshots.back().and_then(|snapshot| snapshot.entries.get(name)).cloned().ok_or_else(|| {
            Error::new("entry_missing", format!("{action}: Entry Does Not Exist"), "list plugins and select an existing entry")
        })?;
        if entry.revision != revision {
            return Err(Error::new(
                "revision_conflict",
                format!("{action}: Revision Conflict"),
                "get again and retry with the current revision",
            ));
        }
        Ok(entry)
    }

    async fn set(&mut self, request: PluginsSetRequest) -> Result<PluginsSetResponse, Error> {
        let mut entry = self.entry(&request.name, &request.expected_revision, "Set Plugin")?;
        self.forget_revival(&entry.name);
        let value = request.value.ok_or_else(|| Error::new("value_required", "Set Plugin", "supply the complete writable value"))?;
        if entry.value.as_ref() == Some(&value) && entry.state != PluginState::Stopping as i32 {
            let position = model::Position {
                history: Some(self.history.clone()),
                sequence: self.sequence,
            };
            self.issued.insert(position.sequence);
            return Ok(PluginsSetResponse {
                entry: Some(entry),
                receipt: Some(model::Receipt {
                    request_id: String::new(),
                    accepted_at: Some(position.clone()),
                    durable_at: Some(position),
                    completed: true,
                }),
            });
        }
        let mut registry = self.registry.clone();
        entry.value = Some(value);
        entry.revision = registry.revision()?;
        if value.enabled {
            entry.process = None;
        }
        entry.failure = None;
        entry.activation = next_activation(entry.activation)?;
        entry.state = if value.enabled { PluginState::Connecting } else { PluginState::Stopping } as i32;
        registry.entries.get_mut(&entry.name).expect("entry exists").generation = entry.activation;
        registry.entries.get_mut(&entry.name).expect("entry exists").entry = entry.encode_to_vec();
        let mut response = PluginsSetResponse {
            entry: Some(entry.clone()),
            receipt: Some(self.receipt(String::new())),
        };
        self.commit(registry, changed(entry.clone())).await?;
        let stopped = if is_guest(&entry) && !value.enabled {
            match &self.guest_control {
                Some(control) => {
                    let task = tokio::spawn(control(entry.name.clone(), GuestAction::Stop));
                    self.wait(task).await?
                }
                None => Ok(()),
            }
        } else {
            self.stop(&entry.name).await
        };
        if let Err(error) = stopped {
            let failure = problem("Set Plugin State", &error);
            self.cleanup_failure(&entry.name, error).await?;
            return Err(failure);
        }
        if !value.enabled {
            entry.state = PluginState::Stopped as i32;
            entry.process = None;
            entry.failure = None;
            let mut registry = self.registry.clone();
            registry.entries.get_mut(&entry.name).expect("entry exists").entry = entry.encode_to_vec();
            self.commit(registry, changed(entry.clone())).await?;
            response.entry = Some(entry.clone());
            response.receipt.as_mut().expect("mutation has a receipt").durable_at = self.cut().positions.into_iter().next();
            self.issued.insert(self.sequence);
        }
        self.start(&entry.name);
        Ok(response)
    }

    async fn restart(&mut self, request: PluginsRestartRequest) -> Result<PluginsRestartResponse, Error> {
        let entry = self.entry(&request.name, &request.expected_revision, "Restart Plugin")?;
        if !entry.value.as_ref().is_some_and(|value| value.enabled) {
            return Err(Error::new("plugin_disabled", "Restart Plugin", "enable the entry with Set before restarting it"));
        }
        self.forget_revival(&entry.name);
        let entry = self.reactivate(entry).await?;
        Ok(PluginsRestartResponse { entry: Some(entry) })
    }

    /// Replace an Enabled Entry's Activation With a New One.
    async fn reactivate(&mut self, mut entry: PluginEntry) -> Result<PluginEntry, Error> {
        entry.activation = next_activation(entry.activation)?;
        entry.state = PluginState::Connecting as i32;
        entry.failure = None;
        entry.process = None;
        let mut registry = self.registry.clone();
        registry.entries.get_mut(&entry.name).expect("entry exists").generation = entry.activation;
        registry.entries.get_mut(&entry.name).expect("entry exists").entry = entry.encode_to_vec();
        self.commit(registry, changed(entry.clone())).await?;
        if let Err(error) = self.stop(&entry.name).await {
            let failure = problem("Restart Plugin", &error);
            self.cleanup_failure(&entry.name, error).await?;
            return Err(failure);
        }
        self.start(&entry.name);
        Ok(entry)
    }

    /// Restart a Managed Entry Whose Process Ended, if Its Ended Activation Is Still the Current One.
    async fn revive_ended(&mut self, name: &str, activation: u64) -> Result<(), Error> {
        if let Some(revival) = self.revivals.get_mut(name)
            && revival.pending.as_ref().is_some_and(|(pending, _)| *pending == activation)
        {
            revival.pending = None;
        }
        let Some(entry) = self.snapshots.back().and_then(|snapshot| snapshot.entries.get(name)).cloned() else {
            return Ok(());
        };
        let current = self.registry.entries.get(name).is_some_and(|saved| saved.generation == activation);
        if !current || !revivable(&entry) {
            return Ok(());
        }
        self.reactivate(entry).await.map(drop)
    }

    /// Schedule a Restart for a Managed Entry Whose Activation Ended, Backing Off While It Keeps Ending.
    fn schedule_revival(&mut self, entry: &PluginEntry, activation: u64) {
        let revival = self.revivals.entry(entry.name.clone()).or_insert(Revival { failures: 0, pending: None });
        if revival.pending.as_ref().is_some_and(|(pending, task)| *pending == activation && !task.is_finished()) {
            return;
        }
        let delay = revival_delay(revival.failures);
        revival.failures = revival.failures.saturating_add(1);
        let failure = entry.failure.as_ref().map(|failure| failure.message.clone()).unwrap_or_default();
        tracing::warn!(
            target: "harmos::plugin", plugin = %entry.name, activation, %failure, delay_ms = delay.as_millis() as u64,
            "managed plugin ended; restarting it"
        );
        let commands = self.commands.clone();
        let name = entry.name.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = commands.send(Command::Revive { name, activation }).await;
        });
        if let Some((_, previous)) = revival.pending.replace((activation, task)) {
            previous.abort();
        }
    }

    /// Drop an Entry's Restart History and Any Restart Still Waiting.
    fn forget_revival(&mut self, name: &str) {
        if let Some(Revival { pending: Some((_, task)), .. }) = self.revivals.remove(name) {
            task.abort();
        }
    }

    async fn delete(&mut self, request: PluginsDeleteRequest) -> Result<PluginsDeleteResponse, Error> {
        let entry = self.entry(&request.name, &request.expected_revision, "Delete Plugin")?;
        self.forget_revival(&entry.name);
        let mut registry = self.registry.clone();
        let saved = registry.entries.remove(&entry.name).expect("entry exists");
        let response = PluginsDeleteResponse {
            receipt: Some(self.receipt(String::new())),
        };
        if is_guest(&entry) {
            if let Some(control) = &self.guest_control {
                let task = tokio::spawn(control(entry.name.clone(), GuestAction::Remove));
                self.wait(task).await??;
            }
        } else {
            self.stop(&entry.name).await?;
        }
        // The Installation Leaves Before the Entry: a Folder Still in Use Keeps Both, and the Entry Serves Again.
        let retired = match saved.executable.as_deref().map(|executable| super::content::retire(&entry.name, executable, &self.settings)) {
            Some(Err(error)) => return Err(self.revive(entry, error).await),
            Some(Ok(retired)) => retired,
            None => None,
        };
        let deleted = PluginChange {
            kind: Some(host::plugin_change::Kind::Deleted(entry.name.clone())),
        };
        if let Err(error) = self.commit(registry, deleted).await {
            let error = match retired.map_or(Ok(()), super::content::Retired::restore) {
                Ok(()) => error,
                Err(restore) => problem("Delete Plugin", format!("{error}; restoring its installation also failed: {restore}")),
            };
            return Err(self.revive(entry, error).await);
        }
        let key = format!("{}{}", super::state_prefix(&self.settings.namespace), saved.state_key);
        self.states.retire(key).await?;
        if let Some(retired) = retired {
            retired.purge();
        }
        Ok(response)
    }

    /// Serve an Entry Again After Its Delete Stopped It and Then Failed.
    async fn revive(&mut self, entry: PluginEntry, error: Error) -> Error {
        if !entry.value.as_ref().is_some_and(|value| value.enabled) {
            return error;
        }
        let restart = PluginsRestartRequest {
            name: entry.name,
            expected_revision: entry.revision,
        };
        match self.restart(restart).await {
            Ok(_) => error,
            Err(restart) => problem("Delete Plugin", format!("{error}; restarting the plugin also failed: {restart}")),
        }
    }

    fn start(&mut self, name: &str) {
        let entry = self.snapshots.back().and_then(|snapshot| snapshot.entries.get(name)).expect("persisted entry exists");
        if !entry.value.as_ref().is_some_and(|value| value.enabled) {
            return;
        }
        let saved = self.registry.entries.get(name).expect("persisted entry exists");
        if is_guest(entry) {
            if let Some(control) = &self.guest_control {
                let future = control(name.to_owned(), GuestAction::Restart);
                tokio::spawn(async move {
                    if let Err(error) = future.await {
                        tracing::error!(%error, "guest entry activation failed");
                    }
                });
            }
            return;
        }
        let placement = match entry.placement.as_ref().and_then(|placement| placement.kind.as_ref()) {
            Some(host::plugin_placement::Kind::Remote(remote)) => Ok(Placement::Remote(remote.url.clone())),
            Some(host::plugin_placement::Kind::Managed(_)) => managed(saved, &self.settings),
            Some(host::plugin_placement::Kind::Guest(_)) => unreachable!("guest handled above"),
            None => Err(Error::new("placement_required", "Start Plugin", "restore a valid placement")),
        };
        let values = (!saved.settings.is_empty())
            .then(|| model::SettingValues::decode(saved.settings.as_slice()))
            .transpose()
            .map_err(|error| problem("Restore Plugin Settings", error));
        let (cancel, cancelled) = oneshot::channel();
        let attachment = placement.and_then(|placement| values.map(|values| (self.attach)(name.to_owned(), placement, values, cancelled)));
        self.monitor(name, saved.generation, attachment, Some(cancel));
    }
    pub(super) fn monitor(
        &mut self, name: &str, activation: u64, attachment: Result<Attachment, Error>, cancel: Option<oneshot::Sender<()>>,
    ) {
        let commands = self.commands.clone();
        let name = name.to_owned();
        let (stop, mut stopping) = oneshot::channel();
        let worker_name = name.clone();
        let task = tokio::spawn(async move {
            let attached = match attachment {
                Ok(mut attachment) => tokio::select! {
                    biased;
                    _ = &mut stopping => {
                        if let Some(cancel) = cancel { let _ = cancel.send(()); }
                        match attachment.await {
                            Ok(attached) => attached.stop("Plugin Entry Stopped During Startup").await.map_err(|error| problem("Stop Starting Plugin", error))?,
                            Err(error @ grpc::Error::Reap(_)) => return Err(problem("Stop Starting Plugin", error)),
                            Err(_) => {},
                        }
                        return Ok(());
                    },
                    result = &mut attachment => result,

                },
                Err(error) => Err(grpc::Error::Invalid(error.to_string())),
            };
            let attached = match attached {
                Ok(attached) => attached,
                Err(error) => {
                    let error = Arc::new(error);
                    let command = Command::Health {
                        name: worker_name,
                        activation,
                        status: Box::new(Err(error.clone())),
                    };
                    tokio::select! { _ = &mut stopping => {}, _ = commands.send(command) => {} }
                    return match error.as_ref() {
                        grpc::Error::Reap(_) => Err(problem("Reap Starting Plugin", error)),
                        _ => Ok(()),
                    };
                }
            };
            let mut status = attached.status();
            let mut terminal_failure;
            loop {
                let current = status.borrow_and_update().clone();
                terminal_failure = current.activation.is_none() && current.failure.is_some();
                let command = Command::Health {
                    name: worker_name.clone(),
                    activation,
                    status: Box::new(Ok(current)),
                };
                tokio::select! {
                    biased;
                    _ = &mut stopping => break,
                    result = commands.send(command) => if result.is_err() { break; },
                }
                tokio::select! {
                    biased;
                    _ = &mut stopping => break,
                    result = status.changed() => if result.is_err() { break; },
                }
            }
            match attached.stop("Plugin Entry Activation Replaced").await {
                Ok(()) => Ok(()),
                Err(error) if matches!(error.as_ref(), grpc::Error::Reap(_)) => {
                    Err(Error::new(UNREAPED, format!("Stop Plugin Activation: {error}"), "end the plugin's process, then retry the action"))
                }
                Err(_) if terminal_failure => Ok(()),
                Err(error) => Err(problem("Stop Plugin Activation", error)),
            }
        });
        self.workers.insert(
            name,
            Worker {
                activation: None,
                stop: Some(stop),
                task: Some(task),
                failure: None,
            },
        );
    }

    pub(super) async fn stop(&mut self, name: &str) -> Result<(), Error> {
        let Some(mut worker) = self.workers.remove(name) else {
            return Ok(());
        };
        if let Some(stop) = worker.stop.take() {
            let _ = stop.send(());
        }
        // Only a Process That May Still Run Keeps the Worker; Every Other Failure Is Reported Once.
        if let Some(failure) = &worker.failure {
            let error = Error(Box::new(failure.clone()));
            self.workers.insert(name.to_owned(), worker);
            return Err(error);
        }
        let Some(task) = worker.task.take() else {
            return Ok(());
        };
        let result = self.wait(task).await.and_then(|result| result);
        if let Err(error) = &result
            && error.0.code == UNREAPED
        {
            worker.failure = Some((*error.0).clone());
            self.workers.insert(name.to_owned(), worker);
        }
        result
    }

    pub(super) async fn cleanup_failure(&mut self, name: &str, error: Error) -> Result<PluginEntry, Error> {
        let mut entry = self.snapshots.back().and_then(|snapshot| snapshot.entries.get(name)).cloned().ok_or_else(missing)?;
        record_failure(&mut entry, Some(*error.0));
        let mut registry = self.registry.clone();
        registry.entries.get_mut(name).expect("entry exists").entry = entry.encode_to_vec();
        self.commit(registry, changed(entry.clone())).await?;
        Ok(entry)
    }

    fn describe(&self, entry: &mut PluginEntry, current: Activation) -> Result<(), Error> {
        entry.declarations_digest = current.description.declarations.as_ref().expect("admitted catalog exists").digest.clone();
        entry.process = current.process_id.map(|id| PluginProcess {
            id,
            executable_digest: current.executable_digest.map(|digest| digest.to_vec()).unwrap_or_default(),
            started_at: current.description.started_at,
        });
        let version = match entry.placement.as_ref().and_then(|placement| placement.kind.as_ref()) {
            Some(host::plugin_placement::Kind::Managed(_)) => {
                let saved = self.registry.entries.get(&entry.name).expect("selected entry exists");
                super::content::version(saved, &self.settings)?
            }
            _ => current.description.version,
        };
        entry.description = Some(PluginDescription {
            id: current.description.id,
            version,
            started_at: current.description.started_at,
            declarations: current.description.declarations,
            revision: current.description.revision,
            sdk: current.description.sdk,
            sdk_version: current.description.sdk_version,
        });
        Ok(())
    }

    async fn admitted(&mut self, current: Activation) -> Result<(), Error> {
        let name = current.entry_name.as_ref().expect("entry activation names its owner");
        let mut entry = self.snapshots.back().and_then(|snapshot| snapshot.entries.get(name)).cloned().ok_or_else(missing)?;
        self.describe(&mut entry, current)?;
        let mut registry = self.registry.clone();
        registry.entries.get_mut(&entry.name).expect("admitted entry exists").entry = entry.encode_to_vec();
        self.commit(registry, changed(entry)).await
    }

    async fn health(&mut self, name: String, activation: u64, status: Result<Status, Arc<grpc::Error>>) -> Result<(), Error> {
        let Some(mut entry) = self.snapshots.back().and_then(|snapshot| snapshot.entries.get(&name)).cloned() else {
            return Ok(());
        };
        if self.registry.entries.get(&name).is_none_or(|saved| saved.generation != activation)
            || !entry.value.as_ref().is_some_and(|value| value.enabled)
        {
            return Ok(());
        }
        if let Some(worker) = self.workers.get_mut(&name) {
            worker.activation = status.as_ref().ok().and_then(|status| status.activation.clone());
        }
        // An Activation That Attached and Then Ended Is Restarted, and so Is Each Failed Start While It Recovers; a
        // Plugin That Never Started Keeps Its Failure Until Set or Restart.
        let mut ended = false;
        match status {
            Ok(status) => {
                if let Some(current) = status.activation {
                    entry.activation = activation
                        .checked_add(current.number - 1)
                        .ok_or_else(|| Error::new("activation_exhausted", "Reconnect Plugin", "create a new entry"))?;
                    entry.state = PluginState::Ready as i32;
                    // A Ready Activation Reports a Stream Whose Demand Failed; Its Other Streams Keep Publishing.
                    let failure = status.failure.map(|failure| {
                        failure.lifecycle_failure(&name).unwrap_or_else(|| model::Failure {
                            classification: model::Classification::Permanent as i32,
                            code: "plugin_stream_failed".into(),
                            message: failure.to_string(),
                            action: "follow the reported action, then Restart the plugin".into(),
                            plugin: name.clone(),
                            ..Default::default()
                        })
                    });
                    record_failure(&mut entry, failure);
                    self.describe(&mut entry, current)?;
                } else {
                    entry.process = None;
                    ended = true;
                    let (failure, unreachable) = match status.failure {
                        Some(failure) => (activation_failure(&name, &failure), unreachable(&failure)),
                        None => (unavailable(&name, "plugin activation stopped".into()), true),
                    };
                    lost(&mut entry, failure, unreachable);
                }
            }
            Err(error) => {
                entry.process = None;
                lost(&mut entry, activation_failure(&name, &error), unreachable(&error));
            }
        }
        if entry.state == PluginState::Ready as i32 {
            self.forget_revival(&name);
        } else if (ended || self.revivals.contains_key(&name)) && revivable(&entry) {
            self.schedule_revival(&entry, activation);
        }
        let mut registry = self.registry.clone();
        registry.entries.get_mut(&name).expect("entry exists").entry = entry.encode_to_vec();
        self.commit(registry, changed(entry)).await
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Add One Entry the Application Installed.
fn restore(
    registry: &mut Registry, install: &Install, placement: host::plugin_placement::Kind, installation: Option<&Installation>,
) -> Result<(), Error> {
    let name = install.name.as_str();
    let enabled = install.enabled;
    let activation = u64::from(enabled);
    let entry = PluginEntry {
        name: name.to_owned(),
        origin: install.origin.clone(),
        placement: Some(host::PluginPlacement { kind: Some(placement) }),
        value: Some(host::PluginValue { enabled }),
        revision: registry.revision()?,
        state: if enabled { PluginState::Connecting } else { PluginState::Stopped } as i32,
        activation,
        ..Default::default()
    };
    let settings = (!install.settings.values.is_empty()).then(|| install.settings.encode_to_vec());
    registry.entries.insert(
        name.to_owned(),
        SavedEntry {
            entry: entry.encode_to_vec(),
            state_key: state_key(name),
            executable: installation.map(|installation| installation.executable().to_owned()),
            executable_digest: installation.map(Installation::digest),
            generation: activation,
            settings: settings.unwrap_or_default(),
            settings_revision: Vec::new(),
            settings_receipts: BTreeMap::new(),
            replacements: BTreeMap::new(),
        },
    );
    Ok(())
}

/// The Durable Plugin State Key of an Entry Name, Stable Across Restarts.
pub(super) fn state_key(name: &str) -> u64 {
    u64::from_be_bytes(Sha256::digest(name.as_bytes())[..8].try_into().expect("a SHA-256 digest has eight leading bytes"))
}

pub(super) fn is_guest(entry: &PluginEntry) -> bool {
    matches!(entry.placement.as_ref().and_then(|placement| placement.kind.as_ref()), Some(host::plugin_placement::Kind::Guest(_)))
}

/// A Failed Mutation Names the Entry It Was For.
fn attributed<T>(name: &str, result: Result<T, Error>) -> Result<T, Error> {
    result.map_err(|mut error| {
        if error.0.plugin.is_empty() {
            error.0.plugin = name.to_owned();
        }
        error
    })
}

fn missing() -> Error {
    Error::new("entry_missing", "Get Plugin Entry", "list plugins and select an existing entry")
}
pub(super) fn next_activation(value: u64) -> Result<u64, Error> {
    value.checked_add(1).ok_or_else(|| Error::new("activation_exhausted", "Restart Plugin", "create a new entry"))
}
pub(super) fn changed(entry: PluginEntry) -> PluginChange {
    PluginChange {
        kind: Some(host::plugin_change::Kind::Entry(entry)),
    }
}
/// An Entry Whose Activation Ended Is Unavailable With Its Failure, but an Unreachable Remote Endpoint Is Offline.
///
/// Remote plugins are started and stopped outside the host, so an endpoint that does not answer is not a failure.
fn lost(entry: &mut PluginEntry, failure: model::Failure, unreachable: bool) {
    let remote =
        matches!(entry.placement.as_ref().and_then(|placement| placement.kind.as_ref()), Some(host::plugin_placement::Kind::Remote(_)));
    if remote && unreachable {
        entry.state = PluginState::Offline as i32;
        entry.failure = None;
    } else {
        entry.state = PluginState::Unavailable as i32;
        record_failure(entry, Some(failure));
    }
}

/// An Enabled Managed Entry Whose Activation Ended With a Failure; the Manager Starts It Again.
///
/// Remote entries reconnect under their own placement policy, and guests are restarted by their host.
fn revivable(entry: &PluginEntry) -> bool {
    let managed =
        matches!(entry.placement.as_ref().and_then(|placement| placement.kind.as_ref()), Some(host::plugin_placement::Kind::Managed(_)));
    managed
        && entry.value.as_ref().is_some_and(|value| value.enabled)
        && entry.state == PluginState::Unavailable as i32
        && entry.failure.is_some()
}

/// The Wait Before the Next Restart After `failures` Consecutive Ended Activations.
fn revival_delay(failures: u32) -> Duration {
    FIRST_REVIVAL.saturating_mul(2_u32.saturating_pow(failures)).min(LONGEST_REVIVAL)
}

/// A Connection That Could Not Be Made or Was Lost, as Opposed to a Plugin That Answered and Was Refused.
fn unreachable(error: &grpc::Error) -> bool {
    matches!(error, grpc::Error::Transport(_) | grpc::Error::Disconnected | grpc::Error::Io(_))
}

/// The Failure an Entry Reports for an Ended or Failed Activation, With Any Startup Diagnostics.
fn activation_failure(name: &str, error: &grpc::Error) -> model::Failure {
    error.lifecycle_failure(name).unwrap_or_else(|| model::Failure {
        diagnostics: error.diagnostics().unwrap_or_default().into(),
        ..unavailable(name, error.to_string())
    })
}

/// Set an Entry's Failure; Entering a New Failed State Writes Exactly One Host Log Record.
///
/// Health reports repeat the retained failure on every status change, so an unchanged failure is not logged again.
pub(super) fn record_failure(entry: &mut PluginEntry, failure: Option<model::Failure>) {
    if let Some(failure) = &failure
        && entry.failure.as_ref() != Some(failure)
    {
        let caller_correctable = matches!(
            model::Classification::try_from(failure.classification),
            Ok(model::Classification::Transient
                | model::Classification::Refused
                | model::Classification::Cancelled
                | model::Classification::TimedOut)
        );
        let (name, activation, code, message, action, diagnostics) =
            (&entry.name, entry.activation, &failure.code, &failure.message, &failure.action, &failure.diagnostics);
        if caller_correctable {
            tracing::warn!(target: "harmos::plugin", plugin = %name, activation, %code, %message, %action, %diagnostics, "plugin entry failed");
        } else {
            tracing::error!(target: "harmos::plugin", plugin = %name, activation, %code, %message, %action, %diagnostics, "plugin entry failed");
        }
    }
    entry.failure = failure;
}

pub(super) fn unavailable(name: &str, cause: String) -> model::Failure {
    model::Failure {
        classification: model::Classification::Transient as i32,
        code: "plugin_unavailable".into(),
        message: format!("Activate Plugin: {cause}"),
        action: "correct the reported cause and Restart the plugin".into(),
        plugin: name.into(),
        ..Default::default()
    }
}
async fn watch_event(
    sender: &mpsc::Sender<PluginsWatchResponse>, event: PluginsWatchResponse, max_bytes: usize, resolved_at: &mut Option<model::ReadCut>,
) -> bool {
    if event.encoded_len() > max_bytes {
        let event = PluginsWatchResponse {
            resolved_at: resolved_at.clone(),
            event: Some(host::plugins_watch_response::Event::ResyncRequired(CAPACITY_ACTION.into())),
        };
        let _ = sender.send(event).await;
        return false;
    }
    let cut = event.resolved_at.clone();
    if sender.send(event).await.is_err() {
        return false;
    }
    *resolved_at = cut;
    true
}

fn selected(event: &PluginsWatchResponse, name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    match &event.event {
        Some(host::plugins_watch_response::Event::Change(change)) => match &change.kind {
            Some(host::plugin_change::Kind::Entry(entry)) => entry.name == name,
            Some(host::plugin_change::Kind::Deleted(deleted)) => deleted == name,
            None => false,
        },
        _ => true,
    }
}
pub(super) fn managed(saved: &SavedEntry, settings: &PluginManagerSettings) -> Result<Placement, Error> {
    let executable = saved
        .executable
        .as_ref()
        .ok_or_else(|| Error::new("executable_missing", "Start Managed Plugin", "recreate the entry from a verified bundle"))?;
    bundle::validate_path(executable).map_err(|error| problem("Verify Installed Executable Path", error))?;
    let executable = settings.directory.join(executable);
    let bytes = fs::read(&executable).map_err(|error| problem("Read Installed Executable", error))?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    if saved.executable_digest != Some(digest) {
        return Err(Error::new(
            "executable_digest",
            "Start Managed Plugin: Installed Executable Was Changed",
            "recreate the entry from the original verified bundle",
        ));
    }
    if executable.file_name().is_some_and(|name| name == "manifest.json") {
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|error| problem("Read Installed Manifest", error))?;
        let launch = manifest
            .launch
            .as_ref()
            .ok_or_else(|| Error::new("launch_missing", "Start Managed Plugin", "reinstall the original command bundle"))?;
        let root = executable.parent().expect("installed manifest has a parent");
        let placement = Managed::launch(launch, root).map_err(|error| {
            Error::new("launch_program", error.to_string(), &format!("install {} at its declared location and retry", launch[0]))
        })?;
        let canonical_root = root.canonicalize().map_err(|error| problem("Resolve Installed Bundle", error))?;
        for file in &manifest.files {
            bundle::validate_path(&file.path).map_err(|error| problem("Verify Installed File Path", error))?;
            let path = root.join(&file.path).canonicalize().map_err(|error| problem("Read Installed File", error))?;
            if !path.starts_with(&canonical_root) {
                return Err(Error::new(
                    "installation_path",
                    "Start Managed Plugin",
                    "reinstall the original bundle inside the manager directory",
                ));
            }
            let bytes = fs::read(path).map_err(|error| problem("Read Installed File", error))?;
            if file.verify(&bytes).is_err() {
                return Err(Error::new(
                    "file_digest",
                    "Start Managed Plugin: Installed File Was Changed",
                    "reinstall the original verified bundle",
                ));
            }
        }
        return Ok(Placement::Managed(placement));
    }
    Ok(Placement::Managed(Managed {
        executable,
        directory: None,
        arguments: vec![],
        environment: Default::default(),
    }))
}
/* === Tests === */

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use harmos_protocol::host::PluginEntry;
    use harmos_protocol::model;
    use tracing_subscriber::layer::{Context, SubscriberExt};

    use super::record_failure;

    /// Counts Host Log Records by Level.
    #[derive(Clone, Default)]
    struct Records(Arc<Mutex<Vec<tracing::Level>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Records {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if event.metadata().target() == "harmos::plugin" {
                self.0.lock().unwrap().push(*event.metadata().level());
            }
        }
    }

    fn failure(code: &str, classification: model::Classification) -> model::Failure {
        model::Failure {
            classification: classification as i32,
            code: code.into(),
            ..Default::default()
        }
    }

    #[test]
    fn each_failed_state_change_writes_exactly_one_record() {
        let records = Records::default();
        let subscriber = tracing_subscriber::registry().with(records.clone());
        tracing::subscriber::with_default(subscriber, || {
            let mut entry = PluginEntry {
                name: "plugin".into(),
                ..Default::default()
            };

            // Entering a Failed State Logs Once; Health Repeating the Same Failure Does Not.
            record_failure(&mut entry, Some(failure("plugin_unavailable", model::Classification::Transient)));
            record_failure(&mut entry, Some(failure("plugin_unavailable", model::Classification::Transient)));

            // A Different Failure Is a New State Change; Clearing It Logs Nothing.
            record_failure(&mut entry, Some(failure("manager_failure", model::Classification::Permanent)));
            record_failure(&mut entry, None);
            assert!(entry.failure.is_none());
        });
        assert_eq!(*records.0.lock().unwrap(), [tracing::Level::WARN, tracing::Level::ERROR]);
    }

    #[test]
    fn only_an_enabled_managed_entry_that_failed_is_revived() {
        use harmos_protocol::host::{PluginManaged, PluginPlacement, PluginRemote, PluginState, PluginValue, plugin_placement::Kind};

        use super::revivable;

        let entry = |state: PluginState, enabled: bool, kind: Kind| PluginEntry {
            placement: Some(PluginPlacement { kind: Some(kind) }),
            value: Some(PluginValue { enabled }),
            state: state as i32,
            failure: (state == PluginState::Unavailable).then(|| failure("plugin_unavailable", model::Classification::Transient)),
            ..Default::default()
        };
        let managed = || Kind::Managed(PluginManaged::default());
        assert!(revivable(&entry(PluginState::Unavailable, true, managed())));
        assert!(!revivable(&entry(PluginState::Unavailable, false, managed())), "a disabled entry stays stopped");
        assert!(!revivable(&entry(PluginState::Unavailable, true, Kind::Remote(PluginRemote::default()))), "remote entries reconnect");
        assert!(!revivable(&entry(PluginState::Ready, true, managed())));
        assert!(!revivable(&entry(PluginState::Stopped, true, managed())));
    }

    #[test]
    fn restarts_back_off_while_the_plugin_keeps_ending() {
        use std::time::Duration;

        use super::{LONGEST_REVIVAL, revival_delay};

        assert_eq!(revival_delay(0), Duration::from_secs(1));
        assert_eq!(revival_delay(3), Duration::from_secs(8));
        assert_eq!(revival_delay(40), LONGEST_REVIVAL);
    }
}
