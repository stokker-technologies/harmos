/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Scoped Binding Lifecycle Stories

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    collections::BTreeSet,
    sync::{
        self, Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

// Third Party Imports
use futures_util::stream;
use prost::Message;
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot},
};
use tonic::Status;

// Local Imports
use super::{
    invoke_support::{HostFixture, pending},
    support::{self, Manual, Remote},
};
use harmos_protocol::model;
use harmos_protocol::plugin::{self, InstanceSamplesResponse, Sample, instance_samples_request, instance_samples_response};
use harmos_runtime::operations::CallContext;
use harmos_runtime::{
    clock::{Clock, Source},
    plugin::grpc::{Error, Managed, Placement, PlacementSettings},
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A Scope Name Whose Conversion Parks the Binding Thread Inside `bind_grpc`.
struct Racing {
    name: &'static str,
    entered: oneshot::Sender<()>,
    release: sync::mpsc::Receiver<()>,
}

/// Reports a Samples Response Dropped by the Host.
struct Released(String, mpsc::UnboundedSender<String>);

/// A Plugin That Opens Demands but Never Ends a Samples Response.
struct Hung {
    remote: Remote,
    opened: mpsc::UnboundedReceiver<String>,
    half_closed: mpsc::UnboundedReceiver<String>,
    released: mpsc::UnboundedReceiver<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl From<Racing> for String {
    fn from(racing: Racing) -> Self {
        racing.entered.send(()).unwrap();
        racing.release.recv().unwrap();
        racing.name.into()
    }
}

impl Drop for Released {
    fn drop(&mut self) {
        let _ = self.1.send(self.0.clone());
    }
}

impl Hung {
    /// Declare One Device Stream, or an Interval Stream When `interval` Is Given.
    async fn start(interval: Option<prost_types::Duration>) -> Self {
        let remote = Remote::start().await;
        let mut catalog = model::Declarations {
            types: Some(support::clock_types()),
            streams: vec![model::StreamDeclaration {
                id: "fixture.probe".into(),
                row: "fixture.ClockRow".into(),
                interval,
                ..Default::default()
            }],
            ..Default::default()
        };
        catalog.digest = harmos_protocol::schema::declarations_digest(&catalog);
        remote.declarations(catalog);
        let (open, opened) = mpsc::unbounded_channel();
        let (half_close, half_closed) = mpsc::unbounded_channel();
        let (release, released) = mpsc::unbounded_channel();
        remote.samples(move |mut input| {
            let (scope_sender, scope) = oneshot::channel::<String>();
            let open = open.clone();
            let half_close = half_close.clone();
            tokio::spawn(async move {
                let Some(instance_samples_request::Frame::Open(selection)) = input.message().await.unwrap().unwrap().frame else {
                    panic!("Expected Open");
                };
                open.send(selection.scope.clone()).unwrap();
                let _ = scope_sender.send(selection.scope.clone());
                // Observe the Host's Half-Close and Still Never End the Response.
                while input.message().await.ok().flatten().is_some() {}
                let _ = half_close.send(selection.scope);
            });
            let release = release.clone();
            Box::pin(stream::unfold(Some((scope, release)), |state| async move {
                let (scope, release) = state?;
                let scope = scope.await.unwrap_or_default();
                let _released = Released(scope, release);
                std::future::pending::<Option<(Result<InstanceSamplesResponse, Status>, _)>>().await
            }))
        });
        Self { remote, opened, half_closed, released }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// A Device-Stream Plugin That Answers Each Scoped Demand With One Sample.
async fn device() -> Remote {
    let remote = Remote::start().await;
    let mut catalog = model::Declarations {
        types: Some(support::clock_types()),
        streams: vec![model::StreamDeclaration {
            id: "fixture.probe".into(),
            row: "fixture.ClockRow".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    catalog.digest = harmos_protocol::schema::declarations_digest(&catalog);
    remote.declarations(catalog);
    remote.samples(|mut input| {
        let (output, receiver) = mpsc::channel(1);
        tokio::spawn(async move {
            let Some(instance_samples_request::Frame::Open(selection)) = input.message().await.unwrap().unwrap().frame else {
                panic!("Expected Open");
            };
            if !selection.scope.is_empty() {
                let sample = Sample {
                    at: None,
                    sequence: 1,
                    row: support::ClockRow::default().encode_to_vec(),
                };
                let _ = output.send(Ok(InstanceSamplesResponse { samples: vec![sample], frame: None })).await;
            }
            // End the Response Once the Host Half-Closes or Drops the Demand.
            while input.message().await.ok().flatten().is_some() {}
        });
        Box::pin(stream::unfold(receiver, |mut receiver| async { receiver.recv().await.map(|item| (item, receiver)) }))
    });
    remote
}

/// An Interval-Stream Plugin That Answers Scoped Windows Only While Its Unit Is Registered.
async fn windowed(registered: Arc<AtomicBool>, refused: Arc<AtomicUsize>) -> Remote {
    let remote = Remote::start().await;
    let mut catalog = model::Declarations {
        types: Some(support::clock_types()),
        streams: vec![model::StreamDeclaration {
            id: "fixture.probe".into(),
            row: "fixture.ClockRow".into(),
            interval: Some(prost_types::Duration { seconds: 1, nanos: 0 }),
            ..Default::default()
        }],
        ..Default::default()
    };
    catalog.digest = harmos_protocol::schema::declarations_digest(&catalog);
    remote.declarations(catalog);
    remote.samples(move |mut input| {
        let (output, receiver) = mpsc::channel(1);
        let registered = registered.clone();
        let refused = refused.clone();
        tokio::spawn(async move {
            let Some(instance_samples_request::Frame::Open(_)) = input.message().await.unwrap().unwrap().frame else {
                panic!("Expected Open");
            };
            // Answer Each Window Until the Host Half-Closes the Demand.
            while let Some(request) = input.message().await.ok().flatten() {
                if matches!(request.frame, Some(instance_samples_request::Frame::Demand(_))) {
                    output
                        .send(Ok(InstanceSamplesResponse {
                            samples: vec![],
                            frame: Some(instance_samples_response::Frame::Demand(plugin::CollectionDemandResponse {})),
                        }))
                        .await
                        .unwrap();
                    continue;
                }
                let Some(instance_samples_request::Frame::Window(window)) = request.frame else { continue };
                if !registered.load(Ordering::SeqCst) {
                    refused.fetch_add(1, Ordering::SeqCst);
                    let _ = output.send(Err(Status::failed_precondition("Start the Unit Before Requesting Its Samples"))).await;
                    continue;
                }
                let row = support::ClockRow {
                    now: Some(prost_types::Timestamp::default()),
                }
                .encode_to_vec();
                let _ = output.send(Ok(support::answer(window.count, row.repeat(window.count as usize)))).await;
            }
        });
        Box::pin(stream::unfold(receiver, |mut receiver| async { receiver.recv().await.map(|item| (item, receiver)) }))
    });
    remote
}

/// A Grace No Operation Policy Shares, So Its Deadline Identifies the Teardown Timer.
fn settings() -> PlacementSettings {
    PlacementSettings {
        stop_grace: Duration::from_secs(45),
        ..support::settings()
    }
}

fn rows(host: &HostFixture, scope: &str) -> usize {
    host.rows().iter().filter(|row| row.scope.as_deref() == Some(scope)).count()
}

/* === Tests === */

#[tokio::test]
async fn managed_stop_reaps_a_plugin_whose_scoped_drain_outlives_stop_grace() {
    // Bind One Scoped Unit to a Managed Plugin on the Controlled Host Clock.
    let host = HostFixture::new().await;
    let grace = settings().stop_grace;
    let attached = host.runtime.attach_grpc(host.managed_sdk("scoped-publications"), settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    let process = activation.process_id.unwrap();
    let (unit_clock, unit_time) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = host.runtime.bind_grpc(&activation, "unit/slow", unit_clock, &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.scoped_samples"]).await.unwrap();
    unit_time.advance_until(Duration::from_secs(5), || rows(&host, "unit/slow") == 1).await.unwrap();

    // Hold the Next Accepted Scoped Sample So Its Drain Outlives the Grace.
    host.signals.storage_hold.store(true, Ordering::SeqCst);
    let advancing = unit_time.advance_until(Duration::from_secs(5), || rows(&host, "unit/slow") == 2);
    tokio::pin!(advancing);
    tokio::select! {
        result = &mut advancing => panic!("Ingestion Is Still Held: {result:?}"),
        () = host.signals.storage_entered.notified() => {},
    }

    // Stop Spends the Whole Grace on the Drain, Then Stops and Reaps the Child.
    let deadline = host.clock.read().instant + grace;
    let stopping = attached.stop("Story Stop");
    tokio::pin!(stopping);
    tokio::select! {
        result = &mut stopping => panic!("Stop Finished Before Its Drain Deadline: {result:?}"),
        () = host.clock.registered_at(deadline) => {},
    }
    host.clock.advance_by(grace);
    let error = stopping.await.unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { action: "Settle Plugin Publications" }), "Report the Drain Deadline: {error}");
    assert!(!support::running(process), "Reap the Managed Plugin");
    assert!(binding.close().await.is_err(), "Report the Cancelled Scoped Drain");

    // Shutdown Succeeds and the Accepted Sample Is Still Delivered.
    host.signals.storage_release.notify_one();
    advancing.await.unwrap();
    host.runtime.stop().await.unwrap();
    assert_eq!(rows(&host, "unit/slow"), 2);
}

#[tokio::test]
async fn closing_against_a_plugin_that_ignores_half_close_is_bounded_by_stop_grace() {
    // Attach a Plugin Whose Samples Responses Never End.
    let manual = Manual::new();
    let grace = settings().stop_grace;
    let runtime = support::runtime(Some(Clock::with_clock(manual.clone()))).await;
    let mut hung = Hung::start(None).await;
    let attached = runtime.attach_grpc(Placement::Remote(hung.remote.address.clone()), settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "");
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = runtime.bind_grpc(&activation, "unit/hung", unit_clock.clone(), &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.probe"]).await.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "unit/hung");

    // Close Half-Closes the Demand and Bounds the Wait for Its End.
    let deadline = manual.read().instant + grace;
    let closing = tokio::spawn(binding.close());
    assert_eq!(hung.half_closed.recv().await.unwrap(), "unit/hung");
    assert!(manual.timer_at(deadline), "Bound the Close Before Awaiting the Plugin");
    manual.advance_by(grace);
    let error = closing.await.unwrap().unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { action: "Close Scoped Plugin" }), "Name the Bounded Action: {error}");
    assert_eq!(hung.released.recv().await.unwrap(), "unit/hung", "Cancel the Unended Samples Response");
    assert!(activation.is_connected(), "Keep the Attachment Connected");

    // A Dropped Binding Settles Under the Attachment With the Same Bound.
    let dropped = runtime.bind_grpc(&activation, "unit/hung", unit_clock, &CallContext::default()).await.unwrap();
    dropped.start_samples(["fixture.probe"]).await.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "unit/hung");
    let deadline = manual.read().instant + grace;
    drop(dropped);
    assert_eq!(hung.half_closed.recv().await.unwrap(), "unit/hung");
    manual.registered_at(deadline).await;
    manual.advance_by(grace);
    assert_eq!(hung.released.recv().await.unwrap(), "unit/hung");

    // Stopping the Attachment Bounds Its Own Unended Demand the Same Way.
    let deadline = manual.read().instant + grace;
    let stopping = tokio::spawn(async move { attached.stop("Story Complete").await });
    assert_eq!(hung.half_closed.recv().await.unwrap(), "");
    manual.registered_at(deadline).await;
    manual.advance_by(grace);
    let error = stopping.await.unwrap().unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { .. }), "Report the Root Drain Deadline: {error}");
    assert_eq!(hung.released.recv().await.unwrap(), "");
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_flush_waits_for_storage_to_take_a_received_device_sample_within_stop_grace() {
    // The Device Answers the Scope With One Sample, Which Storage Holds.
    let host = HostFixture::new().await;
    let remote = device().await;
    let attached = host.runtime.attach_grpc(Placement::Remote(remote.address.clone()), settings()).await.unwrap();
    let (clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = host.runtime.bind_grpc(&attached.activation().unwrap(), "unit/device", clock, &CallContext::default()).await.unwrap();
    host.signals.storage_hold.store(true, Ordering::SeqCst);
    binding.start_samples(["fixture.probe"]).await.unwrap();
    host.signals.storage_entered.notified().await;

    // Storage That Never Takes the Sample Ends the Flush at Its Grace.
    let grace = settings().stop_grace;
    let deadline = host.clock.read().instant + grace;
    let (flushed, ()) = tokio::join!(binding.flush_samples(), async {
        host.clock.registered_at(deadline).await;
        host.clock.advance_by(grace);
    });
    assert!(matches!(flushed, Err(Error::Deadline { action: "Flush Scoped Samples" })), "Name the Bounded Action: {flushed:?}");

    // The Flush Follows the Sample Into Storage, and an Idle Device Holds No Later One.
    {
        let flushing = binding.flush_samples();
        tokio::pin!(flushing);
        assert!(pending(flushing.as_mut()).await, "Wait While Storage Holds the Sample");
        host.signals.storage_release.notify_one();
        flushing.await.unwrap();
    }
    assert_eq!(rows(&host, "unit/device"), 1);
    binding.flush_samples().await.unwrap();
    binding.close().await.unwrap();
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_running_plugin_that_exits_reports_its_standard_error_tail() {
    // A Managed Process Fronting an In-Process Plugin Writes to Standard Error, Then Exits, Once Running.
    let host = HostFixture::new().await;
    let remote = device().await;
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-managed-stub-fixture"),
        directory: None,
        arguments: vec![
            control.local_addr().unwrap().to_string().into(),
            remote.address.trim_start_matches("http://").into(),
            "crash".into(),
        ],
        environment: Default::default(),
    });
    let (attached, accepted) = tokio::join!(host.runtime.attach_grpc(placement, settings()), control.accept());
    let attached = attached.unwrap();
    let mut status = attached.status();
    drop(accepted.unwrap());
    support::offline(&mut status).await;

    // The Exit Carries Its Status and the Lines the Process Wrote Last, Long After Its Startup Settled.
    let error = attached.stop("Already Exited").await.unwrap_err();
    let Error::Exit { status, diagnostics } = error.as_ref() else { panic!("Report the Exit: {error}") };
    assert_eq!(status.code(), Some(9));
    assert_eq!(
        diagnostics.lines().filter(|line| line.starts_with("crash line")).collect::<Vec<_>>(),
        ["crash line 1", "crash line 2", "crash line 3"]
    );
    assert_eq!(error.diagnostics(), Some(diagnostics.as_str()));
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_crashed_plugin_whose_connection_closes_reports_its_exit_and_standard_error_tail() {
    // The Managed Process Relays Its Plugin Connection, So the Connection Closes as the Process Dies.
    let host = HostFixture::new().await;
    let remote = device().await;
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-managed-stub-fixture"),
        directory: None,
        arguments: vec![
            control.local_addr().unwrap().to_string().into(),
            remote.address.trim_start_matches("http://").into(),
            "relay-crash".into(),
        ],
        environment: Default::default(),
    });
    let (attached, accepted) = tokio::join!(host.runtime.attach_grpc(placement, settings()), control.accept());
    let attached = attached.unwrap();
    let mut status = attached.status();
    drop(accepted.unwrap());
    support::offline(&mut status).await;

    // A Closed Connection Still Reports the Process's Exit Status and Its Last Lines, Not a Bare Disconnect.
    let error = attached.stop("Already Exited").await.unwrap_err();
    let Error::Exit { status, diagnostics } = error.as_ref() else { panic!("Report the Exit: {error}") };
    assert_eq!(status.code(), Some(9));
    assert_eq!(
        diagnostics.lines().filter(|line| line.starts_with("crash line")).collect::<Vec<_>>(),
        ["crash line 1", "crash line 2", "crash line 3"]
    );
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_managed_plugin_that_outlives_its_stop_grace_is_ended_and_the_stop_succeeds() {
    // A Managed Process Fronting an In-Process Plugin Never Answers Stop and Never Exits on Its Own.
    let host = HostFixture::new().await;
    let grace = settings().stop_grace;
    let remote = device().await;
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-managed-stub-fixture"),
        directory: None,
        arguments: vec![control.local_addr().unwrap().to_string().into(), remote.address.trim_start_matches("http://").into()],
        environment: Default::default(),
    });
    let (attached, accepted) = tokio::join!(host.runtime.attach_grpc(placement, settings()), control.accept());
    let attached = attached.unwrap();
    let _control = accepted.unwrap();
    let process = attached.activation().unwrap().process_id.unwrap();
    let received = remote.hold_stop();

    // Stop and the Exit Share One Grace; the Process Outlives It.
    let started = host.clock.read().instant;
    let stopping = attached.stop("Story Stop");
    tokio::pin!(stopping);
    tokio::select! {
        biased;
        result = &mut stopping => panic!("Stop Finished Before Telling the Plugin to Stop: {result:?}"),
        received = received => received.unwrap(),
    }
    host.clock.registered_at(started + grace).await;
    assert!(support::running(process), "Keep the Process Until Its Stop Deadline");

    // The Host Then Ends and Reaps the Process, Which Completes the Stop Rather Than Failing It.
    host.clock.advance_by(grace);
    stopping.await.unwrap();
    assert!(!support::running(process), "End and Reap the Lingering Process");
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn plugin_exit_settles_its_live_binding_before_reporting() {
    // A Managed Process Fronts an In-Process Plugin, So Its Exit Leaves the Connection Open.
    let host = HostFixture::new().await;
    let grace = settings().stop_grace;
    let remote = device().await;
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-managed-stub-fixture"),
        directory: None,
        arguments: vec![control.local_addr().unwrap().to_string().into(), remote.address.trim_start_matches("http://").into()],
        environment: Default::default(),
    });
    let (attached, accepted) = tokio::join!(host.runtime.attach_grpc(placement, settings()), control.accept());
    let attached = attached.unwrap();
    let (control, _) = accepted.unwrap();
    let activation = attached.activation().unwrap();
    let process = activation.process_id.unwrap();
    let mut status = attached.status();

    // Hold the Scoped Sample's Ingestion, Then End the Managed Process.
    host.signals.storage_hold.store(true, Ordering::SeqCst);
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = host.runtime.bind_grpc(&activation, "unit/exit", unit_clock, &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.probe"]).await.unwrap();
    host.signals.storage_entered.notified().await;
    let deadline = host.clock.read().instant + grace;
    drop(control);

    // The Attachment Reports the Exit Only After Its Binding Settled the Accepted Sample.
    let offline = support::offline(&mut status);
    tokio::pin!(offline);
    tokio::select! {
        () = &mut offline => panic!("Report Exit Only After the Binding Settles"),
        () = host.clock.registered_at(deadline) => {},
    }
    let closing = binding.close();
    tokio::pin!(closing);
    assert!(pending(closing.as_mut()).await, "Hold Scoped Settlement on Accepted Ingestion");
    host.signals.storage_release.notify_one();
    offline.await;
    assert!(matches!(closing.await.unwrap_err().as_ref(), Error::Transport(_)), "Report the Lost Connection");
    assert_eq!(rows(&host, "unit/exit"), 1, "Deliver Exactly the Accepted Scoped Sample");
    assert!(matches!(attached.stop("Already Exited").await.unwrap_err().as_ref(), Error::Exit { .. }));
    assert!(!support::running(process), "Reap the Exited Process");
    assert!(
        host.runtime
            .bind_grpc(&activation, "unit/late", Clock::virtual_at(SystemTime::UNIX_EPOCH).0, &CallContext::default())
            .await
            .is_err()
    );
    host.runtime.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bind_reaching_the_lock_after_attachment_stop_is_refused() {
    // Park a Bind Before It Takes the Attachment's Bindings Lock.
    let host = HostFixture::new().await;
    let sdk = host.sdk("caller").await;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), support::settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    let (entered, entering) = oneshot::channel();
    let (release, parked) = sync::mpsc::channel();

    // Stop the Attachment Completely While the Bind Is Parked.
    let stopping = tokio::spawn(async move {
        entering.await.unwrap();
        let result = attached.stop("Story Stop").await;
        release.send(()).unwrap();
        result
    });
    let racing = Racing {
        name: "unit/racing",
        entered,
        release: parked,
    };
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let bound = host.runtime.bind_grpc(&activation, racing, unit_clock, &CallContext::default()).await;
    stopping.await.unwrap().unwrap();
    let error = bound.err().expect("Refuse a Binding After Its Attachment Stopped");
    assert!(matches!(error, Error::Invalid(_)), "Refuse as Invalid: {error}");
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn runtime_shutdown_settles_a_live_binding_and_reaps_its_plugin() {
    // Leave One Scoped Binding Open on a Managed Plugin.
    let host = HostFixture::new().await;
    let attached = host.runtime.attach_grpc(host.managed_sdk("scoped-publications"), support::settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    let process = activation.process_id.unwrap();
    let (unit_clock, unit_time) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = host.runtime.bind_grpc(&activation, "unit/shutdown", unit_clock.clone(), &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.scoped_samples"]).await.unwrap();
    unit_time.advance_until(Duration::from_secs(5), || rows(&host, "unit/shutdown") == 1).await.unwrap();

    // Shutdown Settles the Binding, Stops the Plugin and Reaps Its Process.
    host.runtime.stop().await.unwrap();
    assert!(!support::running(process), "Reap the Managed Plugin");
    binding.close().await.unwrap();
    attached.stop("Already Stopped").await.unwrap();
    assert_eq!(rows(&host, "unit/shutdown"), 1, "Keep Exactly the Accepted Scoped Row");
    assert!(host.runtime.bind_grpc(&activation, "unit/late", unit_clock, &CallContext::default()).await.is_err());
}

#[tokio::test]
async fn managed_disconnect_settles_its_binding_and_kills_the_process() {
    // A Live Managed Process Whose Plugin Connection the Story Can Cut.
    let host = HostFixture::new().await;
    let remote = device().await;
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-managed-stub-fixture"),
        directory: None,
        arguments: vec![control.local_addr().unwrap().to_string().into(), remote.address.trim_start_matches("http://").into()],
        environment: Default::default(),
    });
    let (attached, accepted) = tokio::join!(host.runtime.attach_grpc(placement, support::settings()), control.accept());
    let attached = attached.unwrap();
    let _control = accepted.unwrap();
    let activation = attached.activation().unwrap();
    let process = activation.process_id.unwrap();
    let mut status = attached.status();
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = host.runtime.bind_grpc(&activation, "unit/cut", unit_clock, &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.probe"]).await.unwrap();
    while rows(&host, "unit/cut") == 0 {
        host.signals.storage_ingested.notified().await;
    }

    // Losing the Connection Settles the Binding, Gives the Still-Running Process Its Stop Grace to Exit, Then Kills and Reaps It.
    let grace = support::settings().stop_grace;
    let deadline = host.clock.read().instant + grace;
    remote.drop_connection(100).await;
    host.clock.registered_at(deadline).await;
    assert!(support::running(process), "Keep the Process Until the Settlement's Grace Ends");
    host.clock.advance_by(grace);
    support::offline(&mut status).await;
    assert!(matches!(binding.close().await.unwrap_err().as_ref(), Error::Transport(_)), "Report the Lost Connection");
    let stopped = attached.stop("Already Disconnected").await.unwrap_err();
    assert!(matches!(stopped.as_ref(), Error::Disconnected), "Report the Disconnect: {stopped:?}");
    assert!(!support::running(process), "Kill and Reap the Disconnected Process");
    assert_eq!(rows(&host, "unit/cut"), 1);
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn binding_during_reconnect_waits_for_the_next_activation() {
    // Serve One Scoped Row Before the Remote Connection Drops.
    let host = HostFixture::new().await;
    let remote = device().await;
    let attached = host.runtime.attach_grpc(Placement::Remote(remote.address.clone()), support::settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    let mut status = attached.status();
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let live = host.runtime.bind_grpc(&activation, "unit/live", unit_clock.clone(), &CallContext::default()).await.unwrap();
    live.start_samples(["fixture.probe"]).await.unwrap();
    while rows(&host, "unit/live") == 0 {
        host.signals.storage_ingested.notified().await;
    }

    // While Reconnecting, the Old Activation Refuses Binds and Its Binding Has Settled.
    remote.drop_connection(200).await;
    support::offline(&mut status).await;
    assert!(matches!(live.close().await.unwrap_err().as_ref(), Error::Transport(_)), "Report the Lost Connection");
    let refused = host.runtime.bind_grpc(&activation, "unit/next", unit_clock.clone(), &CallContext::default()).await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "Refuse Binds on a Disconnected Activation");

    // The Next Activation Admits the Same Streams and Serves the Scope.
    host.clock.advance_next().await;
    let next = support::activation(&mut status, 2).await;
    let bound = host.runtime.bind_grpc(&next, "unit/next", unit_clock, &CallContext::default()).await.unwrap();
    bound.start_samples(["fixture.probe"]).await.unwrap();
    while rows(&host, "unit/next") == 0 {
        host.signals.storage_ingested.notified().await;
    }
    bound.close().await.unwrap();
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
    assert_eq!((rows(&host, "unit/live"), rows(&host, "unit/next")), (1, 1));
}

#[tokio::test]
async fn a_virtual_runtime_clock_reaches_teardown_deadlines_against_a_plugin_ignoring_half_close() {
    // Attach on a Virtual Runtime Clock; the Root Demand's First Window Lies Beyond Every Deadline.
    let grace = settings().stop_grace;
    let (clock, time) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let runtime = support::runtime(Some(clock)).await;
    let mut hung = Hung::start(Some(prost_types::Duration { seconds: 3600, nanos: 0 })).await;
    let attached = runtime.attach_grpc(Placement::Remote(hung.remote.address.clone()), settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "");
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = runtime.bind_grpc(&activation, "unit/virtual", unit_clock, &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.probe"]).await.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "unit/virtual");

    // Closing Parks While It Waits on the Plugin, So Advancing the Grace Expires the Drain.
    let closing = tokio::spawn(binding.close());
    assert_eq!(hung.half_closed.recv().await.unwrap(), "unit/virtual");
    time.advance_by(grace).await;
    let error = closing.await.unwrap().unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { action: "Close Scoped Plugin" }), "Name the Bounded Action: {error}");
    assert_eq!(hung.released.recv().await.unwrap(), "unit/virtual");

    // Detach Expires the Root Drain Without Stopping the Unowned Process.
    let stopping = tokio::spawn(async move { attached.stop("Story Complete").await });
    assert_eq!(hung.half_closed.recv().await.unwrap(), "");
    time.advance_by(grace).await;
    let error = stopping.await.unwrap().unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { action: "Settle Plugin Publications" }), "Report the Root Drain Deadline: {error}");
    assert_eq!(hung.remote.stops(), 0);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_bind_registered_before_attachment_stop_is_settled_by_the_stop() {
    // Register a Binding Under the Attachment's Lock and Hold Its Samples Start.
    let host = HostFixture::new().await;
    let remote = device().await;
    let attached = host.runtime.attach_grpc(Placement::Remote(remote.address.clone()), settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    let (entered, abandoned) = remote.hold_samples();
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = host.runtime.bind_grpc(&activation, "unit/preparing", unit_clock, &CallContext::default()).await.unwrap();
    let (stopped, started) = {
        let starting = binding.start_samples(["fixture.probe"]);
        tokio::pin!(starting);
        tokio::select! {
            result = &mut starting => panic!("Samples Started Before Their Response: {result:?}"),
            entered = entered => entered.unwrap(),
        }

        // Stop Takes the Lock Next, Owns the Registered Binding and Settles It.
        tokio::join!(attached.stop("Story Stop"), starting)
    };
    stopped.unwrap();
    let error = started.expect_err("Refuse Samples Its Attachment Settled");
    assert!(matches!(error, Error::Invalid(_)), "Refuse as Invalid: {error}");
    binding.close().await.unwrap();
    abandoned.await.unwrap();
    assert_eq!(remote.stops(), 0);
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_drain_that_spends_the_grace_still_tells_the_managed_plugin_to_stop_before_the_kill() {
    // A Managed Process Fronts a Plugin Whose Root Samples Response Never Ends.
    let manual = Manual::new();
    let grace = settings().stop_grace;
    let runtime = support::runtime(Some(Clock::with_clock(manual.clone()))).await;
    let mut hung = Hung::start(None).await;
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-managed-stub-fixture"),
        directory: None,
        arguments: vec![control.local_addr().unwrap().to_string().into(), hung.remote.address.trim_start_matches("http://").into()],
        environment: Default::default(),
    });
    let (attached, accepted) = tokio::join!(runtime.attach_grpc(placement, settings()), control.accept());
    let attached = attached.unwrap();
    let _control = accepted.unwrap();
    let process = attached.activation().unwrap().process_id.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "");
    let received = hung.remote.hold_stop();

    // Settlement Spends the Whole Grace on the Unended Root Demand.
    let settled = manual.read().instant + grace;
    let stopping = attached.stop("Story Stop");
    tokio::pin!(stopping);
    tokio::select! {
        result = &mut stopping => panic!("Stop Finished Before Its Drain Deadline: {result:?}"),
        () = manual.registered_at(settled) => {},
    }
    manual.advance_by(grace);

    // The Plugin Is Told to Stop, and Stop With the Exit Wait Get a Fresh Grace Before the Kill.
    tokio::select! {
        biased;
        result = &mut stopping => panic!("Killed Without Telling the Plugin to Stop: {result:?}"),
        received = received => received.unwrap(),
    }
    assert!(manual.timer_at(settled + grace), "Bound Stop and the Exit by a Fresh Grace");
    assert!(support::running(process), "Keep the Process Until Its Stop Deadline");
    manual.advance_by(grace);
    let error = stopping.await.unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { action: "Settle Plugin Publications" }), "Report the Drain Deadline First: {error}");
    assert!(!support::running(process), "Kill and Reap the Managed Plugin");
    assert_eq!(hung.remote.stops(), 1);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_remote_cleanup_that_misses_its_deadline_still_reconnects_cleanly() {
    // Hold a Scoped Sample's Ingestion on a Remote Attachment.
    let host = HostFixture::new().await;
    let grace = settings().stop_grace;
    let remote = device().await;
    let attached = host.runtime.attach_grpc(Placement::Remote(remote.address.clone()), settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    let mut status = attached.status();
    host.signals.storage_hold.store(true, Ordering::SeqCst);
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let old = host.runtime.bind_grpc(&activation, "unit/old", unit_clock.clone(), &CallContext::default()).await.unwrap();
    old.start_samples(["fixture.probe"]).await.unwrap();
    host.signals.storage_entered.notified().await;

    // Losing the Connection Starts a Cleanup Whose Drain Misses the Deadline.
    let deadline = host.clock.read().instant + grace;
    remote.drop_connection(200).await;
    host.clock.registered_at(deadline).await;
    host.clock.advance_by(grace);
    let error = old.close().await.unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { action: "Close Scoped Plugin" }), "Report the Missed Drain: {error}");
    support::offline(&mut status).await;
    let failure = status.borrow().failure.clone().expect("Report the Missed Cleanup");
    assert!(matches!(failure.as_ref(), Error::Deadline { action: "Settle Plugin Publications" }), "Name the Cleanup: {failure}");

    // The Next Activation Admits Its Own Leases and Serves a New Scope.
    host.clock.advance_next().await;
    let next = support::activation(&mut status, 2).await;
    let bound = host.runtime.bind_grpc(&next, "unit/next", unit_clock.clone(), &CallContext::default()).await.unwrap();
    bound.start_samples(["fixture.probe"]).await.unwrap();
    assert!(
        host.runtime.bind_grpc(&activation, "unit/late", unit_clock, &CallContext::default()).await.is_err(),
        "Refuse the Old Activation"
    );

    // Late Ingestion Under the Old Leases Lands Without Disturbing the Next Activation.
    host.signals.storage_release.notify_one();
    while rows(&host, "unit/next") == 0 {
        host.signals.storage_ingested.notified().await;
    }
    assert_eq!(rows(&host, "unit/old"), 1, "Deliver the Sample Accepted Before the Deadline");
    assert!(next.is_connected(), "Keep the Next Activation Connected");
    bound.close().await.unwrap();
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
    assert_eq!(rows(&host, "unit/next"), 1);
}

