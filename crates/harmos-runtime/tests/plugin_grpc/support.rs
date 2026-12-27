/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Plugin Placement Story Mechanics

/* === Imports === */

// Standard Library Imports
use std::{
    path::PathBuf,
    pin::Pin,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

// Third Party Imports
use futures_core::Stream;
use futures_util::stream;
use prost_reflect::ReflectMessage;
use tokio::{
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    sync::{Notify, mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::Instant,
};
use tonic::{Request, Response, Status, Streaming};

// Local Imports
use harmos_protocol::model;
use harmos_protocol::plugin::instance_client::InstanceClient;
use harmos_protocol::plugin::instance_server::{Instance, InstanceServer};
use harmos_protocol::plugin::{CollectionDemandResponse, instance_samples_request, instance_samples_response};
use harmos_protocol::plugin::{
    InstanceGetRequest, InstanceGetResponse, InstanceInvokeRequest, InstanceInvokeResponse, InstanceSamplesRequest,
    InstanceSamplesResponse, InstanceStopRequest, InstanceStopResponse,
};
use harmos_runtime::{
    Runtime,
    clock::{Clock, Reading, Sleep, Source},
    plugin::grpc::{Activation, Launches, PlacementSettings},
};

/* === Type Aliases === */

type Output<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;
pub type App = crate::support::Bank;
type SamplesHandler = Arc<dyn Fn(Streaming<InstanceSamplesRequest>) -> Output<InstanceSamplesResponse> + Send + Sync>;
/// Signals for a Withheld Samples Response: Arrival, Then Abandonment.
type WithheldSamples = (oneshot::Sender<()>, oneshot::Sender<()>);

/* === Structs === */

#[derive(harmos::sdk::Message)]
#[harmos(package = "fixture", file = "fixture/clock.proto")]
pub struct ClockRow {
    pub now: Option<prost_types::Timestamp>,
}

#[derive(Clone)]
pub struct Manual {
    state: Arc<Mutex<TimeState>>,
    registered: Arc<Notify>,
}

struct TimeState {
    reading: Reading,
    timers: Vec<(Instant, oneshot::Sender<()>)>,
}

pub struct Remote {
    pub address: String,
    service: Fixture,
    disconnect: mpsc::Sender<oneshot::Sender<()>>,
    proxy: JoinHandle<()>,
    server: JoinHandle<()>,
}

#[derive(Clone)]
struct Fixture {
    catalog: Arc<Mutex<model::Declarations>>,
    started_at: Arc<AtomicI64>,
    stops: Arc<AtomicUsize>,
    message_bytes: Arc<std::sync::atomic::AtomicU64>,
    pending_description: Arc<Mutex<Option<HeldDescription>>>,
    pending_stop: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    pending_samples: Arc<Mutex<Option<WithheldSamples>>>,
    samples: Arc<Mutex<Option<SamplesHandler>>>,
}

/// A Withheld Description: Reports When It Is Asked, and Answers Once Released or Never.
struct HeldDescription {
    entered: oneshot::Sender<()>,
    release: Option<oneshot::Receiver<()>>,
}

/// Reports a Withheld Samples Request the Host Abandoned.
struct Abandoned(Option<oneshot::Sender<()>>);

/* === Implementations === */

impl Manual {
    pub fn new() -> Self {
        let reading = Clock::real_at(SystemTime::UNIX_EPOCH).read();
        Self {
            state: Arc::new(Mutex::new(TimeState { reading, timers: Vec::new() })),
            registered: Arc::new(Notify::new()),
        }
    }

    pub async fn advance_next(&self) {
        loop {
            let registered = self.registered.notified();
            let timer = {
                let mut state = self.state.lock().unwrap();
                state.timers.retain(|(_, sender)| !sender.is_closed());
                let index = state.timers.iter().enumerate().min_by_key(|(_, timer)| timer.0).map(|(index, _)| index);
                index.map(|index| {
                    let (at, sender) = state.timers.remove(index);
                    let elapsed = at.saturating_duration_since(state.reading.instant);
                    state.reading.instant += elapsed;
                    state.reading.date += elapsed;
                    sender
                })
            };
            if let Some(timer) = timer {
                let _ = timer.send(());
                return;
            }
            registered.await;
        }
    }

    /// Move Time Forward and Fire Every Live Timer Due by the New Instant.
    pub fn advance_by(&self, duration: Duration) {
        let due = {
            let mut state = self.state.lock().unwrap();
            state.reading.instant += duration;
            state.reading.date += duration;
            let now = state.reading.instant;
            let (due, waiting) = std::mem::take(&mut state.timers).into_iter().partition::<Vec<_>, _>(|(at, _)| *at <= now);
            state.timers = waiting;
            due
        };
        for (_, timer) in due {
            let _ = timer.send(());
        }
    }

    /// Report Whether a Live Timer Is Registered for Exactly This Instant.
    pub fn timer_at(&self, deadline: Instant) -> bool {
        self.state.lock().unwrap().timers.iter().any(|(at, timer)| *at == deadline && !timer.is_closed())
    }

    /// Wait Until a Live Timer Is Registered for Exactly This Instant.
    pub async fn registered_at(&self, deadline: Instant) {
        loop {
            let registered = self.registered.notified();
            if self.timer_at(deadline) {
                return;
            }
            registered.await;
        }
    }
}

impl Source for Manual {
    fn read(&self) -> Reading {
        self.state.lock().unwrap().reading
    }

    fn sleep_until(&self, deadline: Instant) -> Sleep {
        let (sender, receiver) = oneshot::channel();
        let mut state = self.state.lock().unwrap();
        if deadline <= state.reading.instant {
            let _ = sender.send(());
        } else {
            state.timers.push((deadline, sender));
        }
        drop(state);
        self.registered.notify_one();
        Box::pin(async move {
            let _ = receiver.await;
        })
    }
}

impl Remote {
    pub async fn start() -> Self {
        let service = Fixture {
            catalog: Arc::new(Mutex::new({
                let mut catalog = model::Declarations::default();
                catalog.digest = harmos_protocol::schema::declarations_digest(&catalog);
                catalog
            })),
            started_at: Arc::new(AtomicI64::new(100)),
            stops: Arc::new(AtomicUsize::new(0)),
            message_bytes: Arc::new(std::sync::atomic::AtomicU64::new(harmos_protocol::transfer::default_message_bytes().get() as u64)),
            pending_description: Arc::new(Mutex::new(None)),
            pending_stop: Arc::new(Mutex::new(None)),
            pending_samples: Arc::new(Mutex::new(None)),
            samples: Arc::new(Mutex::new(None)),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = listener.local_addr().unwrap();
        let incoming = stream::unfold(listener, |listener| async move {
            let socket = listener.accept().await.map(|(socket, _)| socket);
            Some((socket, listener))
        });
        let endpoint = service.clone();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(
                    InstanceServer::new(endpoint)
                        .max_decoding_message_size(harmos_protocol::transfer::default_message_bytes().get())
                        .max_encoding_message_size(harmos_protocol::transfer::default_message_bytes().get()),
                )
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (disconnect, mut commands) = mpsc::channel::<oneshot::Sender<()>>(1);
        let proxy = tokio::spawn(async move {
            let mut tunnels = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (mut downstream, _) = accepted.unwrap();
                        tunnels.spawn(async move {
                            let mut upstream = TcpStream::connect(upstream).await.unwrap();
                            let _ = tokio::io::copy_bidirectional(&mut downstream, &mut upstream).await;
                        });
                    }
                    Some(reply) = commands.recv() => {
                        tunnels.abort_all();
                        while tunnels.join_next().await.is_some() {}
                        let _ = reply.send(());
                    }
                    Some(_) = tunnels.join_next(), if !tunnels.is_empty() => {},
                }
            }
        });
        Self {
            address,
            service,
            disconnect,
            proxy,
            server,
        }
    }

    pub async fn drop_connection(&self, started_at: i64) {
        self.service.started_at.store(started_at, Ordering::SeqCst);
        let (reply, done) = oneshot::channel();
        self.disconnect.send(reply).await.unwrap();
        done.await.unwrap();
    }

    pub fn stops(&self) -> usize {
        self.service.stops.load(Ordering::SeqCst)
    }

    pub fn message_bytes(&self, bytes: u64) {
        self.service.message_bytes.store(bytes, Ordering::SeqCst);
    }

    pub fn samples(&self, handler: impl Fn(Streaming<InstanceSamplesRequest>) -> Output<InstanceSamplesResponse> + Send + Sync + 'static) {
        *self.service.samples.lock().unwrap() = Some(Arc::new(handler));
    }

    pub fn declarations(&self, catalog: model::Declarations) {
        *self.service.catalog.lock().unwrap() = catalog;
    }

    pub fn hold_description(&self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        *self.service.pending_description.lock().unwrap() = Some(HeldDescription { entered: sender, release: None });
        receiver
    }

    /// Delay the Next Description Until `release` Fires: a Plugin That Starts Slowly; Reports When It Is Asked.
    pub fn delay_description(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered, entering) = oneshot::channel();
        let (release, released) = oneshot::channel();
        *self.service.pending_description.lock().unwrap() = Some(HeldDescription { entered, release: Some(released) });
        (entering, release)
    }

    pub fn hold_stop(&self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        *self.service.pending_stop.lock().unwrap() = Some(sender);
        receiver
    }

    /// Withhold the Next Samples Response; Report When It Arrives and When the Host Abandons It.
    pub fn hold_samples(&self) -> (oneshot::Receiver<()>, oneshot::Receiver<()>) {
        let (entered, entering) = oneshot::channel();
        let (abandoned, abandoning) = oneshot::channel();
        *self.service.pending_samples.lock().unwrap() = Some((entered, abandoned));
        (entering, abandoning)
    }

    pub async fn get(&self) -> InstanceGetResponse {
        let mut client = InstanceClient::connect(self.address.clone()).await.unwrap();
        client.get(InstanceGetRequest { revision: 1, ..Default::default() }).await.unwrap().into_inner()
    }
}

