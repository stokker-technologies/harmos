/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Plugin Manager Story Mechanics

/* === Modules === */

mod process;

/* === Re-Exports === */

pub use process::Process;

/* === Imports === */

// Standard Library Imports
use std::{
    env, fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

// Third Party Imports
use tokio::process::{Child, Command};
use tonic::Streaming;
use tonic::transport::{Channel, Endpoint};

// Local Imports
use super::super::support::{self, App};
use crate::storage::fixture::Backend;
use crate::storage::fixture::RecoveryBackend;
use crate::storage::fixture::history;
use crate::storage::fixture::storage_settings;
use crate::support::{app, booted, fixtures, report};
use harmos_conformance::host::plugins_client::PluginsClient;
use harmos_packaging::bundle::{self, Executable, Facility, Identity, Source};
use harmos_protocol::host::PluginChange;
use harmos_protocol::host::PluginEntry;
use harmos_protocol::host::PluginPlacement;
use harmos_protocol::host::PluginRemote;
use harmos_protocol::host::PluginState;
use harmos_protocol::host::PluginValue;
use harmos_protocol::host::PluginsCreateRequest;
use harmos_protocol::host::PluginsListRequest;
use harmos_protocol::host::PluginsWatchRequest;
use harmos_protocol::host::PluginsWatchResponse;
use harmos_protocol::host::plugin_change::Kind;
use harmos_protocol::host::plugin_placement;
use harmos_protocol::host::plugins_watch_response::Event;
use harmos_protocol::plugin::InstanceGetRequest;
use harmos_protocol::plugin::InstanceGetResponse;
use harmos_protocol::plugin::instance_client::InstanceClient;
use harmos_runtime::config::GrpcServerSettings;
use harmos_runtime::operations::authorization::{Authorization, Authorizer, Provider};
use harmos_runtime::operations::{CallContext, Lane};
use harmos_runtime::{
    Result, Runtime,
    clock::Clock,
    grpc,
    plugin::manager::{Install, InstallSource, Manager, PluginManagerSettings},
    storage::{StorageBackends, StorageManager, StorageSettings},
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Client = PluginsClient<Channel>;

/* === Structs === */

pub struct Host {
    pub runtime: Arc<Runtime<App>>,
    pub manager: Manager,
    pub storage: StorageManager,
    pub client: Client,
    pub policy: Arc<Policy>,
    pub channel: Channel,
    _listener: grpc::Attached,
}

pub struct Policy(pub AtomicBool);

pub struct Backends {
    pub data: Arc<Backend>,
    pub recovery: Arc<RecoveryBackend>,
}

pub struct Peer {
    pub url: String,
    pub description: InstanceGetResponse,
    child: Child,
}

/// Another Program's Hold on an Installation: Its Files Cannot All Be Removed Until It Is Released.
///
/// On Unix the folder refuses changes instead, which the superuser would bypass.
pub struct Held {
    #[cfg(windows)]
    _file: fs::File,
    #[cfg(unix)]
    folder: PathBuf,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Backends {
    pub fn new() -> Self {
        Self {
            data: Arc::new(Backend::with_catalog(harmos_runtime::storage::ObjectCatalog::default(), history())),
            recovery: Arc::new(RecoveryBackend::new(history())),
        }
    }
}
impl Host {
    pub async fn start(root: &Path, backends: &Backends) -> Self {
        let (clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
        Self::with_clock(root, backends, clock).await
    }
    pub async fn with_clock(root: &Path, backends: &Backends, clock: Clock) -> Self {
        Self::with_storage(root, backends, clock, storage_settings()).await
    }
    pub async fn with_storage(root: &Path, backends: &Backends, clock: Clock, storage_settings: StorageSettings) -> Self {
        report::diagnostics();
        let storage = StorageManager::with_catalog(
            harmos_runtime::storage::ObjectCatalog::default(),
            StorageBackends {
                primary: backends.data.clone(),
                state: backends.recovery.clone(),
            },
            storage_settings,
        )
        .unwrap();
        let manager = Manager::new(settings(root)).unwrap();
        let runtime = booted(Default::default(), |setup| {
            setup.settings().clock(clock).storage(&storage).plugins(manager.clone());
        })
        .await;
        let runtime = Arc::new(runtime);
        app::register(&runtime, harmos_operations::storage_catalog(), Lane::default()).await.unwrap();
        manager.start(&runtime).await.unwrap();
        runtime.operations.register_catalog(harmos_conformance::product::catalog(), Default::default()).await.unwrap();
        runtime.operations.register_catalog(harmos_conformance::product::plugins_catalog(), Default::default()).await.unwrap();
        let policy = Arc::new(Policy(AtomicBool::new(true)));
        runtime.operations.register_authorizer(policy.clone()).unwrap();
        let transport = grpc::Settings {
            address: "127.0.0.1:0".parse().unwrap(),
            reflection: false,
            tls: None,
            connections: nz(8),
            calls_per_connection: nz(16),
            request_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_secs(30),
            web: None,
            operations: GrpcServerSettings::default(),
        };
        let listener = runtime.grpc().attach(transport).await.unwrap();
        let channel = Endpoint::from_shared(format!("http://{}", listener.local_addr())).unwrap().connect().await.unwrap();
        let client = Client::new(channel.clone());
        Self {
            runtime,
            manager,
            storage,
            client,
            policy,
            channel,
            _listener: listener,
        }
    }
    pub async fn close(self) {
        self.runtime.stop().await.unwrap();
    }
    /// Install a Bundle the Way an Application Does, Under `name`.
    pub async fn install(
        &self, name: &str, bytes: Vec<u8>, enabled: bool,
    ) -> std::result::Result<PluginEntry, harmos_runtime::plugin::manager::Error> {
        self.manager
            .install(Install {
                name: name.into(),
                source: InstallSource::Bundle(bytes),
                enabled,
                origin: String::new(),
                settings: Default::default(),
            })
            .await
    }
}

impl Held {
    pub fn hold(installation: &Path) -> Self {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _file = fs::OpenOptions::new().read(true).share_mode(0).open(installation.join("manifest.json")).unwrap();
            Self { _file }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(installation, fs::Permissions::from_mode(0o500)).unwrap();
            Self { folder: installation.into() }
        }
    }
    pub fn release(self) {}
}
impl Drop for Held {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.folder, fs::Permissions::from_mode(0o700));
        }
    }
}

