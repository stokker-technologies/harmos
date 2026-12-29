# State and History

Why Harmos records changes instead of just the current state, and what that gives you.

## Changes, Not Assignments

The state of an application is an ordinary Rust value. Nobody modifies it directly. Everything that happens to it is a **change**:
a small value such as `SetVoltage { channel: 1, millivolts: 3300 }`. The runtime takes one change at a time:

```d2 title="What a Commit Does" pad=16
direction: right
commit: Commit
check: Check
apply: Apply
journal: Journal
refused: Refused
commit -> check
check -> apply: "allowed"
check -> refused: "not allowed"
apply -> journal: "position 42"
```

Because changes go in one after the other, each gets a **position**, a number that only grows. A position answers "as of when?"
everywhere in Harmos: a read tells you its position, a watcher starts at one, and storage can say up to which one it is safe.

The list of all changes is the **journal**. The state is what you get by applying the journal from the start.

## Recovery Is Replay

That last sentence is also how recovery works. After a crash, the runtime takes the first state and applies the stored changes
again. This is why `apply` must depend only on the state and the change. If it read the clock, the second run would give another
result than the first.

Replaying a long history takes time. A **snapshot** saves the state, its undo history and its position, so that recovery starts
there.

## Applied and Stored

A commit has two moments. First the change is **applied** and everyone can see it. Shortly after, it is **stored** and survives a
crash. `commit` returns at the first, so the interface stays quick. Wait for the second with `wait_until_stored`, when somebody
relies on it.

If the application crashes in between, the last few changes are gone, but the state is still one that existed: never half a
change, never one change without those before it.

## Undo Adds, It Does Not Remove

Many editors keep a stack of old states and go back to the previous one. That works for one person with one window. As soon as two
people, or two views, work on the same document, going back one state also takes back what the others did.

In Harmos, undo commits a new change: the **inverse** of the one you want to take back.

| Position | Change | By |
| --- | --- | --- |
| 1 | Set channel 1 to 5 V | Alice |
| 2 | Set channel 2 to 12 V | Bob |
| 3 | Set channel 1 back to 3.3 V | Alice, undo of 1 |

Bob's change stays. Nothing disappears from the history, so you can always see what happened, including the undo.

There is a price. The inverse arrives in a state that has moved on, and may no longer fit it. Somebody may have removed the
channel. So the inverse passes the same `check` as any other change, and undo can be
[refused](../guides/state/undo-and-redo.md#when-it-is-refused). A clear refusal is better than a document that nobody intended.

This is also why every change must say how it is undone. Leaving it out would only be noticed when a user presses the button, so
the runtime refuses to start instead.

## Old Data and New Code

The journal outlives the version of the program that wrote it. Each entry carries the stored name of its type and a fingerprint of
its shape. If a new version meets a shape it does not know, it refuses to open the history rather than guess. You tell it
[how the old shape becomes the new one](../guides/state/define-changes.md#change-a-stored-type), and it converts entries as it
reads them. What was written is never rewritten.

## What Belongs in the State

Put in what the user would expect to undo, or to find again tomorrow: the document, the setup, the assignments. Leave out what
changes by itself, such as measurements and progress, which belong on a [stream](streams.md), and anything large, which belongs
in [storage](storage.md) with only a reference in the state.
