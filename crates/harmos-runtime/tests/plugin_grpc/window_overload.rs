/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Interval Lag Recovery and Publication Failures

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    fmt::{self, Write},
    num::{NonZeroU32, NonZeroUsize},
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, SystemTime},
};

// Third Party Imports
use futures_util::StreamExt;
use tokio::sync::Notify;
use tracing_subscriber::layer::SubscriberExt;

// Local Imports
use super::{invoke_support::HostFixture, support};
use harmos_runtime::operations::CallContext;
use harmos_runtime::{
    clock::{Clock, Source},
    plugin::grpc::{Attached, Error, IntervalLag, ObserverReport, Placement, PlacementSettings, TrailingGap},
    streams::{self, Item},
};

/* === Constants === */

const SECOND: i64 = 1_000_000_000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Notifies When a Warning Is Recorded on the Story's Thread, Such as a Demand Ending With a Failure.
struct Warned(Arc<Notify>);

/// Records the Level and Fields of Each Observer Report on the Story's Thread.
struct Reports(Arc<Mutex<Vec<(tracing::Level, String)>>>);

/// An Event's Fields Other Than Its Message, Each as ` name=value`.
struct Fields(String);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Warned {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if *event.metadata().level() == tracing::Level::WARN {
            self.0.notify_one();
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Reports {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "harmos::observer" {
            let mut fields = Fields(String::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push((*event.metadata().level(), fields.0));
        }
    }
}

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
        if field.name() != "message" {
            write!(self.0, " {}={value:?}", field.name()).unwrap();
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn windows(length: Duration) -> PlacementSettings {
    PlacementSettings {
        interval_window: length,
        ..support::settings()
    }
}

/// Wait Until Storage Holds at Least `count` Samples of `stream`.
async fn stored(host: &HostFixture, stream: &str, count: usize) {
    loop {
        let ingested = host.signals.storage_ingested.notified();
        tokio::pin!(ingested);
        ingested.as_mut().enable();
        if host.samples_of(stream).len() >= count {
            return;
        }
        ingested.await;
    }
}

/// The Failure the Attachment Reports for One of Its Unscoped Demands.
async fn failure(attached: &Attached) -> Arc<Error> {
    let mut status = attached.status();
    let status = status.wait_for(|status| status.failure.is_some()).await.unwrap();
    status.failure.clone().unwrap()
}

/* === Tests === */

#[tokio::test]
async fn lag_recovery() {
    // One-Second Samples in Four-Second Windows; Fail on the Second Consecutive Lagging Wake.
    let host = HostFixture::new().await;
    *host.signals.publications.lock().unwrap() = Some(Vec::new());
    let sdk = host.sdk("interval").await;
    let settings = PlacementSettings {
        interval_lag: IntervalLag::new(NonZeroU32::new(2).unwrap(), NonZeroU32::new(2).unwrap()),
        ..windows(Duration::from_secs(4))
    };
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), settings).await.unwrap();
    let reading = host.clock.read();
    let origin = reading.instant;
    let origin_nanos = reading.date.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos() as i64;
    let mut watching = host.watch("fixture.interval");
    host.clock.registered_at(origin + Duration::from_secs(4)).await;

    // Eight Seconds Past the Window End Is Within the Limit: One Window Takes the Whole Backlog.
    host.clock.advance_by(Duration::from_secs(12));
    stored(&host, "fixture.interval", 12).await;
    let counts = host.batches_of("fixture.interval").into_iter().map(|(_, count, _)| count).collect::<Vec<_>>();
    assert_eq!(counts, [12], "Keep Every Sample of a Backlog Within the Limit");
    assert!(matches!(watching.next().await, Some(Item::Row(_))));

