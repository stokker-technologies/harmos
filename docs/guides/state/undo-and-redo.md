# Undo and Redo

Take back one person's change, or one kind of change, and leave everything else as it is.

## Undo

Commit as somebody, then undo for that same principal:

```rust
let alice = PrincipalId::new("alice");
let panel = runtime.state.as_principal(alice.clone());
panel.commit(SetVoltage { channel: 1, millivolts: 5_000 }).await?;

runtime.state.undo(alice.clone(), Focus::all()).await?;
```

Undo finds Alice's latest change that is still in effect and commits its inverse. Changes other people made since then stay.
A change that was committed without a principal cannot be undone.

## Narrow It Down

A **focus** picks which changes count. Undo skips the others:

```rust
let voltages = Focus::matching(|change| matches!(change, Change::SetVoltage(_)));
runtime.state.undo(alice.clone(), voltages).await?;
```

Give each view of your application its own focus. A schematic editor can undo moves on the canvas and names in the property
panel, from one history.

## Redo

```rust
runtime.state.redo(alice.clone(), Focus::all()).await?;
```

Redo runs the original change again. A new change by the same principal clears what they could redo; other people's changes do
not.

## Enable the Buttons

Ask what is possible before you offer it:

```rust
let available = runtime.state.reversals(alice.clone(), Focus::all()).await?.value;
undo_button.set_enabled(available.undoable);
redo_button.set_enabled(available.redoable);
```

## When It Is Refused

Undo and redo are ordinary changes, so `check` runs again. The state may have moved on in a way that no longer allows them.

| Error | What it means |
| --- | --- |
| `UndoConflict` | The inverse no longer passes `check`: the channel it would set was removed, for example |
| `RedoConflict` | The original change no longer passes `check` |
| `NothingToUndo` | No change of this principal matches the focus, or a [barrier](define-changes.md#say-how-to-undo-it) is in the way |
| `NothingToRedo` | Nothing was undone, or a newer change cleared it |

In every case the state is unchanged.

[State and History](../../explanation/state-and-history.md) explains why undo adds to the history instead of removing from it.
