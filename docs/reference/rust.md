# Rust API

Where to find things in the `harmos` crate. Every type and function is on [docs.rs](https://docs.rs/harmos/latest/harmos/).
For how to use them, see the [guides](../guides/state/define-changes.md) and [Write a Plugin in Rust](../guides/sdks/rust.md).

## Runtime

Available with the default features.

| Path | Holds |
| --- | --- |
| `harmos::prelude` | What most applications import |
| `harmos::Runtime`, `Application`, `Setup` | Starting, describing and configuring an application |
| `harmos::state` | Changes, undo, focus, snapshots |
| `harmos::operations` | Declarations, policies, lanes, handlers |
| `harmos::streams` | Rows, watching, demand |
| `harmos::storage` | Storage manager, settings, queries, conformance tests |
| `harmos::backend` | The traits for [storage backends](../guides/storage/storage-backends.md) |
| `harmos::facade` | Requests and answers for calls through `runtime.for_call` |
| `harmos::plugin` | Attaching plugins, and the plugin manager |
| `harmos::guest` | WebAssembly plugins, with `plugin-guest` |
| `harmos::grpc` | The server for clients |
| `harmos::services` | Services, status and diagnostics |
| `harmos::simulation` | Simulation, with `simulation` |
| `harmos::catalog` | Harmos's own operations, to register in an application |

`harmos::prelude` brings its own `Result`. Add `use std::result::Result;` where you want the standard one.

## Plugins

In `harmos::sdk`, available with every set of features.

| Type | Holds |
| --- | --- |
| `plugin::Plugin` | `id`, `version`, `catalog`, `lanes`, `transfer`, `on_stop`, `failure_mapper`, `remote`. `run`, `start`, `declarations` |
| `plugin::Operation` | `id`, `visibility`, `description`, `lane`, `policy`, `replay_safe`, `handler` |
| `plugin::Stream` | `id`, `description`, `producer` |
| `plugin::Observer` | `sampler`, `interval`, `interval_setting`, `window_setting`, `on_start`, `on_stop`, `strict` |
| `plugin::Collection` | The same, for one function that fills several `streams` |
| `plugin::Lane` | `serial`, `concurrent`, `unbounded` |
| `plugin::Dependency` | An operation that the plugin needs |
| `plugin::HostOperation` | The operations a host offers to plugins |
| `plugin::Context` | See below |
| `Message` | Derive it for requests, answers and rows. `#[harmos(tag = 1)]` sets a field number |
| `Error` | `failure`, `other`, and to read one: `kind`, `code`, `message`, `action`, `operation`, `retry` |
| `wasm::Registration` | The entry of a WebAssembly plugin, with `wasm` |

### Context

| Method | What it does |
| --- | --- |
| `operation`, `operation_with` | Calls an operation; the second takes a policy for this call |
| `subscribe`, `watch` | Read a stream, or the items of an operation |
| `settings`, `state`, `host` | The plugin's settings, its saved state, everything else the host offers |
| `sleep`, `now` | Wait, and the time, on the host's clock |
| `cancelled`, `wind_down_requested` | Whether to stop, or to finish soon |
| `sequence` | The number of the sample, in an observer |
| `scope` | The text the caller attached |
| `set`, `get` | Keep a value for this one call |

## Clients

`harmos::sdk::Client` calls the gRPC services of an application. Create one with `Client::connect(address, settings)` and
`ClientSettings::for_storage(transfer, retained_bytes)`, which limits how much memory answers may take. Most products
[generate a typed client](command-line.md) on top of it.