impl Authorizer for Policy {
    fn authorize(&self, _: &CallContext, provider: Provider<'_>) -> Result<Option<Authorization>> {
        Ok(self.0.load(Ordering::SeqCst).then(|| Authorization::Full(provider.contract.clone())))
    }
}

impl Peer {
    pub async fn start() -> Self {
        let (child, address) =
            support::announced(Command::new(support::binary("harmos-conformance-plugin")).arg("--remote").stderr(Stdio::inherit())).await;
        let url = format!("http://{address}");
        let mut client = InstanceClient::connect(url.clone()).await.unwrap();
        let description = client.get(InstanceGetRequest { revision: 1, ..Default::default() }).await.unwrap().into_inner();
        Self { url, description, child }
    }
    pub fn is_running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
    pub async fn close(mut self) {
        self.child.kill().await.unwrap();
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/* === Public Functions === */

pub async fn installs_itself(program: &Path, arguments: &[&str], directory: Option<&Path>) {
    // Serve This Codebase's Plugin in Its Own Process
    let mut command = Command::from(fixtures::command(program));
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let (mut peer, address) =
        support::announced(command.args(arguments).args(["--install-itself", "serve"]).stderr(Stdio::inherit())).await;
    let endpoint = format!("http://{address}");

    // Run Its Entry Program Against a Controlled Host
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let host = Host::start(root.path(), &backends).await;
    host.runtime.operations.register_catalog(harmos_operations::lifecycle_catalog(), Default::default()).await.unwrap();
    let address = format!("http://{}", host._listener.local_addr());
    let mut command = Command::from(fixtures::command(program));
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let result = command.args(arguments).args(["--install-itself", &address, &endpoint]).kill_on_drop(true).output().await.unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), "hello");
    assert!(host.client.clone().list(list()).await.unwrap().into_inner().entries.is_empty());

    // Settle the Host and the Owned External Process
    host.close().await;
    peer.kill().await.unwrap();
    peer.wait().await.unwrap();
}

pub fn language_binary(name: &str, local: &str) -> PathBuf {
    if env::var_os("STKR_TEST_PROFILE").is_some() {
        return fixtures::binary(name, None);
    }
    fixtures::workspace().join(local)
}

