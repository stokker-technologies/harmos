# Architecture

How the repository is divided, which part owns what, and why. Read it before you change Harmos itself, together with the
[Design Rules](../reference/design-rules.md).

## The Crates

Each crate uses the ones below it in this table, never one above.

| Crate | Holds |
| --- | --- |
| `harmos` in `sdk/rust` | The runtime at its root and the plugin SDK in `harmos::sdk`. The only crate most people need |
| `harmos-runtime` | Runs everything: state, operations, streams, services, plugins, the gRPC server |
| `harmos-operations` | How an operation is declared, called and fails |
| `harmos-storage` | What a backend must do, the queue above it, and the backend in memory |
| `harmos-query` | Transforms and statistics on Arrow data. Knows nothing about storage |
| `harmos-domain` | Names, stored types, changes and positions. No threads, no files |
| `harmos-protocol` | The Protobuf messages between programs |

`harmos` without its runtime needs only `harmos-protocol`. So a plugin never compiles the runtime, and a model crate can use
`harmos-domain` without Arrow or async code. A test checks this, so a wrong dependency does not get in by accident.

The other languages have one package each, in `sdk/python`, `sdk/csharp` and `sdk/cpp`. They share the messages in `proto/`, not
Rust code.

## One Owner for Each Thing That Lives

Something that runs has to be started, watched and stopped by somebody. When two parts share that job, one of them gets it
wrong. In Harmos each has exactly one **manager**:

| Manager | Owns |
| --- | --- |
| State | The current state, its history and recovery |
| Operations | Which operations exist, and every running call |
| Streams | The windows, and who is watching |
| Storage | Writes on their way, open reads and unfinished files |
| Plugins | Processes, connections and what each plugin offers |
| gRPC | Listeners, certificates and pairings |
| Services | Everything that runs until the application stops, and its health |

The runtime starts and stops them in order. Code elsewhere asks a manager; it does not keep a second list.

Plain data needs no manager. That is why a function that only stores something is not one.

## The Library and the Product

Several products build on Harmos, and they want different things. The rule is that Harmos owns how something works and the product
owns what is allowed.

| Harmos | The product |
| --- | --- |
| Starts, checks, connects and stops plugins | Which plugins there are, where they come from, who may install them |
| Checks deadlines and retries | Which deadline is right |
| Limits memory and queues | How large the limits are |
| Defines what a backend must do | The database |
| Carries the caller's identity | Users, roles and rights |

This is why some settings have no default. A guess by the library would be wrong for half of its users and hard to notice.

## Declarations Instead of Discovery

Operations, changes, stored types and streams are registered by hand, in catalogs, before the runtime starts. Harmos does not
collect them through hidden registration. The catalog is one more line to write, but you can read it, test it and pass another
one. The runtime can check the whole set at once and refuse to start if something is missing or appears twice.

## Values Instead of Builders

Every public API takes values with named fields, and larger values are made from smaller ones:

```rust
let policy = OperationPolicy { timeout: Duration::from_secs(10), ..POLICY };
```

There are no chains of setters. A value can be stored, compared and passed on, and there is one way to write each thing. The
same style holds in all four languages.

## The Protocol Is the Contract

Host and plugins may come from different releases and languages. What they share is `proto/harmos/`, three packages:

| Package | Holds |
| --- | --- |
| `harmos.model.v1` | Messages that everybody uses |
| `harmos.host.v1` | What the host offers |
| `harmos.plugin.v1` | What a plugin offers, and the connection itself |

[Plugin Protocol](../reference/plugin-protocol.md) describes the connection. The numbered rules in
[behaviour.md](../../proto/harmos/plugin/v1/behaviour.md) say how both sides must behave, and a conformance tool in
`tools/conformance` checks every SDK against them.
The bindings are generated, never edited.