impl Drop for Abandoned {
    fn drop(&mut self) {
        let _ = self.0.take().unwrap().send(());
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.proxy.abort();
        self.server.abort();
    }
}

#[tonic::async_trait]
impl Instance for Fixture {
    async fn get(&self, _: Request<InstanceGetRequest>) -> Result<Response<InstanceGetResponse>, Status> {
        let pending = self.pending_description.lock().unwrap().take();
        if let Some(HeldDescription { entered, release }) = pending {
            let _ = entered.send(());
            match release {
                Some(release) => {
                    let _ = release.await;
                }
                None => return std::future::pending().await,
            }
        }
        Ok(Response::new(InstanceGetResponse {
            message_bytes: self.message_bytes.load(Ordering::SeqCst),
            id: "fixture".into(),
            version: "1.0.0".into(),
            revision: 1,
            sdk: "fixture".into(),
            sdk_version: "1.0.0".into(),
            started_at: Some(prost_types::Timestamp {
                seconds: self.started_at.load(Ordering::SeqCst),
                nanos: 0,
            }),
            declarations: Some(self.catalog.lock().unwrap().clone()),
        }))
    }
    type InvokeStream = Output<InstanceInvokeResponse>;
    async fn invoke(&self, _: Request<Streaming<InstanceInvokeRequest>>) -> Result<Response<Self::InvokeStream>, Status> {
        Err(Status::not_found("Unknown Operation"))
    }
    type SamplesStream = Output<InstanceSamplesResponse>;
    async fn samples(&self, request: Request<Streaming<InstanceSamplesRequest>>) -> Result<Response<Self::SamplesStream>, Status> {
        let pending = self.pending_samples.lock().unwrap().take();
        if let Some((entered, abandoned)) = pending {
            let _abandoned = Abandoned(Some(abandoned));
            let _ = entered.send(());
            return std::future::pending().await;
        }
        let handler = self.samples.lock().unwrap().clone().ok_or_else(|| Status::not_found("Unknown Stream"))?;
        Ok(Response::new(handler(request.into_inner())))
    }
    async fn stop(&self, _: Request<InstanceStopRequest>) -> Result<Response<InstanceStopResponse>, Status> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        let pending = self.pending_stop.lock().unwrap().take();
        if let Some(pending) = pending {
            let _ = pending.send(());
            return std::future::pending().await;
        }
        Ok(Response::new(InstanceStopResponse {}))
    }
}

