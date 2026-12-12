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
use support::{alice, bob, deposit, runtime};
// Local Imports
use crate::state::support;
use harmos_runtime::{Error, state::Focus, state::Position, state::Reversals};

/* === Private Functions === */

use super::undo::{available, history};

#[tokio::test]
async fn commits_undo_redo_and_new_history_update_availability() {
    // Start With Empty History
    let runtime = runtime().await;
    let mine = runtime.state.as_principal(alice());
    assert_eq!(available(&runtime, Focus::all()).await.value, Reversals { undoable: false, redoable: false });

    // Commit And Inspect Availability Without Appending
    let taken = mine.commit(deposit(40)).await.unwrap();
    let answered = available(&runtime, Focus::all()).await;
    assert_eq!(answered.value, Reversals { undoable: true, redoable: false });
    assert_eq!(answered.position, taken.position);
    available(&runtime, Focus::all()).await;
    assert_eq!(runtime.state.applied(), taken.position);

    // Undo Appends An Inverse And Enables Redo
    let undone = mine.undo(alice(), Focus::all()).await.unwrap();
    assert_eq!(undone.position, Position(2));
    assert_eq!(support::balance(&runtime, support::HOUSE).await, 0);
    assert_eq!(history(&runtime).await, vec![taken.position, undone.position]);
    assert_eq!(available(&runtime, Focus::all()).await.value, Reversals { undoable: false, redoable: true });

    // Redo Appends The Original Change
    let restored = mine.redo(alice(), Focus::all()).await.unwrap();
    assert_eq!(restored.position, Position(3));
    assert_eq!(support::balance(&runtime, support::HOUSE).await, 40);
    assert_eq!(available(&runtime, Focus::all()).await.value, Reversals { undoable: true, redoable: false });

    // A New Forward Commit Replaces The Redo Branch
    mine.undo(alice(), Focus::all()).await.unwrap();
    mine.commit(deposit(7)).await.unwrap();
    assert_eq!(available(&runtime, Focus::all()).await.value, Reversals { undoable: true, redoable: false });
    assert!(matches!(mine.redo(alice(), Focus::all()).await, Err(Error::NothingToRedo)));
    assert_eq!(support::balance(&runtime, support::HOUSE).await, 7);

    // Stop
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn random_histories_of_two_principals_match_per_principal_stacks() {
    // Drive Seeded Random Commits, Undos And Redos From Two Principals
    for seed in 1..=8u64 {
        let runtime = runtime().await;
        let principals = [alice(), bob()];
        let mut model: [(Vec<i64>, Vec<i64>); 2] = Default::default();
        let mut balance = 0;
        let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for _ in 0..200 {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            let who = (random % 2) as usize;
            let principal = principals[who].clone();
            let handle = runtime.state.as_principal(principal.clone());
            let (done, undone) = &mut model[who];
            match (random >> 8) % 3 {
                0 => {
                    let amount = 1 + ((random >> 16) % 50) as i64;
                    handle.commit(deposit(amount)).await.unwrap();
                    done.push(amount);
                    undone.clear();
                    balance += amount;
                }
                1 => match done.pop() {
                    Some(amount) => {
                        handle.undo(principal.clone(), Focus::all()).await.unwrap();
                        undone.push(amount);
                        balance -= amount;
                    }
                    None => assert!(matches!(handle.undo(principal.clone(), Focus::all()).await, Err(Error::NothingToUndo))),
                },
                _ => match undone.pop() {
                    Some(amount) => {
                        handle.redo(principal.clone(), Focus::all()).await.unwrap();
                        done.push(amount);
                        balance += amount;
                    }
                    None => assert!(matches!(handle.redo(principal.clone(), Focus::all()).await, Err(Error::NothingToRedo))),
                },
            }

            // State And Availability Agree With The Model After Every Step
            assert_eq!(support::balance(&runtime, support::HOUSE).await, balance, "seed {seed}");
            for (index, principal) in principals.iter().enumerate() {
                let expected = Reversals {
                    undoable: !model[index].0.is_empty(),
                    redoable: !model[index].1.is_empty(),
                };
                assert_eq!(available_to(&runtime, principal.clone()).await, expected, "seed {seed}");
            }
        }

        // Undoing Everything Returns To The Start, Redoing Everything Returns Here
        for (index, principal) in principals.iter().enumerate() {
            let handle = runtime.state.as_principal(principal.clone());
            for _ in 0..model[index].0.len() {
                handle.undo(principal.clone(), Focus::all()).await.unwrap();
            }
        }
        assert_eq!(support::balance(&runtime, support::HOUSE).await, 0, "seed {seed}");
        for principal in &principals {
            let handle = runtime.state.as_principal(principal.clone());
            while handle.redo(principal.clone(), Focus::all()).await.is_ok() {}
        }
        let redone: i64 = model.iter().map(|(done, undone)| done.iter().chain(undone).sum::<i64>()).sum();
        assert_eq!(support::balance(&runtime, support::HOUSE).await, redone, "seed {seed}");

        // Stop
        crate::support::app::stop(&runtime).await.unwrap();
    }
}

async fn available_to(runtime: &harmos_runtime::Runtime<support::Bank>, principal: harmos_runtime::state::PrincipalId) -> Reversals {
    runtime.state.reversals(principal, Focus::all()).await.unwrap().value
}
