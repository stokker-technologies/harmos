/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Benchmark Exact Scalar Order Statistics

/* === Modules === */

mod decode;
mod files;
mod fixture;
mod projection;
mod spill;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::num::NonZeroUsize;

// Third Party Imports
use gungraun::{library_benchmark, library_benchmark_group, main};
use tokio::runtime::{Builder, Runtime};

// Local Imports
use decode::payload_decode;
use files::opened_files;
use harmos_domain::state::Position;
use harmos_query::{Accumulator, Quantiles};
use harmos_storage::Aggregate;
use harmos_storage::memory::RecoveryBackend;
use harmos_storage::query::scalar::Agg;
use harmos_storage::query::scalar::ScalarValue;
use harmos_storage::state::{RecoveryEntry, RecoverySnapshot, SnapshotPayload, StateBackend};
use harmos_storage::{FileMetadata, Identifier, MutationId, ReadLimits, RecoveryPosition, StorageBatch, StorageCursor};
use projection::storage_projection;
use spill::spill_workloads;

/* === Constants === */

/// Files Created and Finished Once Each; Every Finish Flushes, So the Cost Grows With the Retained Receipts.
const FILES: usize = 256;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// An Empty Accumulator And The Values It Will Take, Descending So Order Statistics Must Sort.
fn empty(statistic: Aggregate, n: usize) -> (Accumulator, usize) {
    (Accumulator::new(Agg::Of(statistic)), n)
}

/// An Accumulator Holding `n` Descending Values; Pushing Stays Outside The Measured Finish.
fn filled(statistic: Aggregate, n: usize) -> (Accumulator, Aggregate, usize) {
    let (mut accumulator, n) = empty(statistic, n);
    for (capture, value) in (0..n).rev().enumerate() {
        accumulator.push(capture as u64, &ScalarValue::Float(value as f64)).unwrap();
    }
    (accumulator, statistic, n)
}

#[library_benchmark]
#[bench::median_13(setup = empty, args = (Aggregate::Median, 13))]
#[bench::p95_13(setup = empty, args = (Aggregate::Percentile(95), 13))]
#[bench::p99_13(setup = empty, args = (Aggregate::Percentile(99), 13))]
#[bench::count_13(setup = empty, args = (Aggregate::Count, 13))]
#[bench::min_13(setup = empty, args = (Aggregate::Min, 13))]
#[bench::max_13(setup = empty, args = (Aggregate::Max, 13))]
#[bench::mean_13(setup = empty, args = (Aggregate::Mean, 13))]
#[bench::std_13(setup = empty, args = (Aggregate::Std, 13))]
#[bench::rms_13(setup = empty, args = (Aggregate::Rms, 13))]
#[bench::sum_13(setup = empty, args = (Aggregate::Sum, 13))]
#[bench::median_2049(setup = empty, args = (Aggregate::Median, 2049))]
#[bench::p95_2049(setup = empty, args = (Aggregate::Percentile(95), 2049))]
#[bench::p99_2049(setup = empty, args = (Aggregate::Percentile(99), 2049))]
#[bench::count_2049(setup = empty, args = (Aggregate::Count, 2049))]
#[bench::min_2049(setup = empty, args = (Aggregate::Min, 2049))]
#[bench::max_2049(setup = empty, args = (Aggregate::Max, 2049))]
#[bench::mean_2049(setup = empty, args = (Aggregate::Mean, 2049))]
#[bench::std_2049(setup = empty, args = (Aggregate::Std, 2049))]
#[bench::rms_2049(setup = empty, args = (Aggregate::Rms, 2049))]
#[bench::sum_2049(setup = empty, args = (Aggregate::Sum, 2049))]
fn push((mut accumulator, n): (Accumulator, usize)) -> Accumulator {
    for (capture, value) in (0..n).rev().enumerate() {
        accumulator.push(capture as u64, &ScalarValue::Float(black_box(value as f64))).unwrap();
    }
    accumulator
}

#[library_benchmark]
#[bench::median_13(setup = filled, args = (Aggregate::Median, 13))]
#[bench::p95_13(setup = filled, args = (Aggregate::Percentile(95), 13))]
#[bench::p99_13(setup = filled, args = (Aggregate::Percentile(99), 13))]
#[bench::count_13(setup = filled, args = (Aggregate::Count, 13))]
#[bench::min_13(setup = filled, args = (Aggregate::Min, 13))]
#[bench::max_13(setup = filled, args = (Aggregate::Max, 13))]
#[bench::mean_13(setup = filled, args = (Aggregate::Mean, 13))]
#[bench::std_13(setup = filled, args = (Aggregate::Std, 13))]
#[bench::rms_13(setup = filled, args = (Aggregate::Rms, 13))]
#[bench::sum_13(setup = filled, args = (Aggregate::Sum, 13))]
#[bench::median_2049(setup = filled, args = (Aggregate::Median, 2049))]
#[bench::p95_2049(setup = filled, args = (Aggregate::Percentile(95), 2049))]
#[bench::p99_2049(setup = filled, args = (Aggregate::Percentile(99), 2049))]
#[bench::count_2049(setup = filled, args = (Aggregate::Count, 2049))]
#[bench::min_2049(setup = filled, args = (Aggregate::Min, 2049))]
#[bench::max_2049(setup = filled, args = (Aggregate::Max, 2049))]
#[bench::mean_2049(setup = filled, args = (Aggregate::Mean, 2049))]
#[bench::std_2049(setup = filled, args = (Aggregate::Std, 2049))]
#[bench::rms_2049(setup = filled, args = (Aggregate::Rms, 2049))]
#[bench::sum_2049(setup = filled, args = (Aggregate::Sum, 2049))]
fn finish((accumulator, statistic, n): (Accumulator, Aggregate, usize)) {
    let answer = black_box(accumulator.finish(&mut || Ok(())).unwrap());
    let fraction = match statistic {
        Aggregate::Median => Some(0.5),
        Aggregate::Percentile(rank) => Some(f64::from(rank) / 100.0),
        _ => None,
    };
    if let Some(fraction) = fraction {
        let ScalarValue::Float(actual) = answer else {
            panic!("order statistic must return a floating-point value");
        };
        let expected = (n - 1) as f64 * fraction;
        let tolerance = 2.0 * f64::EPSILON * expected.abs().max(1.0);
        assert!((actual - expected).abs() <= tolerance, "{statistic:?}: {actual} != {expected}");
    }
}

