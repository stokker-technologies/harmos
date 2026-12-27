# Harmos

[![Release](https://img.shields.io/github/v/release/stokker-technologies/harmos)](https://github.com/stokker-technologies/harmos/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/stokker-technologies/harmos/ci.yml?branch=dev&label=CI)](https://github.com/stokker-technologies/harmos/actions/workflows/ci.yml)
[![Nightly](https://img.shields.io/github/actions/workflow/status/stokker-technologies/harmos/nightly.yml?branch=dev&label=Nightly)](https://github.com/stokker-technologies/harmos/actions/workflows/nightly.yml)
[![crates.io](https://img.shields.io/crates/v/harmos)](https://crates.io/crates/harmos)
[![PyPI](https://img.shields.io/pypi/v/harmos-sdk)](https://pypi.org/project/harmos-sdk/)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/stokker-technologies/harmos/dev/assets/organization/logos/transparent-on-dark.svg">
  <img src="https://raw.githubusercontent.com/stokker-technologies/harmos/dev/assets/organization/logos/transparent-on-light.svg" height="256" alt="Harmos Logo">
</picture>

[Install](#install) · [Quick Start](#quick-start) · [SDKs](#sdks) · [Examples](docs/examples.md) · [Documentation](docs/index.md) · [Releases](https://github.com/stokker-technologies/harmos/releases)

**Build stateful Rust applications with history, live data and plugins.**

Harmos brings managed state, undo, recovery, background work and typed streams
into one runtime. Use it for engineering tools and instrument hosts where
changes must be explainable and work must stop cleanly.

Move a diagram symbol, rename a connection, then undo only the move:

```rust
let editor = runtime.state.as_principal(alice.clone());

let movement = MoveSymbol { symbol, to: Point::new(10, 45) };
let rename = RenameNet { net, to: NetName::parse("VCC") };
editor.commit(movement).await?;
editor.commit(rename).await?;

let selection = Focus::matching(move |change: &Transactions| {
    change.symbol() == Some(symbol)
});
editor.undo(alice, selection).await?;
// The symbol returns to its previous position. The connection remains VCC.
```

This excerpt uses the application-defined types in [Schematic](examples/schematic/).
Your application defines each change; Harmos manages its accepted history.

## Features

- **Managed State**: Apply typed transactions, inspect history and scope undo or redo to selected changes.
- **Operations and Services**: Define requests and streams with explicit timeout, retry and cancellation policies, including typed final responses from cooperative cancellation; keep resources with the work that owns them.
- **Streams and Storage**: Capture bounded live measurements and supply adapters for history, snapshots and streams.
  Query rows with [scale, offset and containment transforms](docs/guides/storage.md#expression-transforms),
  [shared percentiles, box summaries and bounded preview envelopes](docs/guides/storage.md#statistics-transforms).
  Retain [scope-qualified evidence cuts across restarts](docs/guides/storage.md#object-and-scoped-deletion)
  and observe compound writes and columnar sample appends at complete watch frontiers.
  Run [storage operations during preparation](docs/guides/storage.md#storage-before-full-startup) or offline maintenance before full startup.
- **Crash Recovery**: Reconstruct host state and undo history from bounded snapshot segments and journal replay; retain plugin history with its written definitions.
- **WebAssembly Guests** [`plugin-guest`]: Extend an application with grants, fuel and memory limits enforced by the Wasmtime boundary.
- **gRPC Plugin Placement**: Invoke managed or remote gRPC plugins, capture their streams and drive plugin waits and observers from the host clock or [a scoped unit's clock](docs/project/architecture.md#scoped-plugin-bindings).
- **Explicit Visibility**: Every operation call is scheduled by the host. Private operations admit their owning plugin, Protected operations remain host/owner callable, and Public operations admit declared peers and clients.
- **[Plugin Management](docs/guides/plugin-manager.md)**: Persist settings and revisioned plugin recovery state, and manage native or WebAssembly plugin entries.
- **Access and Host Status**: Compose library-owned TLS listeners, durable pairings, live trust rotation, contributed health and redacted diagnostics; see [Access and Host Status](docs/guides/access-status.md).
- **gRPC Interfaces** [`grpc`]: Declare product wrappers over native operations and generate product client contracts.
- **Simulation** [`simulation`]: Exercise supported workflows with repeatable seeds.

## Install

Harmos is a set of Rust libraries with SDKs for plugins in other languages. Add
the parts your application needs:

| Use | Package | Install |
| --- | --- | --- |
| Application | [`harmos`](https://crates.io/crates/harmos) | `cargo add harmos` |
| Rust plugin or client | [`harmos`](https://crates.io/crates/harmos) | `cargo add harmos --no-default-features` |
| Python plugin | [`harmos-sdk`](https://pypi.org/project/harmos-sdk/) | `uv add harmos-sdk` |
| C# and C++ plugins | `Harmos`, `Harmos::Cpp` | Not published yet; build from a checkout |

`harmos::Runtime`, `harmos::state` and the rest of the runtime sit at the top of
the crate; `harmos::sdk` holds plugin authoring and clients. The SDK works without
the runtime, so plugins and clients turn the default features off to leave it out.
Runtime features such as `plugin-guest` and `simulation` are listed in the
[product guide](docs/index.md#cargo-features). `harmos-runtime` is the same runtime
as its own crate, and applications that already depend on it keep working.

### Command-Line Tool

The `harmos` command exports the protocol, checks product contracts and generates
SDK bindings. Install a tagged version with [mise](https://mise.jdx.dev) by adding
it to your project's `mise.toml`:

```toml
[tools]
"cargo:https://github.com/stokker-technologies/harmos" = { version = "tag:v0.1.45", crate = "harmos-cli", bin = "harmos" }
```

```sh
mise install
harmos --help
```

## Quick Start

The Schematic editor example runs the whole workflow in a terminal: it edits a
diagram through host transactions, asks a plugin to validate and route it, undoes
and redoes changes, then saves and reopens the document.

```sh
git clone https://github.com/stokker-technologies/harmos.git
cd harmos/examples/schematic
cargo build -p schematic-sidecar
cargo run -p schematic-cli
```

It ends with `Reopened: 2 symbols, 1 net, 3 route points`. Read the
[walkthrough](examples/schematic/cli/src/walkthrough.rs) alongside the output, and
see [Schematic](docs/schematic.md) for the WebAssembly guest variant.

## SDKs

| Language | Guide | Examples |
| --- | --- | --- |
| Rust | [Rust SDK](docs/sdks/rust.md) | [plugin](sdk/rust/examples/plugin.rs) |
| Python | [Python SDK](docs/sdks/python.md) | [client](sdk/python/examples/client.py), [plugin](sdk/python/examples/plugin.py) |
| C# | [C# SDK](docs/sdks/csharp.md) | [plugin](sdk/csharp/examples/Plugin/Program.cs) |
| C++ | [C++ SDK](docs/sdks/cpp.md) | [plugin](sdk/cpp/examples/plugin/) |

Products own their author-facing SDKs and generated clients. Harmos supplies the
plugin carriers, shared messages and connection helpers those SDKs build on, and
each SDK includes an importable fixture for
[layered SDK conformance](docs/project/tooling.md#conformance-for-a-layered-sdk).

### Rust

Plugin carriers and generated product clients use `harmos::sdk` for shared messages,
connection plumbing and internal authoring helpers. Products generate client resources
from their own descriptors; Harmos has no host-client resource root. See the
[Schematic client](examples/schematic/protocol/examples/client.rs) and the
[reference product fixture](tools/conformance/src/product.rs). Plugin contexts keep
time, own settings, own invocation controls and admitted discovery on the plugin carrier.
The [served plugin example](sdk/rust/examples/plugin.rs) declares a typed setting default
and reads its calling entry through `Context::settings`. With managed recovery storage,
`Context::state()` supplies a typed protobuf handle: declare `PluginsStateGet` and
`PluginsStatePut`, call `get::<T>()`, then `put(&intent)` before an external effect.
Put compares the observed revision and returns only after durable journal flush.
After undoing the effect, `clear()` removes its stored intent while retaining the
revision; entry removal retires the state. The host configures `PluginManagerSettings.state.max_bytes`.
Host applications use the runtime at the root of `harmos` for state, storage,
managed or remote gRPC placement and optional guest hosting.
Assemble with `Builder::new(origin)`, register catalogs, then call `start()` and
end with `Runtime::stop()`. `builder.run(stop_request)` starts, waits for the
product's stop-request future and stops.
See the [product guide](docs/index.md#cargo-features) for crate boundaries.
Native calls bind `runtime.for_call(&ctx)`, then select `storage()`, `streams()`,
`plugins()`, `time()`, `settings()`, `status()` or `invocations()`. Each call uses its registered
operation policy and retains typed payloads without encoding. See the
[product guide](docs/index.md) for call contexts and storage-only assembly.

Host operations, state catalogs and record registries are values; data shapes use
field-reading derives. See [Native Operation Values](docs/index.md#native-operation-values).

Portable messages support standard Rust maps with deterministic key ordering
and bounded decoding, plus root optional payloads that preserve value presence. The [message guide](docs/index.md)
describes their repeated key/value entry representation.

`harmos-storage` ships a process-lifetime memory backend, manager and backend contracts.
A runtime selects memory storage automatically unless setup registers a product backend.
`harmos-query` executes Arrow scans, transforms, time merges and reductions below storage;
products register their own durable primary and recovery backends.
See [Storage Interfaces](docs/guides/storage.md) for native APIs, backend obligations, bounded pages and retained-cut query examples.
Applications expose their own wire operations over private native storage.
Applications can expose resumable unary file productions and bounded content ranges through product operations.
Hosts can register [application-owned immutable content](docs/guides/storage.md#application-owned-content)
for those ranged reads without copying it into library persistence.

Structured operation and storage tracing supports performance investigation;
applications control collection. See [Performance](docs/index.md#performance).

The [Schematic walkthrough](examples/schematic/cli/src/walkthrough.rs) covers
editing, plugin validation, undo/redo and save/reopen. Its
[document Save/Open](examples/schematic/app/src/document.rs) shows application-owned serialization,
while its runtime stories use the public memory adapter.
Its native plugin serves unary advice over gRPC; analysis and transfer streams run
in the host. The guest uses SDK builders with `harmos/wasm` and exposes unary transfer endpoints under its `benchmark` feature
for the [performance suites](docs/index.md#performance).

### Python

Install `harmos-sdk` (import `harmos`) for plugin carrier helpers. Applications
generate their own protobuf messages and own connection and authentication. Keep
generated clients matched to the application revision that produced them.

### C++

The C++20 SDK serves gRPC plugins with protobuf messages and builder values for
operations, streams and observers. See the [C++ SDK guide](docs/project/tooling.md#c-plugin-sdk)
for toolchain setup and managed or remote serving.

Clients take request content directly, own their transport context and project single-field
responses. Products generate their own client roots and keep wire packages internal;
Harmos retains the carrier and connection helpers used by those SDKs.
See [SDK Call Contracts](docs/project/architecture.md#sdk-call-contracts).

## Plugin Contracts

gRPC plugin contexts call operations by identifier with a JSON object. The host resolves the
served Protobuf contract and rejects unknown fields. Replies use Protobuf field names
(snake_case), include default-valued fields and represent absent optional fields as null.
Requests and replies are JSON objects; a message with a scalar JSON mapping uses
`{"value": ...}` instead of a scalar root.
The same invocation owns admission, retries, cancellation and deadlines:

```python
reply = await ctx.operation("example.radio.set", {"radio": "wifi", "state": "off"})
```

Python has one public generic operation call. Typed host resources remain available through
`ctx.host`; `ctx.now()` and `ctx.sleep()` delegate to its generated `ctx.host.time` resource.
Rust keeps typed request values and accepts `ctx.operation(harmos::sdk::untyped(id, payload))`
for `serde_json::Value` replies. C# offers `ctx.Operation(id, payload)` returning `JsonNode`
alongside typed declarations; the invocation's identifier is `OperationId`.
C++ offers `ctx.operation(id, harmos::json(text))` with Protobuf `Struct` objects.
All four SDKs take and return JSON objects for identifier-based calls.
Typed and identifier-based calls share `operation` in Rust and C++, `Operation` in C#,
and `operation` in Python. Rust accepts either a typed request or `untyped(id, payload)`.

Operation failures expose kind, code, message, action, operation and retry evidence
(`retryable`, `attempts`, `max_attempts`, `next_after_s`). Rust returns `Err(Error)`;
Python raises `OperationError`, C# throws `OperationException`, and C++20 throws
`harmos::OperationError`. Plugins can register one failure mapper; an unmapped
handler error becomes Permanent and retains the exception text and handler identity.
Native and WebAssembly Rust handlers share the same failure mapper and protobuf failure carrier.
Rust handlers preserve arbitrary application errors with `Error::other(error)`;
the plugin's mapper receives the original error for downcasting.

Plugin setting declarations carry their type in the default value's discriminator and
support inclusive bounds, allowed choices and required values. The host owns declaration validation and validates settings at admission. Saving invalid settings
returns an actionable InvalidArgument error naming the setting. Observer sampling demand
is acknowledged separately from the sample carrier: start and stop hooks acquire and
release resources on the first and last demand, and run again for the next sampling period.
Rust and C++ expose `on_start` / `on_stop`, Python uses observer decorator arguments of
the same names, and C# uses `onStart` / `onStop` registration arguments.

Hosts supply current capture identities with `runtime.streams.capture_resolver`, which
receives a stream ID and optional opaque scope and returns execution IDs. Each observer
window snapshots the sorted unique IDs; its child calls inherit the same snapshot.
Observer contexts expose `capturing_executions` in Rust, Python and C++, and
`CapturingExecutions` in C#. An absent capture resolver yields an empty list.

## Releases and Compatibility

[Releases](https://github.com/stokker-technologies/harmos/releases) attach
`harmos-proto-<version>.zip`, one `harmos-conformance-<version>-<platform>.zip|tar.gz`
per platform, `harmos-compliance-<version>.zip`, `harmos-docs-<version>.zip`,
`release.json` and `SHA256SUMS`.
The changelog is the release body; crates and language SDKs use their registries.
The mutable [Nightly](https://github.com/stokker-technologies/harmos/releases/tag/nightly)
adds `harmos-reports-<version>.zip`, fixed-name `benchmarks.json` and the
documentation archive when its independent build succeeds. Its notes record
coverage, benchmark regressions, suite results and the workflow link; failed suites
can accompany a published build.

Harmos is pre-1.0; public APIs and plugin contracts can change. Keep application
and plugin revisions aligned and review release notes before updating. Stored data
formats have no migrations. Managed recovery refuses changed host state types;
choose a fresh storage root for those product changes. Plugin history retains its
written definitions across shape changes and plugin removal. Wire compatibility
versions remain explicit.

Built-in operation contracts live in `harmos-operations`. Hosts register the explicit
`host_catalog()`, `lifecycle_catalog()`, `storage_catalog()`, `streams_catalog()` or
`builtins_catalog()` exports under `harmos::catalog`. Native storage request
and result types are exported under `harmos::facade::storage`.

## Contributing

Focused fixes, API feedback and useful examples are welcome. Read
[Contributing](docs/CONTRIBUTING.md) for setup, validation and pull requests, and
[Architecture](docs/project/architecture.md) before proposing architecture or
public API changes.

Harmos is built with the tools pinned in [`mise.toml`](mise.toml):

```sh
git clone https://github.com/stokker-technologies/harmos.git
cd harmos
mise trust
mise install --locked
mise run prepare
mise run build
```

`mise tasks` lists every task. Run targeted tasks locally; hosted CI and Nightly
provide full validation. The C++ SDK tasks are opt-in and need a C++20 compiler
and CMake:

```sh
mise run build -- --language cpp
mise run build -- --package harmos-conformance
mise run test -- --language cpp
```

The conformance tool lives in `tools/conformance`, build and generation tooling in
`tools/packaging` and tool configuration in `tools/config/`; see
[Repository Tooling](docs/project/tooling.md).

## About

Harmos is developed by [Stokker Technologies](https://stokkertechnologies.ch)
as a foundation for stateful applications, engineering workflows and managed
plugins. It is available under [Apache-2.0](LICENSE).
