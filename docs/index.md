---
title: Harmos
description: A Rust runtime for engineering tools and instrument software, with history, live data, background work and plugins.
---

Harmos is a Rust library for engineering tools and instrument software. You describe your application's state, its work and
its data. Harmos keeps the history, runs the work, streams the measurements and hosts plugins written in Rust, Python, C# or
C++.

```rust
let editor = runtime.state.as_principal(alice.clone());

editor.commit(MoveSymbol { symbol, to: Point::new(10, 45) }).await?;
editor.commit(RenameNet { net, to: NetName::parse("VCC") }).await?;

let moves = Focus::matching(move |change: &Transactions| change.symbol() == Some(symbol));
editor.undo(alice, moves).await?;
// The symbol is back where it was. The net is still called VCC.
```

## Start Here

- **New to Harmos?** [Install it](getting-started/installation.md), then run the example application in the
  [Quickstart](getting-started/quickstart.md).
- **Writing an application?** Follow [Build Your First Application](tutorials/first-application.md), from an empty project to
  selective undo.
- **Writing a plugin?** Follow [Write Your First Plugin](tutorials/first-plugin.md), in the language you prefer.
- **Want the ideas first?** Read [How Harmos Works](explanation/how-harmos-works.md).

## What It Does

| | |
| --- | --- |
| **Change** | Edits are plain values that check themselves and know their inverse. [Define Changes](guides/state/define-changes.md) |
| **Undo** | Take back one kind of change and keep the rest. [Undo and Redo](guides/state/undo-and-redo.md) |
| **Recover** | With durable storage, state and undo history survive a crash. [Recover After a Crash](guides/state/recover-after-a-crash.md) |
| **Run** | Each kind of work states its deadline, its retries and how it stops. [Define an Operation](guides/work/define-an-operation.md) |
| **Stream** | Live rows for any number of readers; a slow one is told what it missed. [Publish Live Data](guides/work/publish-live-data.md) |
| **Store** | Objects, rows and files, with queries that run next to the data. [Save and Query](guides/storage/save-and-query.md) |
| **Extend** | Plugins in their own process, or sandboxed as WebAssembly. [Host Plugins](guides/host/host-plugins.md) |
| **Serve** | gRPC with TLS, device pairing, health and diagnostics. [Serve Clients](guides/host/serve-clients.md) |
| **Simulate** | The same seed gives the same run, on a virtual clock. [Simulate](guides/host/simulate.md) |

Harmos is open source under Apache-2.0. It is pre-1.0, so a release can change APIs, plugin contracts and stored data; see
[Compatibility](reference/compatibility.md).
