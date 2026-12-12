/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

#[path = "../../tests/support/mod.rs"]
mod support;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::time::{Duration, Instant};
// Third Party Imports
use criterion::{BenchmarkId, Criterion};
// Local Imports
use harmos_runtime::Runtime;
use harmos_runtime::state::Focus;
use support::{Bank, HOUSE, Ledger, alice, deposit, runtime_from};

/* === Constants === */

// An application state about the size of an outliner graph that edits stay fast
// on: one owned string per node, so cloning it costs what cloning a graph costs.
const NODES: usize = 21_000;

const NODE_BYTES: usize = 48;

/* === Macros === */

criterion::criterion_group!(benches, benchmarks);

criterion::criterion_main!(benches);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn graph() -> Ledger {
    Ledger {
        notes: (0..NODES).map(|node| format!("{node:0width$}", width = NODE_BYTES)).collect(),
        ..Ledger::default()
    }
}

// The interactive path an application's UI thread takes: it owns no async
// context, so each call reaches the writer from a plain thread.
fn benchmarks(c: &mut Criterion) {
    let executor = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let runtime: Runtime<Bank> = executor.block_on(runtime_from(graph()));
    let editor = runtime.state.as_principal(alice());
    let mut group = c.benchmark_group("state");

    group.bench_function(BenchmarkId::new("commit", "async"), |b| {
        b.iter(|| executor.block_on(editor.commit(deposit(1))).expect("accepted"));
    });
    group.bench_function(BenchmarkId::new("reversals", "async"), |b| {
        b.iter(|| executor.block_on(editor.reversals(alice(), Focus::all())).expect("open"));
    });
    group.bench_function(BenchmarkId::new("read_borrowed", "async"), |b| {
        b.iter(|| executor.block_on(editor.state().read(|ledger| ledger.balance(HOUSE))).expect("open"));
    });
    group.bench_function(BenchmarkId::new("read_clone", "async"), |b| {
        b.iter(|| black_box(executor.block_on(editor.state().read(Ledger::clone)).expect("open")));
    });
    group.bench_function(BenchmarkId::new("undo_redo", "async"), |b| {
        executor.block_on(editor.commit(deposit(1))).expect("accepted");
        b.iter_custom(|iterations| {
            reversed(iterations, |undo| {
                let principal = alice();
                if undo {
                    executor.block_on(editor.undo(principal, Focus::all())).expect("undoable");
                } else {
                    executor.block_on(editor.redo(principal, Focus::all())).expect("redoable");
                }
            })
        });
    });
    group.bench_function(BenchmarkId::new("commit", "blocking"), |b| {
        b.iter(|| editor.blocking_commit(deposit(1)).expect("accepted"));
    });
    group.bench_function(BenchmarkId::new("reversals", "blocking"), |b| {
        b.iter(|| editor.blocking_reversals(alice(), Focus::all()).expect("open"));
    });
    group.bench_function(BenchmarkId::new("read_borrowed", "blocking"), |b| {
        b.iter(|| editor.state().blocking_read(|ledger| ledger.balance(HOUSE)).expect("open"));
    });
    group.bench_function(BenchmarkId::new("undo_redo", "blocking"), |b| {
        editor.blocking_commit(deposit(1)).expect("accepted");
        b.iter_custom(|iterations| {
            reversed(iterations, |undo| {
                if undo {
                    editor.blocking_undo(alice(), Focus::all()).expect("undoable");
                } else {
                    editor.blocking_redo(alice(), Focus::all()).expect("redoable");
                }
            })
        });
    });
    group.finish();

    executor.block_on(runtime.stop()).unwrap();
}

// Times an undo and the redo that restores it, so every iteration finds the
// same history and the measurement does not drain the undo stack.
fn reversed(iterations: u64, mut step: impl FnMut(bool)) -> Duration {
    let started = Instant::now();
    for _ in 0..iterations {
        step(true);
        step(false);
    }
    started.elapsed()
}

/* === Tests === */
