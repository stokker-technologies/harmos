/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use support::{Change, HOUSE, alice, deposit, runtime, withdraw};
// Local Imports
use crate::state::support;
use harmos_runtime::{Error, state::Focus, state::Link, state::Position, state::Reversals};

/* === Private Functions === */

use super::undo::history;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_calls_share_the_async_history() {
    // Drive The Writer From A Thread Outside Any Async Context
    let runtime = runtime().await;
    let mine = runtime.state.as_principal(alice());
    let driven = mine.clone();
    let (taken, undone, restored, refused, answered, read) = tokio::task::spawn_blocking(move || {
        let taken = driven.blocking_commit(deposit(40)).unwrap();
        let undone = driven.blocking_undo(alice(), Focus::all()).unwrap();
        let restored = driven.blocking_redo(alice(), Focus::all()).unwrap();
        let refused = driven.blocking_commit(withdraw(100));
        let answered = driven.blocking_reversals(alice(), Focus::all()).unwrap();
        let read = driven.state().blocking_read(|ledger| ledger.balance(HOUSE)).unwrap();
        (taken, undone, restored, refused, answered, read)
    })
    .await
    .unwrap();

    // The Async Views See The Same Positions, State And Availability
    assert_eq!((taken.position, undone.position, restored.position), (Position(1), Position(2), Position(3)));
    assert!(matches!(refused, Err(Error::Rejected(_))));
    assert_eq!(history(&runtime).await, vec![taken.position, undone.position, restored.position]);
    assert_eq!(answered.value, Reversals { undoable: true, redoable: false });
    assert_eq!(answered.position, restored.position);
    assert_eq!((read.value, read.position), (40, restored.position));
    assert_eq!(support::balance(&runtime, HOUSE).await, 40);
    assert_eq!(mine.reversals(alice(), Focus::all()).await.unwrap().value, answered.value);

    // Stop
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_undo_with_nothing_done_appends_nothing() {
    // Undo An Empty History From A Plain Thread
    let runtime = runtime().await;
    let driven = runtime.state.clone();
    let refused = tokio::task::spawn_blocking(move || driven.blocking_undo(alice(), Focus::all())).await.unwrap();

    // Nothing Is Appended
    assert!(matches!(refused, Err(Error::NothingToUndo)));
    assert_eq!(runtime.state.applied(), Position::ORIGIN);

    // Stop
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_query_follows_commits_undo_and_redo() {
    // Commit, Undo And Redo From A Plain Thread, Then Follow The Changes Since The Start
    let runtime = runtime().await;
    let driven = runtime.state.as_principal(alice());
    let (changes, frontier) = tokio::task::spawn_blocking(move || {
        let taken = driven.blocking_commit(deposit(40)).unwrap();
        driven.blocking_undo(alice(), Focus::all()).unwrap();
        driven.blocking_redo(alice(), Focus::all()).unwrap();
        let changes: Vec<_> = driven.blocking_query::<Change>(Position::ORIGIN).map(Result::unwrap).collect();
        let later: Vec<_> = driven.blocking_query::<Change>(taken.position).map(Result::unwrap).collect();
        assert_eq!(later.len(), 2);
        (changes, driven.applied())
    })
    .await
    .unwrap();

    // Each Change Carries The Transaction Applied And What Caused It
    let applied: Vec<_> = changes.iter().map(|entry| (entry.position, entry.value.clone(), entry.metadata.link)).collect();
    assert_eq!(
        applied,
        vec![
            (Position(1), deposit(40), None),
            (Position(2), withdraw(40), Some(Link::UndoOf(Position(1)))),
            (Position(3), deposit(40), Some(Link::RedoOf(Position(1)))),
        ]
    );
    assert_eq!(frontier, Position(3));

    // Stop
    crate::support::app::stop(&runtime).await.unwrap();
}