#[tokio::test]
async fn sample_demand_runs_only_between_start_and_stop_while_calls_stay_bound() {
    // A Plugin That Refuses Windows for a Unit It Has Not Registered.
    let host = HostFixture::new().await;
    let registered = Arc::new(AtomicBool::new(false));
    let refused = Arc::new(AtomicUsize::new(0));
    let remote = windowed(registered.clone(), refused.clone()).await;
    let attached = host.runtime.attach_grpc(Placement::Remote(remote.address.clone()), settings()).await.unwrap();
    let activation = attached.activation().unwrap();
    let (unit_clock, unit_time) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = host.runtime.bind_grpc(&activation, "unit/window", unit_clock, &CallContext::default()).await.unwrap();

    // Unit Time Passes Before the Plugin Registers the Unit, and No Window Reaches It.
    unit_time.advance_by(Duration::from_secs(3)).await;
    assert_eq!(refused.load(Ordering::SeqCst), 0, "Grant No Window Before Samples Start");

    // Demand Starts After Registration and Grants Windows on the Unit Clock.
    registered.store(true, Ordering::SeqCst);
    binding.start_samples(["fixture.probe"]).await.unwrap();
    unit_time.advance_until(Duration::from_secs(5), || rows(&host, "unit/window") == 2).await.unwrap();

    // Demand Stops Before the Plugin's Cleanup Ends the Unit; Later Unit Time Grants Nothing.
    binding.stop_samples().await.unwrap();
    registered.store(false, Ordering::SeqCst);
    unit_time.advance_by(Duration::from_secs(3)).await;
    assert_eq!(refused.load(Ordering::SeqCst), 0, "Grant No Window After Samples Stop");

    // The Binding Still Holds Its Scope, and the Run Closes Clean.
    assert!(
        host.runtime
            .bind_grpc(&activation, "unit/window", Clock::virtual_at(SystemTime::UNIX_EPOCH).0, &CallContext::default())
            .await
            .is_err()
    );
    binding.close().await.unwrap();
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
    assert_eq!(rows(&host, "unit/window"), 2, "Commit Every Sample Accepted Inside the Window");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_killed_host_takes_its_managed_plugin_with_it() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use tokio::io::{AsyncBufReadExt, BufReader};

    // Start a Separate Host Process That Attaches a Managed Plugin.
    let evidence = tempfile::tempdir().unwrap();
    let cleaned = evidence.path().join("cleanup");
    let mut parent = tokio::process::Command::new(support::binary("harmos-managed-parent-fixture"))
        .arg(support::binary("harmos-sdk-host-fixture"))
        .arg(&cleaned)
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(parent.stdout.take().unwrap()).lines();
    let plugin = loop {
        let line = lines.next_line().await.unwrap().expect("Host Reports Its Plugin");
        if let Some(process) = line.strip_prefix("plugin pid ") {
            break process.parse::<libc::pid_t>().unwrap();
        }
    };

    // Watch the Plugin by Process Identifier, Then Kill Its Host.
    // SAFETY: pidfd_open Returns a New Descriptor That This Story Owns.
    #[allow(unsafe_code)]
    let descriptor = unsafe { libc::syscall(libc::SYS_pidfd_open, plugin, 0) };
    assert!(descriptor >= 0, "Open the Plugin's Process Descriptor");
    // SAFETY: The Descriptor Was Just Opened and Is Owned Exactly Once.
    #[allow(unsafe_code)]
    let descriptor = unsafe { OwnedFd::from_raw_fd(descriptor as i32) };
    let exited = tokio::task::spawn_blocking(move || {
        let mut watched = libc::pollfd {
            fd: descriptor.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: One Valid Entry Is Polled Until the Process Exits.
        #[allow(unsafe_code)]
        // The Test Runner Bounds a Regression That Never Exits.
        let ready = unsafe { libc::poll(&mut watched, 1, -1) };
        (ready, watched.revents)
    });
    parent.kill().await.unwrap();

    // The Plugin Ends by Its Parent-Death Signal, Without a Stop Request.
    let (ready, events) = exited.await.unwrap();
    assert_eq!((ready, events & libc::POLLIN), (1, libc::POLLIN), "Observe the Plugin's Exit by Its Process Identifier");
    assert!(!cleaned.exists(), "End the Plugin Without Running Its Stop Hooks");
}

#[tokio::test]
async fn a_close_after_an_abandoned_stop_keeps_the_stop_deadline() {
    // A Scope Samples a Plugin That Never Ends Its Samples Response, on a Virtual Runtime Clock.
    let grace = settings().stop_grace;
    let (clock, time) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let runtime = support::runtime(Some(clock.clone())).await;
    let mut hung = Hung::start(Some(prost_types::Duration { seconds: 3600, nanos: 0 })).await;
    let attached = runtime.attach_grpc(Placement::Remote(hung.remote.address.clone()), settings()).await.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "");
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = runtime.bind_grpc(&attached.activation().unwrap(), "unit/abandoned", unit_clock, &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.probe"]).await.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "unit/abandoned");

    // The Caller Gives Up on a Stop the Plugin Never Lets Finish.
    let stopped_at = clock.now();
    {
        let stopping = binding.stop_samples();
        tokio::pin!(stopping);
        tokio::select! {
            result = &mut stopping => panic!("Stop Finished Before Its Drain: {result:?}"),
            scope = hung.half_closed.recv() => assert_eq!(scope.unwrap(), "unit/abandoned"),
        }
    }

    // Close Settles by the Stop's Own Deadline: One Grace, Not Two.
    let closing = tokio::spawn(binding.close());
    time.advance_until(grace, || closing.is_finished()).await.unwrap();
    assert_eq!(clock.now(), stopped_at + grace, "Close Within the Abandoned Stop's Grace");
    let error = closing.await.unwrap().unwrap_err();
    assert!(matches!(error.as_ref(), Error::Deadline { .. }), "Report the Spent Grace: {error}");

    // The Root Demand Expires the Same Way.
    let stopping = tokio::spawn(async move { attached.stop("Story Complete").await });
    assert_eq!(hung.half_closed.recv().await.unwrap(), "");
    time.advance_by(grace).await;
    stopping.await.unwrap().unwrap_err();
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn sample_requests_during_settlement_are_refused_at_once() {
    // An Attachment Stop Settles a Live Binding Against a Plugin That Never Ends Its Response.
    let grace = settings().stop_grace;
    let (clock, time) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let runtime = support::runtime(Some(clock.clone())).await;
    let mut hung = Hung::start(Some(prost_types::Duration { seconds: 3600, nanos: 0 })).await;
    let attached = runtime.attach_grpc(Placement::Remote(hung.remote.address.clone()), settings()).await.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "");
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding = runtime.bind_grpc(&attached.activation().unwrap(), "unit/settling", unit_clock, &CallContext::default()).await.unwrap();
    binding.start_samples(["fixture.probe"]).await.unwrap();
    assert_eq!(hung.opened.recv().await.unwrap(), "unit/settling");
    let stopping = tokio::spawn(async move { attached.stop("Story Complete").await });
    let mut drained = BTreeSet::new();
    while drained.len() < 2 {
        drained.insert(hung.half_closed.recv().await.unwrap());
    }

    // Start and Stop Answer While Settlement Waits on the Plugin, Without Time Passing.
    let started = clock.now();
    binding.start_samples(["fixture.probe"]).await.unwrap_err();
    binding.stop_samples().await.unwrap_err();
    assert_eq!(clock.now(), started, "Refuse Without Waiting for the Grace");
    time.advance_by(grace).await;
    stopping.await.unwrap().unwrap_err();
    binding.close().await.unwrap_err();
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_withdrawn_start_opens_no_demand() {
    // Withhold the Scope's Samples Response, Then Withdraw the Start Waiting on It.
    let host = HostFixture::new().await;
    let remote = device().await;
    let attached = host.runtime.attach_grpc(Placement::Remote(remote.address.clone()), settings()).await.unwrap();
    let (entered, abandoned) = remote.hold_samples();
    let (unit_clock, _) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let binding =
        host.runtime.bind_grpc(&attached.activation().unwrap(), "unit/withdrawn", unit_clock, &CallContext::default()).await.unwrap();
    {
        let starting = binding.start_samples(["fixture.probe"]);
        tokio::pin!(starting);
        tokio::select! {
            result = &mut starting => panic!("Samples Started Before Their Response: {result:?}"),
            entered = entered => entered.unwrap(),
        }
    }

    // The Withheld Open Is Abandoned, and a New Start Finds No Open Demand.
    abandoned.await.unwrap();
    binding.start_samples(["fixture.probe"]).await.unwrap();
    binding.close().await.unwrap();
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}