pub fn settings(root: &Path) -> PluginManagerSettings {
    PluginManagerSettings {
        state: Default::default(),
        namespace: "plugin-manager-story".into(),
        directory: root.join("plugins"),
        target: if cfg!(target_os = "windows") { "x86_64-pc-windows-msvc" } else { "x86_64-unknown-linux-gnu" }.into(),
        placement: support::settings(),
        bundle: Default::default(),
        entries: nz(16),
        command_capacity: nz(16),
        retained_cuts: nz(64),
        watch_capacity: nz(16),
        response_bytes: nz(1024 * 1024),
    }
}
pub fn remote(name: &str, url: &str) -> PluginsCreateRequest {
    PluginsCreateRequest {
        origin: None,
        name: name.into(),
        placement: Some(PluginPlacement {
            kind: Some(plugin_placement::Kind::Remote(PluginRemote { url: url.into() })),
        }),
        value: Some(PluginValue { enabled: true }),
    }
}
pub fn list() -> PluginsListRequest {
    PluginsListRequest { at: None }
}
pub async fn watch(host: &Host, name: &str) -> Streaming<PluginsWatchResponse> {
    let request = PluginsWatchRequest { name: Some(name.into()), at: None };
    host.client.clone().watch(request).await.unwrap().into_inner()
}
/// The Folders in the Manager Directory, Including Ones That Wait for Their Removal.
pub fn installations(root: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(root.join("plugins")).unwrap();
    entries.map(|entry| entry.unwrap().path()).filter(|path| path.is_dir()).collect()
}
/// Wait Until the Manager Directory Holds Only `kept` and Their Markers, However Long Windows Holds the Rest.
pub async fn settled(root: &Path, kept: &[&Path]) {
    let removed = |path: PathBuf| {
        !kept.iter().any(|kept| path.to_str().unwrap().strip_suffix(".deleted").map_or(path == **kept, |path| Path::new(path) == *kept))
    };
    while fs::read_dir(root.join("plugins")).unwrap().any(|entry| removed(entry.unwrap().path())) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
pub async fn state(watch: &mut Streaming<PluginsWatchResponse>, name: &str, state: PluginState, activation: u64) -> PluginEntry {
    loop {
        let response = watch.message().await.unwrap().expect("plugin state event");
        let entry = match response.event {
            Some(Event::Snapshot(snapshot)) => snapshot.entries.into_iter().find(|entry| entry.name == name),
            Some(Event::Change(PluginChange { kind: Some(Kind::Entry(entry)) })) => Some(entry),
            Some(Event::ResyncRequired(error)) => panic!("{error}"),
            _ => None,
        };
        if let Some(entry) = entry
            && entry.name == name
            && entry.activation >= activation
        {
            if entry.state == state as i32 {
                return entry;
            }
            let waiting_for_ready = state == PluginState::Ready;
            let unavailable = entry.state == PluginState::Unavailable as i32;
            let managed =
                matches!(entry.placement.as_ref().and_then(|placement| placement.kind.as_ref()), Some(plugin_placement::Kind::Managed(_)));
            let failed_start = waiting_for_ready && unavailable && managed;
            assert!(!failed_start, "managed plugin {name} failed before readiness: {:?}", entry.failure);
        }
    }
}
pub fn bundle(executable: bool) -> Vec<u8> {
    bundle_with_startup(executable, None)
}
pub fn bundle_with_startup(executable: bool, control: Option<&str>) -> Vec<u8> {
    let bytes = fs::read(support::binary("harmos-conformance-plugin")).unwrap();
    let source = Source {
        path: if cfg!(target_os = "windows") { "bin/plugin.exe" } else { "bin/plugin" },
        bytes: &bytes,
        executable: executable.then(|| Executable {
            facility: Facility::Sidecar,
            target: settings(Path::new("/")).target,
            registrations: vec![],
        }),
    };
    let mut sources = vec![source];
    if let Some(control) = control {
        sources.push(Source {
            path: "bin/startup-control",
            bytes: control.as_bytes(),
            executable: None,
        });
    }
    bundle::build(
        Identity {
            name: "reference-plugin".into(),
            version: "1.0.0".parse().unwrap(),
            description: "Reference Plugin".into(),
            package: Default::default(),
        },
        &sources,
        None,
        Default::default(),
    )
    .unwrap()
    .bytes()
    .to_vec()
}
/// A Command Bundle Whose Interpreter Runs `script`: "serve conformance" Serves, While
/// "launch conformance" Starts a Second Interpreter That Serves "serve.script", as a Package Runner Would.
pub fn launch_bundle(program: &str, script: &str) -> Vec<u8> {
    let interpreter = fs::read(support::binary("harmos-conformance-plugin")).unwrap();
    let path = format!("bin/interpreter{}", env::consts::EXE_SUFFIX);
    let sources = [
        Source {
            path: &path,
            bytes: &interpreter,
            executable: None,
        },
        Source {
            path: "main.script",
            bytes: script.as_bytes(),
            executable: None,
        },
        Source {
            path: "serve.script",
            bytes: b"serve conformance",
            executable: None,
        },
    ];
    let launch = vec![program.into(), "--bundle-script".into(), "main.script".into(), "$literal argument with spaces".into()];
    bundle::build(
        Identity {
            name: "reference.plugin".into(),
            version: "1.0.0".parse().unwrap(),
            description: "Command Plugin".into(),
            package: Default::default(),
        },
        &sources,
        Some(&launch),
        Default::default(),
    )
    .unwrap()
    .bytes()
    .to_vec()
}
/* === Private Functions === */

fn nz(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}

/* === Tests === */