    // Each Isolated Late Wake Skips Thirteen Ticks; a Timely Window Resets the Consecutive Count.
    for (end, resumed, total) in [(16, 28, 15), (32, 44, 18)] {
        host.clock.registered_at(origin + Duration::from_secs(end)).await;
        host.clock.advance_by(Duration::from_secs(13));
        host.clock.registered_at(origin + Duration::from_secs(resumed)).await;
        host.clock.advance_by(Duration::from_secs(3));
        stored(&host, "fixture.interval", total).await;
        assert!(matches!(watching.next().await, Some(Item::Gap { missed: 13 })));
        assert!(matches!(watching.next().await, Some(Item::Row(_))));
        assert!(attached.status().borrow().failure.is_none());
    }
    assert_eq!(
        host.batches_of("fixture.interval").into_iter().map(|(start, count, _)| (start, count)).collect::<Vec<_>>(),
        [(origin_nanos + SECOND, 12), (origin_nanos + 26 * SECOND, 3), (origin_nanos + 42 * SECOND, 3)]
    );
    assert_eq!(
        host.signals.publications.lock().unwrap().as_ref().unwrap().iter().map(|(_, row)| row.missed()).collect::<Vec<_>>(),
        [0, 13, 13],
        "Storage Receives the Same Gap Extent as Live Watchers"
    );
    assert!(host.signals.incomplete.lock().unwrap().is_empty());
    {
        let gaps = host.signals.gaps.lock().unwrap();
        assert_eq!(gaps.len(), 2);
        for ((definition, gap), ticks) in gaps.iter().zip([13..26, 29..42]) {
            assert_eq!(definition.id(), "fixture.interval");
            let start = reading.date + Duration::from_secs(ticks.start);
            let end = reading.date + Duration::from_secs(ticks.end);
            assert_eq!(gap.time, start..end);
            assert_eq!(gap.missed, ticks.end - ticks.start);
        }
    }
    drop(watching);
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn persistent_lag() {
    // Consecutive Late Wakes, With No Timely Window Between Them, Exhaust the Configured Policy.
    let host = HostFixture::new().await;
    let sdk = host.sdk("interval").await;
    let settings = PlacementSettings {
        interval_lag: IntervalLag::new(NonZeroU32::new(2).unwrap(), NonZeroU32::new(2).unwrap()),
        ..windows(Duration::from_secs(4))
    };
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), settings).await.unwrap();
    let origin = host.clock.read().instant;
    let watching = host.watch("fixture.interval");
    host.clock.registered_at(origin + Duration::from_secs(4)).await;
    host.clock.advance_by(Duration::from_secs(13));
    host.clock.registered_at(origin + Duration::from_secs(16)).await;
    assert!(attached.status().borrow().failure.is_none());
    host.clock.advance_by(Duration::from_secs(12));
    let failure = failure(&attached).await;
    assert!(matches!(
        failure.as_ref(),
        Error::Lagging { stream, lag, limit, consecutive_windows: 2 }
            if stream == "fixture.interval" && *lag == Duration::from_secs(9) && *limit == Duration::from_secs(8)
    ));
    let message = failure.to_string();
    assert!(message.contains("fixture.interval") && message.contains("9s") && message.contains("lower the stream's declared rate"));
    assert!(message.contains("start the scope's samples again"));
    assert!(host.batches_of("fixture.interval").is_empty());
    assert!(attached.activation().is_some());
    drop(watching);
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_full_publication_pool_fails_the_demand_with_its_stream_and_limits() {
    // One Seventy-Two-Second Window Holds 72 One-Mebibyte Samples, More Than the Shared Pool Retains.
    let host = HostFixture::new().await;
    let sdk = host.sdk("bulky").await;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), windows(Duration::from_secs(72))).await.unwrap();
    let origin = host.clock.read().instant;
    let watching = host.watch("fixture.bulky");
    host.clock.registered_at(origin + Duration::from_secs(72)).await;

    // Storage Drains Nothing While the Window Is Admitted, So Every Admitted Row Stays in the Pool.
    host.clock.advance_by(Duration::from_secs(72));

    // The Owner Reads Which Stream Filled the Pool and Its Limits; Other Streams Would Keep Publishing.
    let failure = failure(&attached).await;
    assert!(
        matches!(failure.as_ref(), Error::PoolFull { stream, .. } if stream == "fixture.bulky"),
        "Fail the Demand That Filled the Pool: {failure}"
    );
    assert!(attached.activation().is_some(), "Keep the Plugin Attached While One Stream Fails");
    drop(watching);
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_window_the_empty_pool_cannot_hold_is_refused_before_sampling() {
    // Ten-Second Windows of One-Microsecond Readings Need Eighty Megabytes Even at Their Smallest.
    let host = HostFixture::new().await;
    let sdk = host.sdk("dense").await;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), windows(Duration::from_secs(10))).await.unwrap();
    let origin = host.clock.read().instant;
    let watching = host.watch("fixture.dense");
    host.clock.registered_at(origin + Duration::from_secs(10)).await;
    host.clock.advance_by(Duration::from_secs(10));

    // The Host Refuses the Grant Itself: the Plugin Samples Nothing and Storage Holds Nothing.
    let failure = failure(&attached).await;
    assert!(
        matches!(failure.as_ref(), Error::WindowExceedsPool { stream, samples, .. } if stream == "fixture.dense" && *samples == 10_000_000),
        "Refuse a Window Larger Than the Pool: {failure}"
    );
    assert!(host.batches_of("fixture.dense").is_empty(), "Sample Nothing for a Refused Window");
    drop(watching);
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_window_the_plugin_fails_names_its_stream_and_the_plugins_status() {
    // One-Second Samples in Four-Second Windows Whose Observer Always Fails.
    let host = HostFixture::new().await;
    let sdk = host.sdk("failing").await;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), windows(Duration::from_secs(4))).await.unwrap();
    let origin = host.clock.read().instant;
    let watching = host.watch("fixture.failing");
    host.clock.registered_at(origin + Duration::from_secs(4)).await;
    host.clock.advance_by(Duration::from_secs(4));

    // The Owner Reads Which Stream Failed and the Plugin's Own Status and Message; the Plugin Stays Attached.
    let failure = failure(&attached).await;
    assert!(
        matches!(
            failure.as_ref(),
            Error::WindowFailed { stream, status: tonic::Code::Internal, message } if stream == "fixture.failing" && message == "Sensor Offline"
        ),
        "Carry the Failed Window's Stream and the Plugin's Status: {failure:?}"
    );
    assert!(attached.activation().is_some(), "Keep the Plugin Attached While One Stream Fails");
    drop(watching);
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_scope_reads_the_plugins_failed_window_from_stop_samples_and_close() {
    // Observe This Current-Thread Story's Warnings; the Unobserved Dispatcher Keeps Parallel Callsites Enabled.
    let warned = Arc::new(Notify::new());
    let _unobserved = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _observed = tracing::subscriber::set_default(tracing_subscriber::registry().with(Warned(warned.clone())));

    // A Scope Samples a Stream Whose Observer Always Fails; Nothing Watches It, So Only the Scope Samples.
    let host = HostFixture::new().await;
    let sdk = host.sdk("failing").await;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), windows(Duration::from_secs(4))).await.unwrap();
    let unit_time = support::Manual::new();
    let unit = host
        .runtime
        .bind_grpc(&attached.activation().unwrap(), "unit/failing", Clock::with_clock(unit_time.clone()), &CallContext::default())
        .await
        .unwrap();
    let failed = |error: &Error| {
        matches!(
            error,
            Error::WindowFailed { stream, status: tonic::Code::Internal, message } if stream == "fixture.failing" && message == "Sensor Offline"
        )
    };

    // The Failed Window Ends the Scope's Demand, and Stopping Its Samples Returns the Failure.
    unit.start_samples(["fixture.failing"]).await.unwrap();
    unit_time.registered_at(unit_time.read().instant + Duration::from_secs(4)).await;
    unit_time.advance_by(Duration::from_secs(4));
    warned.notified().await;
    let stopped = unit.stop_samples().await.unwrap_err();
    assert!(failed(&stopped), "Return the Failed Window From stop_samples(): {stopped:?}");

    // Started Again, the Next Failure Comes Back From close().
    unit.start_samples(["fixture.failing"]).await.unwrap();
    unit_time.registered_at(unit_time.read().instant + Duration::from_secs(4)).await;
    unit_time.advance_by(Duration::from_secs(4));
    warned.notified().await;
    let closed = unit.close().await.unwrap_err();
    assert!(failed(&closed), "Return the Failed Window From close(): {closed:?}");
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn failed_samples_stay_a_hole_reported_once_and_the_scope_closes() {
    // Record This Current-Thread Story's Observer Reports; the Unobserved Dispatcher Keeps Parallel Callsites Enabled.
    let reports = Arc::new(Mutex::new(Vec::new()));
    let _unobserved = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _observed = tracing::subscriber::set_default(tracing_subscriber::registry().with(Reports(reports.clone())));

    // A Scope Grants One Window of Five One-Second Samples Whose Second and Third Fail.
    let host = HostFixture::new().await;
    let sdk = host.sdk("flaky").await;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), windows(Duration::from_secs(5))).await.unwrap();
    let unit_time = support::Manual::new();
    let mut unit = host
        .runtime
        .bind_grpc(&attached.activation().unwrap(), "unit/flaky", Clock::with_clock(unit_time.clone()), &CallContext::default())
        .await
        .unwrap();
    let mut observed = unit.observer_reports().unwrap();
    let origin = unit_time.read();
    let origin_nanos = origin.date.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos() as i64;
    unit.start_samples(["fixture.flaky"]).await.unwrap();
    unit_time.registered_at(origin.instant + Duration::from_secs(5)).await;
    unit_time.advance_by(Duration::from_secs(5));
    stored(&host, "fixture.flaky", 3).await;

    // The Run Succeeds; Storage Holds the Sampled Rows Around Exactly the Two Failed Samples.
    unit.close().await.unwrap();
    let batches = host.batches_of("fixture.flaky").into_iter().map(|(start, count, _)| (start, count)).collect::<Vec<_>>();
    assert_eq!(batches, [(origin_nanos + SECOND, 1), (origin_nanos + 4 * SECOND, 2)]);
    let gaps = host.signals.gaps.lock().unwrap().iter().map(|(_, gap)| gap.clone()).collect::<Vec<_>>();
    let time = origin.date + Duration::from_secs(2)..origin.date + Duration::from_secs(4);
    assert_eq!(gaps, [streams::Gap { missed: 2, time }]);

    // The Product Receives One Report When the Failures Start and One When Sampling Recovers; Tracing Mirrors Them.
    let report = |recovered| ObserverReport {
        plugin: "fixture".into(),
        stream: "fixture.flaky".into(),
        scope: "unit/flaky".into(),
        error: "Sensor Offline".into(),
        skipped: 2,
        recovered,
    };
    let mut received = Vec::new();
    while let Ok(report) = observed.try_recv() {
        received.push(report);
    }
    assert_eq!(received, [report(false), report(true)]);
    let fields = " plugin=fixture stream=fixture.flaky scope=unit/flaky error=Sensor Offline skipped=2".to_owned();
    assert_eq!(*reports.lock().unwrap(), [(tracing::Level::WARN, fields.clone()), (tracing::Level::INFO, fields)]);
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn the_unscoped_demand_samples_only_while_its_stream_is_watched() {
    // One-Second Samples in Four-Second Windows on a Controlled Clock.
    let (clock, controller) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let host = HostFixture::with_clock(Some(clock.clone())).await;
    let sdk = host.sdk("interval").await;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), windows(Duration::from_secs(4))).await.unwrap();
    let starts =
        |host: &HostFixture| host.batches_of("fixture.interval").into_iter().map(|(start, count, _)| (start, count)).collect::<Vec<_>>();

    // Attached but Unwatched, Twenty Seconds Pass Without a Window.
    controller.advance_by(Duration::from_secs(20)).await;
    assert!(starts(&host).is_empty(), "Grant No Window While Nothing Watches the Stream");

    // A Watcher Starts the Schedule From the Instant It Appeared.
    let watching = host.watch("fixture.interval");
    controller.advance_until(Duration::from_secs(30), || starts(&host).len() == 2).await.unwrap();
    assert_eq!(starts(&host), [(21 * SECOND, 4), (25 * SECOND, 4)], "Start Windows When a Watcher Appears");

    // When the Last Watcher Leaves, the Schedule Stops Again.
    drop(watching);
    controller.advance_by(Duration::from_secs(20)).await;
    assert_eq!(starts(&host).len(), 2, "Stop Granting Windows When the Last Watcher Leaves");
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_scope_receives_the_gap_its_stream_ends_on() {
    // One-Second Samples in Four-Second Windows; a Wake More Than Eight Seconds Late Skips to the Present.
    let host = HostFixture::new().await;
    let sdk = host.sdk("interval").await;
    let settings = PlacementSettings {
        interval_lag: IntervalLag::new(NonZeroU32::new(2).unwrap(), NonZeroU32::new(3).unwrap()),
        ..windows(Duration::from_secs(4))
    };
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), settings).await.unwrap();
    let activation = attached.activation().unwrap();
    let clock = harmos_runtime::clock::Clock::with_clock(host.clock.clone());
    let mut unit = host.runtime.bind_grpc(&activation, "unit/trailing", clock, &CallContext::default()).await.unwrap();
    let mut trailing = unit.trailing_gaps().unwrap();
    let origin = host.clock.read();
    unit.start_samples(["fixture.interval"]).await.unwrap();
    host.clock.registered_at(origin.instant + Duration::from_secs(4)).await;
    host.clock.advance_by(Duration::from_secs(4));
    stored(&host, "fixture.interval", 4).await;

    // The Demand Wakes Nine Seconds Past Its Window, Skips Thirteen Samples and Waits for the Next Window.
    host.clock.registered_at(origin.instant + Duration::from_secs(8)).await;
    host.clock.advance_by(Duration::from_secs(13));
    host.clock.registered_at(origin.instant + Duration::from_secs(20)).await;

    // Samples Stop Before Another Row, So the Scope Itself Receives the Gap by the Time They Have Stopped.
    unit.stop_samples().await.unwrap();
    let time = origin.date + Duration::from_secs(5)..origin.date + Duration::from_secs(18);
    let gap = streams::Gap { missed: 13, time };
    assert_eq!(trailing.try_recv(), Ok(TrailingGap { stream: "fixture.interval".into(), gap }));
    assert!(trailing.try_recv().is_err(), "Report One Trailing Gap Once");
    assert_eq!(host.samples_of("fixture.interval").len(), 4);
    assert!(host.signals.gaps.lock().unwrap().is_empty(), "Carry the Gap on No Row");

    // A Demand That Ends on Time Leaves None.
    unit.start_samples(["fixture.interval"]).await.unwrap();
    host.clock.registered_at(origin.instant + Duration::from_secs(21)).await;
    unit.close().await.unwrap();
    assert!(trailing.try_recv().is_err(), "Report No Gap Within the Tolerated Lag");
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_scope_receives_the_gap_of_a_source_still_stalled_at_close() {
    // One-Second Samples in Four-Second Windows From a Source That Never Answers, Tolerating Eight Seconds of Lag.
    let host = HostFixture::new().await;
    let sdk = host.sdk("stalled").await;
    let settings = PlacementSettings {
        interval_lag: IntervalLag::new(NonZeroU32::new(2).unwrap(), NonZeroU32::new(3).unwrap()),
        ..windows(Duration::from_secs(4))
    };
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), settings).await.unwrap();
    let activation = attached.activation().unwrap();
    let clock = harmos_runtime::clock::Clock::with_clock(host.clock.clone());
    let mut unit = host.runtime.bind_grpc(&activation, "unit/stalled", clock, &CallContext::default()).await.unwrap();
    let mut trailing = unit.trailing_gaps().unwrap();
    let origin = host.clock.read();
    unit.start_samples(["fixture.stalled"]).await.unwrap();
    host.clock.registered_at(origin.instant + Duration::from_secs(4)).await;

    // The Scope Closes Thirteen Seconds After the Window the Source Still Holds.
    host.clock.advance_by(Duration::from_secs(17));
    unit.close().await.unwrap();
    let time = origin.date + Duration::from_secs(1)..origin.date + Duration::from_secs(18);
    let gap = streams::Gap { missed: 17, time };
    assert_eq!(trailing.try_recv(), Ok(TrailingGap { stream: "fixture.stalled".into(), gap }));
    assert!(host.samples_of("fixture.stalled").is_empty());
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_scope_receives_the_gap_of_a_row_still_waiting_for_storage() {
    // The Second and Third Samples Fail, and a One-Row Window Holds the Fourth Until Storage Takes the First.
    let host = HostFixture::new().await;
    let sdk = host.sdk("flaky").await;
    let settings = PlacementSettings {
        stream_window: NonZeroUsize::new(1).unwrap(),
        ..windows(Duration::from_secs(4))
    };
    let stop_deadline = host.clock.read().instant + settings.stop_grace;
    let attached = host.runtime.attach_grpc(Placement::Remote(sdk.address.clone()), settings).await.unwrap();
    let activation = attached.activation().unwrap();
    let (clock, time) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
    let mut unit = host.runtime.bind_grpc(&activation, "unit/waiting", clock, &CallContext::default()).await.unwrap();
    let mut trailing = unit.trailing_gaps().unwrap();
    unit.start_samples(["fixture.flaky"]).await.unwrap();
    host.signals.storage_hold.store(true, Ordering::SeqCst);
    let advancing = time.advance_by(Duration::from_secs(4));
    tokio::pin!(advancing);
    tokio::select! {
        () = &mut advancing => panic!("Hold the Fourth Sample Until Storage Advances"),
        () = host.signals.storage_entered.notified() => {},
    }

    // Closing Abandons the Waiting Row, Whose Gap Then Reaches the Scope Instead.
    let closing = unit.close();
    tokio::pin!(closing);
    tokio::select! {
        result = &mut closing => panic!("Drain the Accepted Row Before Settling: {result:?}"),
        () = host.clock.registered_at(stop_deadline) => {},
    }
    host.signals.storage_release.notify_one();
    closing.await.unwrap();
    advancing.await;
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(2)..SystemTime::UNIX_EPOCH + Duration::from_secs(4);
    let gap = streams::Gap { missed: 2, time };
    assert_eq!(trailing.try_recv(), Ok(TrailingGap { stream: "fixture.flaky".into(), gap }));
    assert_eq!(host.samples_of("fixture.flaky").len(), 1);
    assert!(host.signals.gaps.lock().unwrap().is_empty(), "Carry the Gap on No Row");
    attached.stop("Story Complete").await.unwrap();
    host.runtime.stop().await.unwrap();
}
