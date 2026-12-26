/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Reusable benchmark contract. Install TrackingAllocator in a dedicated executable,
//! then call run on an empty backend and verify_reopened after reopening it.

/* === Modules === */

mod allocations;
pub mod append;
pub mod durable_lag;
pub mod file_transfer;
pub mod report;
pub mod workload;

/* === Re-Exports === */

pub use allocations::TrackingAllocator;

/* === Imports === */

// Standard Library Imports
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

// Third Party Imports
use arrow_array::{BinaryArray, Float64Array, RecordBatch, UInt64Array};

// Local Imports
use crate::query::columnar::list_column_rows;
use crate::query::index::list_index_entries;
use crate::query::projection::ProjectionRead;
use crate::query::projection::advance_projection;
use crate::query::scalar::ScalarValue;
use crate::*;
use harmos_query::columnar::ArrowScan;
use harmos_query::columnar::Cancellation;
use harmos_query::columnar::ColumnPredicate;
use harmos_query::columnar::TimeBounds;
use harmos_query::index::encode_key;
use workload::{CHUNK_ROWS, CONTENTION_ROUNDS, SAMPLES, WINDOW_ROWS, WRITERS, Workload, sample};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct Completed {
    pub replay: ObjectExchange,
    pub outcome: CompareExchange,
    pub cut: StorageCursor,
    pub winner: ObjectEntry,
}