#[library_benchmark]
#[bench::in_memory(0)]
#[bench::spilled(4101 * 16)]
fn quantile_spill(memory: usize) {
    let mut values = Quantiles::new(memory);
    for index in 0..4096 {
        values.push(black_box(((index * 7919) % 4093) as f64 - 2046.0)).unwrap();
    }
    for value in [-0.0, 0.0, f64::from_bits(1), -f64::MAX, f64::MAX] {
        values.push(value).unwrap();
    }
    let percentiles: Vec<_> = (0..=100).collect();
    black_box(values.values(&percentiles, 1024 * 1024, &mut || Ok(())).unwrap());
}

fn executor() -> Runtime {
    Builder::new_current_thread().enable_all().build().unwrap()
}

#[library_benchmark]
#[bench::seven_days(setup = executor)]
fn journal(runtime: Runtime) {
    runtime.block_on(journal_recovery());
}

#[library_benchmark]
#[bench::files_256(setup = executor)]
fn mutation_receipts(runtime: Runtime) {
    runtime.block_on(receipts());
}

library_benchmark_group!(name = order_statistics, benchmarks = [push, finish]);

library_benchmark_group!(name = storage, benchmarks = [quantile_spill, journal, mutation_receipts]);

main!(library_benchmark_groups = order_statistics, payload_decode, spill_workloads, opened_files, storage_projection, storage);

async fn journal_recovery() {
    let history = fixture::history();
    let journal = RecoveryBackend::new(history.clone());
    journal.create_recovery_session().await.unwrap();
    for day in 0..7 {
        let entries = (0..1440)
            .map(|minute| {
                let sequence = day * 1440 + minute + 1;
                RecoveryEntry {
                    position: RecoveryPosition { history: history.clone(), sequence },
                    required_data: StorageCursor { history: history.clone(), sequence: 0 },
                    payload: sequence.to_le_bytes().to_vec(),
                }
            })
            .collect();
        journal.append_recovery_entries(StorageBatch::new(entries)).await.unwrap();
    }
    let through = RecoveryPosition {
        history: history.clone(),
        sequence: 7 * 1440,
    };
    journal.flush(&through).await.unwrap();
    let mut after = RecoveryPosition { history: history.clone(), sequence: 0 };
    let limits = ReadLimits {
        rows: NonZeroUsize::new(31).unwrap(),
        bytes: NonZeroUsize::new(16384).unwrap(),
    };
    while after.sequence < through.sequence {
        let page = journal.list_recovery_entries(&after, &through, limits).await.unwrap();
        after = page.entries.last().unwrap().position.clone();
        black_box(page);
    }
    let checkpoint = RecoveryPosition {
        history: history.clone(),
        sequence: through.sequence - 10,
    };
    let snapshot = RecoverySnapshot {
        through: checkpoint.clone(),
        required_data: StorageCursor { history, sequence: 0 },
        payload: SnapshotPayload::from_bytes(&[7], NonZeroUsize::new(65536).unwrap(), Position::ORIGIN).unwrap(),
    };
    journal.set_recovery_snapshot(StorageBatch::new(vec![snapshot])).await.unwrap();
    journal.flush(&through).await.unwrap();
    black_box(journal.list_recovery_entries(&checkpoint, &through, limits).await.unwrap());
}

async fn receipts() {
    let mut settings = fixture::config();
    // Retain Both Mutation Identities for Every File in This Workload.
    settings.request.max_mutation_receipts = NonZeroUsize::new(2 * FILES).unwrap();
    let f = fixture::Fixture::new(settings).await;
    let mut last = None;
    for index in 0..FILES {
        // Callgrind Runs Slowly Enough to Outlive a Retry Window, So Every File Takes the Current One.
        let window = f.storage.mutation_window().unwrap().id;
        let id = Identifier::new(format!("file-{index}")).unwrap();
        let create = MutationId {
            window: window.clone(),
            key: Identifier::new(format!("create-{index}")).unwrap(),
        };
        let metadata = FileMetadata {
            id,
            scope: None,
            media_type: "application/octet-stream".into(),
            expected_length: None,
            expected_sha256: None,
        };
        let producer = f.storage.create_file_once(&create, &metadata).await.unwrap();
        let finish = MutationId {
            window: window.clone(),
            key: Identifier::new(format!("finish-{index}")).unwrap(),
        };
        let reference = f.storage.finish_file_once(&finish, &producer.session).await.unwrap();
        assert_eq!(reference.length, 0);
        f.storage.flush().await.unwrap();
        last = Some((finish, producer.session, reference));
    }
    let (finish, session, reference) = last.unwrap();
    assert_eq!(f.storage.finish_file_once(&finish, &session).await.unwrap(), reference);
    f.finish().await;
}

/* === Tests === */