/* === Public Functions === */

pub async fn acknowledge_demand(
    input: &mut Streaming<InstanceSamplesRequest>, output: &mpsc::Sender<Result<InstanceSamplesResponse, Status>>,
) {
    let request = input.message().await.unwrap().unwrap();
    assert!(matches!(request.frame, Some(instance_samples_request::Frame::Demand(_))));
    output
        .send(Ok(InstanceSamplesResponse {
            samples: vec![],
            frame: Some(instance_samples_response::Frame::Demand(CollectionDemandResponse {})),
        }))
        .await
        .unwrap();
}

pub fn clock_types() -> prost_types::FileDescriptorSet {
    let descriptor = model::SettingsDeclarations::default().descriptor();
    let mut types = prost_types::FileDescriptorSet {
        file: descriptor.parent_pool().files().map(|file| file.file_descriptor_proto().clone()).collect(),
    };
    for file in <ClockRow as harmos::sdk::Message>::types().file {
        if !types.file.iter().any(|existing| existing.name == file.name) {
            types.file.push(file);
        }
    }
    types
}

pub fn catalog() -> model::Declarations {
    let types = prost_types::FileDescriptorSet {
        file: vec![prost_types::FileDescriptorProto {
            name: Some("fixture.proto".into()),
            package: Some("fixture".into()),
            syntax: Some("proto3".into()),
            message_type: vec![prost_types::DescriptorProto {
                name: Some("Value".into()),
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    let fingerprint = harmos_protocol::schema::fingerprint("fixture.echo", &types, "fixture.Value", "fixture.Value").unwrap();
    let mut catalog = model::Declarations {
        types: Some(types),
        operations: vec![model::OperationContract {
            id: "fixture.echo".into(),
            request: "fixture.Value".into(),
            response: "fixture.Value".into(),
            visibility: model::Visibility::Public as i32,
            fingerprint,
            ..Default::default()
        }],
        ..Default::default()
    };
    catalog.digest = harmos_protocol::schema::declarations_digest(&catalog);
    catalog
}

pub async fn runtime(clock: Option<Clock>) -> Runtime<App> {
    crate::support::booted(Default::default(), |setup| {
        if let Some(clock) = clock {
            setup.settings().clock(clock);
        }
    })
    .await
}

/// Answer a Whole Window in One Part; Rows Whose Every Field Is Present Concatenate Into Their Columns.
pub fn answer(count: u64, columns: Vec<u8>) -> InstanceSamplesResponse {
    InstanceSamplesResponse {
        samples: Vec::new(),
        frame: Some(harmos_protocol::plugin::instance_samples_response::Frame::Batch(harmos_protocol::plugin::SampleBatch {
            offset: 0,
            count,
            columns,
            last: true,
            failure: None,
        })),
    }
}

pub fn settings() -> PlacementSettings {
    PlacementSettings {
        reconnect_delay: Duration::from_secs(1),
        stop_grace: Duration::from_secs(30),
        stream_window: std::num::NonZeroUsize::new(64).unwrap(),
        interval_window: std::time::Duration::from_secs(1),
        interval_lag: Default::default(),
    }
}

/// Start a Plugin Process With Launch Credentials and Return It With the Address It Announced.
///
/// Its standard output carries no protocol, so it is discarded; the caller chooses the other streams.
pub async fn announced(command: &mut Command) -> (Child, String) {
    let launches = Launches::new();
    let mut launch = launches.reserve("story plugin").await.unwrap();
    let mut child = command.envs(launch.environment()).stdout(Stdio::null()).kill_on_drop(true).spawn().unwrap();
    // Child::wait Closes Stdin; Retain the Caller's Pipe During the Announcement Race.
    let stdin = child.stdin.take();
    let address = tokio::select! {
        biased;
        exit = child.wait() => panic!("the plugin exited with {exit:?} before announcing its address"),
        address = launch.announced() => address.unwrap(),
    };
    child.stdin = stdin;
    drop(launch);
    launches.shutdown().await;
    (child, address.to_string())
}

pub fn binary(name: &str) -> PathBuf {
    let extension = std::env::consts::EXE_SUFFIX;
    if std::env::var_os("STKR_TEST_PROFILE").is_some() {
        return crate::support::fixtures::binary(name, None);
    }
    std::env::var_os(format!("NEXTEST_BIN_EXE_{}", name.replace('-', "_")))
        .or_else(|| std::env::var_os(format!("CARGO_BIN_EXE_{name}")))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into()))
                .join("../../target/debug")
                .join(format!("{name}{extension}"))
        })
}

pub async fn offline(status: &mut watch::Receiver<harmos_runtime::plugin::grpc::Status>) {
    loop {
        if status.borrow_and_update().activation.is_none() {
            return;
        }
        status.changed().await.unwrap();
    }
}

/// Report Whether the Operating System Still Runs This Process Identifier.
pub fn running(process: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: Signal 0 Only Probes the Identifier; No Signal Is Delivered.
        #[allow(unsafe_code)]
        let probed = unsafe { libc::kill(process as libc::pid_t, 0) };
        probed == 0
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, STILL_ACTIVE},
            System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        };
        // SAFETY: The Handle Is Checked and Closed Before Returning.
        #[allow(unsafe_code)]
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
            if handle.is_null() {
                return false;
            }
            let mut code = 0;
            let queried = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            queried != 0 && code == STILL_ACTIVE as u32
        }
    }
}

/// Resolve When the Attachment's Supervisor Has Ended.
pub async fn ended(status: &mut watch::Receiver<harmos_runtime::plugin::grpc::Status>) {
    while status.changed().await.is_ok() {}
}

pub async fn activation(status: &mut watch::Receiver<harmos_runtime::plugin::grpc::Status>, number: u64) -> Activation {
    loop {
        if let Some(activation) = status.borrow_and_update().activation.clone()
            && activation.number >= number
        {
            return activation;
        }
        status.changed().await.unwrap();
    }
}