#[derive(Debug)]
pub struct ScanResult {
    pub rows: usize,
    pub sum: f64,
    pub bytes_read: usize,
    pub payload_rows: usize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Run every case, including owner disposal and restart, with a backend-owned opener.
pub fn run_with_reopen(
    runtime: &tokio::runtime::Runtime, workload: &Workload, mut open: impl FnMut() -> std::sync::Arc<dyn StorageBackend>,
) {
    let mut owner = Some(open());
    let completed = run(runtime, owner.as_deref().unwrap(), workload);
    measure("stop.2m", 1, || drop(owner.take()));
    let backend = measure("restart.2m", 1, open);
    verify_reopened(runtime, backend.as_ref(), workload, &completed);
}

/// A full, isolated run on an initially empty backend. Setup and result checks are untimed.
/// The reference adapter retains committed state for its in-process lifetime.
pub fn run(runtime: &tokio::runtime::Runtime, backend: &dyn StorageBackend, workload: &Workload) -> Completed {
    // Populate Identical Source Batches.
    assert_eq!(workload.rows, workload::ROWS, "published case names require the locked two-million-row workload");
    assert_eq!(runtime.block_on(backend.create_session()).unwrap().sequence, 0, "benchmark backend must be empty");
    runtime.block_on(backend.append_schemas(StorageBatch::new(vec![workload.schema(1)]).into())).unwrap();
    let batches = (0..workload.rows)
        .step_by(CHUNK_ROWS)
        .map(|first| workload.records(first, (first + CHUNK_ROWS).min(workload.rows)))
        .collect::<Vec<_>>();
    measure("ingest.2m", 1, || {
        runtime.block_on(async {
            for batch in &batches {
                backend.append_records(batch.clone()).await.unwrap();
            }
        });
    });
    drop(batches);
    let cut = workload.cut();
    assert_eq!(runtime.block_on(backend.get_saved_position()).unwrap(), cut);
    let snapshot = runtime.block_on(backend.create_snapshot(&cut)).unwrap();

    // Read Cold-Owner And Warm Pages.
    for (name, offset, limit) in [
        ("scan.read.2m", 0, workload.rows),
        ("window.read.2m", workload.rows / 3, WINDOW_ROWS),
        ("window.next.2m", workload.rows / 3 + WINDOW_ROWS, WINDOW_ROWS),
    ] {
        let read = workload.scan(offset);
        let result = measure(&format!("{name}.first"), 1, || scan(runtime, backend, &snapshot, &read, limit));
        verify_scan(workload, offset, limit, &result);
        report::row(name, "read", "bytes", result.bytes_read as f64);
        report::row(name, "payload", "rows", result.payload_rows as f64);
        let result = measure(name, SAMPLES, || scan(runtime, backend, &snapshot, &read, limit));
        verify_scan(workload, offset, limit, &result);
    }

    // Filter By Time Across The Whole History, Then Add A Numeric Predicate.
    for (name, numeric) in [("window.time.2m", false), ("window.numeric.2m", true)] {
        let mut read = workload.scan(0);
        let lower_ns = sample(workload.rows / 3).time_ns;
        let upper_ns = sample(workload.rows / 3 + WINDOW_ROWS).time_ns;
        read.time = Some(TimeBounds {
            column: "payload.time_ns".into(),
            lower_ns,
            upper_ns,
        });
        if numeric {
            read.predicate = Some(ColumnPredicate {
                column: "payload.value".into(),
                lower: Some(10000.0),
                upper: Some(20000.0),
                prefix: None,
            });
        }
        let expected = (0..workload.rows)
            .map(sample)
            .filter(|value| {
                value.time_ns >= lower_ns && value.time_ns < upper_ns && (!numeric || (10000.0..20000.0).contains(&value.value))
            })
            .collect::<Vec<_>>();
        let before = runtime.block_on(backend.get_work()).unwrap();
        let result = measure(&format!("{name}.first"), 1, || scan(runtime, backend, &snapshot, &read, workload.rows));
        let after = runtime.block_on(backend.get_work()).unwrap();
        assert_eq!(result.rows, expected.len());
        assert_eq!(result.sum, expected.iter().map(|value| value.value).sum::<f64>());
        report::row(name, "read", "bytes", result.bytes_read as f64);
        report::row(name, "payload", "rows", result.payload_rows as f64);
        report::row(name, "source", "rows", (after.source_rows - before.source_rows) as f64);
        report_work(name, before, after);
        let result = measure(name, SAMPLES, || scan(runtime, backend, &snapshot, &read, workload.rows));
        assert_eq!(result.rows, expected.len());
        assert_eq!(result.sum, expected.iter().map(|value| value.value).sum::<f64>());
    }

    // Publish And Replay An Exact Projection Frontier.
    let definition = workload.projection();
    let revision = runtime
        .block_on(backend.set_projection_definition(&definition, None, false, None))
        .and_then(|outcome| outcome.into_result(crate::DefinitionKind::Projection))
        .unwrap();
    let cancel = Cancellation::default();
    measure("projection.advance.2m", 1, || {
        runtime.block_on(advance_projection(backend, &snapshot, &definition.name, None, workload.work(), &cancel)).unwrap()
    });
    assert_eq!(
        runtime.block_on(backend.get_projection_status(&definition.name, revision, None)).unwrap().map(|status| status.frontier),
        Some(cut.clone())
    );
    let read = ProjectionRead {
        name: definition.name.clone(),
        revision,
        frontier: cut.clone(),
        after: workload.rows / 3,
        limits: workload.page(),
        work: workload.work(),
    };
    let page = measure("projection.read.2m", SAMPLES, || runtime.block_on(backend.list_projection_rows(&read)).unwrap());
    assert_eq!(page.batch.num_rows(), WINDOW_ROWS);
    assert_eq!(sum(&page.batch), expected_sum(workload.rows / 3, WINDOW_ROWS));
    measure("projection.replay.2m", SAMPLES, || {
        runtime.block_on(advance_projection(backend, &snapshot, &definition.name, None, workload.work(), &cancel)).unwrap()
    });
    assert_eq!(
        runtime.block_on(backend.get_projection_status(&definition.name, revision, None)).unwrap().map(|status| status.frontier),
        Some(cut.clone())
    );

    // Compare First, Next And Deep Index Seeks.
    let index = workload.index();
    let before = runtime.block_on(backend.get_work()).unwrap();
    measure("index.build.2m", 1, || {
        runtime
            .block_on(backend.set_index_definition(&index, None, false, workload.work(), &cancel, None))
            .and_then(|outcome| outcome.into_result(crate::DefinitionKind::Index))
            .unwrap()
    });
    report_work("index.build.2m", before, runtime.block_on(backend.get_work()).unwrap());
    let mut expected = (0..workload.rows).map(|index| (sample(index).value as u64, index as u64 + 2)).collect::<Vec<_>>();
    expected.sort_unstable();
    let read = workload.index_read();
    let page = measure("index.read.2m", SAMPLES, || runtime.block_on(list_index_entries(backend, &snapshot, &read, &cancel)).unwrap());
    let before = runtime.block_on(backend.get_work()).unwrap();
    runtime.block_on(list_index_entries(backend, &snapshot, &read, &cancel)).unwrap();
    report_work("index.read.2m", before, runtime.block_on(backend.get_work()).unwrap());
    assert_eq!(
        page.entries.iter().map(|entry| entry.position).collect::<Vec<_>>(),
        expected[..WINDOW_ROWS].iter().map(|entry| entry.1).collect::<Vec<_>>()
    );
    let next = harmos_query::index::IndexRead { after: page.next, ..read.clone() };
    let page = measure("index.next.2m", SAMPLES, || runtime.block_on(list_index_entries(backend, &snapshot, &next, &cancel)).unwrap());
    let before = runtime.block_on(backend.get_work()).unwrap();
    runtime.block_on(list_index_entries(backend, &snapshot, &next, &cancel)).unwrap();
    report_work("index.next.2m", before, runtime.block_on(backend.get_work()).unwrap());
    assert_eq!(
        page.entries.iter().map(|entry| entry.position).collect::<Vec<_>>(),
        expected[WINDOW_ROWS..2 * WINDOW_ROWS].iter().map(|entry| entry.1).collect::<Vec<_>>()
    );
    let seek = harmos_query::index::IndexSeek {
        snapshot: snapshot.token.clone(),
        plan: read.identity(&index).unwrap(),
        revision: 1,
        key: encode_key(&[ScalarValue::Float(expected[workload.rows / 2 - 1].0 as f64)]).unwrap(),
        position: expected[workload.rows / 2 - 1].1,
    };
    let deep = harmos_query::index::IndexRead { after: Some(seek), ..read };
    let page = measure("index.deep.2m", SAMPLES, || runtime.block_on(list_index_entries(backend, &snapshot, &deep, &cancel)).unwrap());
    let before = runtime.block_on(backend.get_work()).unwrap();
    runtime.block_on(list_index_entries(backend, &snapshot, &deep, &cancel)).unwrap();
    report_work("index.deep.2m", before, runtime.block_on(backend.get_work()).unwrap());
    assert_eq!(
        page.entries.iter().map(|entry| entry.position).collect::<Vec<_>>(),
        expected[workload.rows / 2..workload.rows / 2 + WINDOW_ROWS].iter().map(|entry| entry.1).collect::<Vec<_>>()
    );
    drop(expected);

    // Publish Buckets, Then Replace Late And Corrected Identities.
    let definition = workload.buckets();
    let revision = runtime
        .block_on(backend.set_projection_definition(&definition, None, false, None))
        .and_then(|outcome| outcome.into_result(crate::DefinitionKind::Projection))
        .unwrap();
    measure("bucket.advance.2m", 1, || {
        runtime.block_on(advance_projection(backend, &snapshot, &definition.name, None, workload.work(), &cancel)).unwrap()
    });
    verify_buckets(runtime, backend, workload, &cut, false);
    let replacements = (0..WINDOW_ROWS)
        .map(|index| {
            let mut value = sample(index);
            value.time_ns -= 60 * 1_000_000_000;
            value.value += 1.0;
            workload.record(index, cut.sequence + index as u64 + 1, value)
        })
        .collect();
    runtime.block_on(backend.append_records(StorageBatch::new(replacements))).unwrap();
    let late_cut = workload.position(cut.sequence + WINDOW_ROWS as u64);
    let late = runtime.block_on(backend.create_snapshot(&late_cut)).unwrap();
    let before = runtime.block_on(backend.get_work()).unwrap();
    measure("bucket.replace.2m", 1, || {
        runtime.block_on(advance_projection(backend, &late, &definition.name, None, workload.work(), &cancel)).unwrap()
    });
    report_work("bucket.replace.2m", before, runtime.block_on(backend.get_work()).unwrap());
    verify_buckets(runtime, backend, workload, &late_cut, true);
    verify_buckets(runtime, backend, workload, &cut, false);
    assert_eq!(
        runtime.block_on(backend.get_projection_status(&definition.name, revision, None)).unwrap().map(|status| status.frontier),
        Some(late_cut.clone())
    );

    // Measure Refusal Before Read Admission.
    let cancelled = Cancellation::default();
    cancelled.cancel();
    let result = measure("scan.cancel.2m", SAMPLES, || runtime.block_on(list_column_rows(backend, &late, &workload.scan(0), &cancelled)));
    assert!(result.is_err());
    let result = measure("projection.cancel.2m", SAMPLES, || {
        runtime.block_on(advance_projection(backend, &late, &workload.projection().name, None, workload.work(), &cancelled))
    });
    assert!(result.is_err());
    assert_eq!(
        runtime.block_on(backend.get_projection_status(&workload.projection().name, 1, None)).unwrap().map(|status| status.frontier),
        Some(cut)
    );
    runtime.block_on(backend.delete_snapshot(&snapshot)).unwrap();
    runtime.block_on(backend.delete_snapshot(&late)).unwrap();

    // Race Eight Updates Against One Version In Each Round.
    let first = late_cut.sequence + 2;
    let create = workload.exchange(first, None, 0);
    let created = runtime.block_on(backend.set_object(&create)).unwrap();
    let CompareExchange::Applied(receipt) = created else { panic!("initial create must apply") };
    let mut current = receipt.version;
    let mut winner = create.value;
    let mut last = None;
    // Every Round Is One Sample Of The Same Case, Published Once.
    let mut rounds = Vec::with_capacity(CONTENTION_ROUNDS);
    for round in 0..CONTENTION_ROUNDS {
        let exchanges = (0..WRITERS)
            .map(|writer| {
                workload.exchange(
                    first + 2 + (round * WRITERS + writer) as u64 * 2,
                    Some(current.clone()),
                    (round * WRITERS + writer + 1) as u64,
                )
            })
            .collect::<Vec<_>>();
        let (outcomes, measured) = timed(|| {
            runtime.block_on(async { futures_util::future::join_all(exchanges.iter().map(|exchange| backend.set_object(exchange))).await })
        });
        rounds.push(measured);
        let outcomes = outcomes.into_iter().map(Result::unwrap).collect::<Vec<_>>();
        assert_eq!(outcomes.iter().filter(|outcome| matches!(outcome, CompareExchange::Applied(_))).count(), 1);
        for (exchange, outcome) in exchanges.into_iter().zip(outcomes) {
            if let CompareExchange::Applied(receipt) = &outcome {
                current = receipt.version.clone();
                winner = exchange.value.clone();
            }
            last = Some((exchange, outcome));
        }
    }
    publish("object.contend.8", &rounds);
    let (replay, outcome) = last.unwrap();
    let replayed = measure("object.replay.512", SAMPLES, || runtime.block_on(backend.set_object(&replay)).unwrap());
    assert_eq!(replayed, outcome);
    let final_cut = runtime.block_on(backend.get_saved_position()).unwrap();
    verify_object(runtime, backend, &final_cut, &winner);
    measure("close.2m", 1, || runtime.block_on(backend.delete_session()).unwrap());
    Completed { replay, outcome, cut: final_cut, winner }
}

/// Verify durable outcomes and retained projection output on a freshly reopened owner.
pub fn verify_reopened(runtime: &tokio::runtime::Runtime, backend: &dyn StorageBackend, workload: &Workload, completed: &Completed) {
    let cut = runtime.block_on(backend.create_session()).unwrap();
    assert_eq!(cut, completed.cut);
    verify_object(runtime, backend, &cut, &completed.winner);
    let outcome = measure("object.restart_replay.512", SAMPLES, || runtime.block_on(backend.set_object(&completed.replay)).unwrap());
    assert_eq!(outcome, completed.outcome);
    verify_buckets(runtime, backend, workload, &workload.position(workload.cut().sequence + WINDOW_ROWS as u64), true);
    let snapshot = runtime.block_on(backend.create_snapshot(&workload.cut())).unwrap();
    measure("projection.restart_replay.2m", SAMPLES, || {
        runtime
            .block_on(advance_projection(backend, &snapshot, &workload.projection().name, None, workload.work(), &Cancellation::default()))
            .unwrap()
    });
    runtime.block_on(backend.delete_snapshot(&snapshot)).unwrap();
    runtime.block_on(backend.delete_session()).unwrap();
}

pub fn measure<T>(name: &str, samples: usize, mut action: impl FnMut() -> T) -> T {
    if samples > 1 {
        let warmup = Instant::now();
        while warmup.elapsed() < Duration::from_secs(1) {
            std::hint::black_box(action());
        }
    }
    let mut measurements = Vec::with_capacity(samples);
    let mut result = None;
    for _ in 0..samples {
        let (value, measured) = timed(&mut action);
        measurements.push(measured);
        result = Some(value);
    }
    publish(name, &measurements);
    result.unwrap()
}

pub fn scan(
    runtime: &tokio::runtime::Runtime, backend: &dyn StorageBackend, snapshot: &BackendSnapshot, read: &ArrowScan, limit: usize,
) -> ScanResult {
    runtime.block_on(async {
        let mut read = read.clone();
        let mut result = ScanResult {
            rows: 0,
            sum: 0.0,
            bytes_read: 0,
            payload_rows: 0,
        };
        loop {
            read.limits.rows = std::num::NonZeroUsize::new(WINDOW_ROWS.min(limit - result.rows)).unwrap();
            let page = list_column_rows(backend, snapshot, &read, &Cancellation::default()).await.unwrap();
            result.rows += page.batch.num_rows();
            result.sum += sum(&page.batch);
            result.bytes_read += page.bytes_read;
            result.payload_rows += page.payload_rows;
            if result.rows == limit || page.complete {
                break;
            }
            read.after = page.next;
        }
        result
    })
}

/* === Private Functions === */

/// One Timed Run: Seconds, Allocations, Allocated Bytes And Peak Heap Bytes.
fn timed<T>(action: impl FnOnce() -> T) -> (T, [f64; 4]) {
    let allocation = allocations::Region::start();
    let start = Instant::now();
    let value = action();
    let seconds = start.elapsed().as_secs_f64();
    let (allocations, allocated_bytes, peak_heap_bytes) = allocation.finish();
    (value, [seconds, allocations as f64, allocated_bytes as f64, peak_heap_bytes as f64])
}

/// Publish Every Metric Of A Case's Samples As One Row Each.
fn publish(name: &str, measurements: &[[f64; 4]]) {
    let column = |index: usize| measurements.iter().map(|sample| sample[index]).collect::<Vec<_>>();
    let seconds = column(0);
    report::samples(name, "time", "s", &seconds);
    report::samples(name, "allocations", "count", &column(1));
    report::samples(name, "allocated", "bytes", &column(2));
    report::samples(name, "heap_peak", "bytes", &column(3));
    if let Some((count, unit)) = throughput(name) {
        report::samples(name, "throughput", unit, &seconds.iter().map(|seconds| count / seconds).collect::<Vec<_>>());
    }
}

fn report_work(name: &str, before: StorageWork, after: StorageWork) {
    for (metric, unit, value) in [
        ("work.source", "rows", after.source_rows - before.source_rows),
        ("work.source", "bytes", after.source_bytes - before.source_bytes),
        ("work.decoded_chunks", "count", after.decoded_chunks - before.decoded_chunks),
        ("work.bucket", "rows", after.bucket_rows - before.bucket_rows),
        ("work.bucket_steps", "count", after.bucket_steps - before.bucket_steps),
        ("work.buckets", "count", after.buckets - before.buckets),
        ("work.index", "rows", after.index_entries - before.index_entries),
        ("work.index_steps", "count", after.index_steps - before.index_steps),
        ("work.index_prepares", "count", after.index_prepares - before.index_prepares),
    ] {
        report::row(name, metric, unit, value as f64);
    }
}

/// Rates published beside the time of the cases that move a known amount of work.
fn throughput(name: &str) -> Option<(f64, &'static str)> {
    match name {
        "ingest.2m" | "scan.read.2m" | "projection.advance.2m" | "bucket.advance.2m" => Some((2_000_000.0, "rows/s")),
        "object.contend.8" => Some((8.0, "attempts/s")),
        _ => None,
    }
}

fn verify_object(runtime: &tokio::runtime::Runtime, backend: &dyn StorageBackend, cut: &StorageCursor, expected: &ObjectEntry) {
    let snapshot = runtime.block_on(backend.create_snapshot(cut)).unwrap();
    let point = ObjectPoint {
        schema: expected.value.schema.id.clone(),
        item: expected.value.item.clone(),
        version: ObjectVersion::Latest,
    };
    let actual = runtime.block_on(backend.get_object(&snapshot, &point)).unwrap().unwrap();
    assert_eq!(actual, *expected);
    runtime.block_on(backend.delete_snapshot(&snapshot)).unwrap();
}

fn expected_sum(offset: usize, limit: usize) -> f64 {
    (offset..offset + limit).map(|index| sample(index).value).sum()
}

fn verify_scan(workload: &Workload, offset: usize, limit: usize, result: &ScanResult) {
    assert!(offset + limit <= workload.rows);
    assert_eq!(result.rows, limit);
    assert_eq!(result.sum, expected_sum(offset, limit));
}

fn sum(batch: &RecordBatch) -> f64 {
    batch.column(0).as_any().downcast_ref::<Float64Array>().unwrap().values().iter().sum()
}

fn verify_buckets(
    runtime: &tokio::runtime::Runtime, backend: &dyn StorageBackend, workload: &Workload, cut: &StorageCursor, corrected: bool,
) {
    let mut expected = BTreeMap::<Vec<u8>, (u64, f64)>::new();
    for index in 0..workload.rows {
        let mut value = sample(index);
        if corrected && index < WINDOW_ROWS {
            value.time_ns -= 60 * 1_000_000_000;
            value.value += 1.0;
        }
        let bucket = value.time_ns.div_euclid(60 * 1_000_000_000);
        let key = encode_key(&[ScalarValue::Unsigned(u64::from(value.plot)), ScalarValue::Signed(bucket)]).unwrap();
        let entry = expected.entry(key).or_default();
        entry.0 += 1;
        entry.1 += value.value;
    }
    let mut read = ProjectionRead {
        name: workload.buckets().name,
        revision: 1,
        frontier: cut.clone(),
        after: 0,
        limits: workload.page(),
        work: workload.work(),
    };
    let mut actual = BTreeMap::new();
    let mut changed = 0;
    loop {
        let page = runtime.block_on(backend.list_projection_rows(&read)).unwrap();
        let keys = page.batch.column_by_name("key").unwrap().as_any().downcast_ref::<BinaryArray>().unwrap();
        let counts = page.batch.column_by_name("count").unwrap().as_any().downcast_ref::<UInt64Array>().unwrap();
        let sums = page.batch.column_by_name("sum").unwrap().as_any().downcast_ref::<Float64Array>().unwrap();
        for row in 0..page.batch.num_rows() {
            assert!(actual.insert(keys.value(row).to_vec(), (counts.value(row), sums.value(row))).is_none());
        }
        changed += page.changed_keys.len();
        let Some(next) = page.next else { break };
        read.after = next;
    }
    assert_eq!(actual, expected);
    assert!(changed > 0);
}

/* === Tests === */
