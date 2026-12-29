# How Harmos Works

The whole library in five minutes: what belongs to your application, what Harmos does for it, and how the parts fit together.

## You Describe, Harmos Runs

An engineering tool has to do many things at once. It keeps a document, talks to instruments, draws live measurements, runs long
calculations and hosts extensions, and the user expects to undo a mistake at any moment. Most of the code for that is the same in
every tool, and hard to get right: queues, deadlines, retries, crash recovery, slow readers.

With Harmos you write the part that is yours, as plain values and functions. The **runtime** does the rest.

```d2 title="One Runtime Inside Your Application" pad=16
direction: right
app: Your Application
runtime: Runtime {
  grid-columns: 2
  state: State
  operations: Operations
  streams: Streams
  storage: Storage
}
plugins: Plugins
clients: Clients
app -> runtime: "calls"
plugins <-> runtime: "gRPC"
clients <-> runtime: "gRPC"
```

Harmos is a library. There is no server to install: your application starts the runtime, uses it and stops it.

## Four Kinds of Things

Almost everything in an application is one of these. Choosing the right one is most of the design.

| | It is | Example | Afterwards |
| --- | --- | --- | --- |
| [State](state-and-history.md) | What is true now | Channel 1 is set to 3.3 V | Kept, with its history, and can be undone |
| [Operation](operations.md) | Work that takes time and can fail | Read a voltage | Gives one answer |
| [Stream](streams.md) | What is happening | 1,000 readings a second | Passes by, unless somebody records it |
| [Storage](storage.md) | What was saved | Yesterday's measurement | Stays, and can be queried |

A click on "Measure" may touch all four. An operation reads the instrument, the readings arrive on a stream, a consumer saves
them, and a change notes in the state that the measurement exists.

## Extensions and Clients

[Plugins](plugins.md) add operations and streams from outside. A plugin is usually a separate program, in the language that suits
it, so a crash stays in the plugin.

Clients come in the other direction. Scripts and dashboards call the operations you made public, over gRPC. Plugin or client, an
operation behaves the same whoever calls it: same checks, same deadline, same errors.

## What Harmos Leaves to You

- **The user interface.** Harmos has none and does not care which you use.
- **Where data goes.** It ships storage in memory. For a disk or a database, you provide a
  [backend](../guides/storage/storage-backends.md).
- **How much is allowed.** Memory, queue lengths and page sizes depend on your product, so you set them.
- **Who may do what.** Harmos checks identities you hand it. The rules are yours.

## The Same Run Twice

Changes contain no clocks and no random numbers, and all waiting goes through the runtime's clock. So the runtime can swap that
clock for a virtual one and [simulate your application](../guides/host/simulate.md): the same seed gives the same order of events
and the same result. Crash recovery rests on the same property.

## Next

- [Build Your First Application](../tutorials/first-application.md) uses state, changes and undo.
- [Architecture](architecture.md) shows the crates and who depends on whom.
