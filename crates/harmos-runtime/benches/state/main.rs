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

// Third Party Imports
use gungraun::{library_benchmark, library_benchmark_group, main};
use tokio::runtime::{Builder, Runtime as Executor};

// Local Imports
use harmos_runtime::Runtime;
use harmos_runtime::state::{Focus, ManagedState, PrincipalId, StateManager};
use support::{Bank, HOUSE, Ledger, alice, deposit, runtime_from};

/* === Constants === */

/// An Outliner-Sized State: One Owned String per Node.
const NODES: usize = 21_000;

const NODE_BYTES: usize = 48;

/// Edits Already in the Session Before the Measured Ones, So a Cost That Grows With History Shows.
const HISTORY: usize = 2_000;

/// Interactive Calls Measured per Case.
const CALLS: usize = 100;

/* === Macros === */

/* === Type Aliases === */

type Session = (Executor, Runtime<Bank>, StateManager<Bank>);

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// Stops and Drops the Session Outside the Measurement. Callgrind Counts Only the Benchmark's Own
/// Thread, and Whether Shutdown and the Last Release of the State Land on It Is a Race.
fn finish((executor, runtime, editor): Session) {
    executor.block_on(async { runtime.stop().await.unwrap() });
    drop((editor, runtime, executor));
}

/// A Started Runtime Whose Principal Already Made `HISTORY` Undoable Edits and Undid Half of Them.
///
/// Startup, the Prior Session and Shutdown Stay Outside the Measurement.
fn session() -> Session {
    let executor = Builder::new_current_thread().enable_all().build().unwrap();
    let graph = Ledger {
        notes: (0..NODES).map(|node| format!("{node:0width$}", width = NODE_BYTES)).collect(),
        ..Ledger::default()
    };
    let runtime = executor.block_on(runtime_from(graph));
    let editor = runtime.state.as_principal(alice());
    executor.block_on(async {
        for _ in 0..HISTORY {
            editor.commit(deposit(1)).await.expect("accepted");
        }
        for _ in 0..HISTORY / 2 {
            editor.undo(alice(), Focus::all()).await.expect("undoable");
        }
        // A New Edit Discards the Redo Branch, as an Editing Session Does.
        editor.commit(deposit(1)).await.expect("accepted");
    });
    (executor, runtime, editor)
}

#[library_benchmark]
#[bench::after_history(setup = session, teardown = finish)]
fn commit((executor, runtime, editor): Session) -> Session {
    executor.block_on(async {
        for _ in 0..CALLS {
            black_box(editor.commit(deposit(1)).await.expect("accepted"));
        }
    });
    (executor, runtime, editor)
}

#[library_benchmark]
#[bench::after_history(setup = session, teardown = finish)]
fn undo_redo((executor, runtime, editor): Session) -> Session {
    executor.block_on(async {
        for _ in 0..CALLS {
            black_box(editor.undo(alice(), Focus::all()).await.expect("undoable"));
            black_box(editor.redo(alice(), Focus::all()).await.expect("redoable"));
        }
    });
    (executor, runtime, editor)
}

#[library_benchmark]
#[bench::after_history(setup = session, teardown = finish)]
fn reversals((executor, runtime, editor): Session) -> Session {
    let principal = PrincipalId::new("alice");
    executor.block_on(async {
        for _ in 0..CALLS {
            black_box(editor.reversals(principal.clone(), Focus::all()).await.expect("open"));
        }
    });
    (executor, runtime, editor)
}

#[library_benchmark]
#[bench::after_history(setup = session, teardown = finish)]
fn read_borrowed((executor, runtime, editor): Session) -> Session {
    let state: ManagedState<Bank> = editor.state();
    executor.block_on(async {
        for _ in 0..CALLS {
            black_box(state.read(|ledger| ledger.balance(HOUSE)).await.expect("open"));
        }
    });
    (executor, runtime, editor)
}

library_benchmark_group!(name = state, benchmarks = [commit, undo_redo, reversals, read_borrowed]);

main!(library_benchmark_groups = state);

/* === Tests === */
