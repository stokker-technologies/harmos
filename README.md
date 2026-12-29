<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/stokker-technologies/harmos/dev/assets/organization/logos/transparent-on-dark.svg">
    <img src="https://raw.githubusercontent.com/stokker-technologies/harmos/dev/assets/organization/logos/transparent-on-light.svg" width="140" alt="">
  </picture>
  <br>
  Harmos
</h1>

<p align="center">
  <b>Undo one change. Keep the rest.</b><br>
  A Rust runtime for engineering tools and instrument software: history, live data, background work and plugins.
</p>

<p align="center">
  <a href="https://github.com/stokker-technologies/harmos/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/stokker-technologies/harmos"></a>
  <a href="https://github.com/stokker-technologies/harmos/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/stokker-technologies/harmos/ci.yml?branch=dev&label=CI"></a>
  <a href="https://crates.io/crates/harmos"><img alt="crates.io" src="https://img.shields.io/crates/v/harmos"></a>
  <a href="https://pypi.org/project/harmos-sdk/"><img alt="PyPI" src="https://img.shields.io/pypi/v/harmos-sdk"></a>
  <a href="LICENSE"><img alt="Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue"></a>
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#plugins">Plugins</a> ·
  <a href="docs/tutorials/first-application.md">Tutorial</a> ·
  <a href="docs/index.md">Documentation</a>
</p>

Move a symbol, rename a net, then take back only the move:

```rust
let editor = runtime.state.as_principal(alice.clone());

editor.commit(MoveSymbol { symbol, to: Point::new(10, 45) }).await?;
editor.commit(RenameNet { net, to: NetName::parse("VCC") }).await?;

let moves = Focus::matching(move |change: &Transactions| change.symbol() == Some(symbol));
editor.undo(alice, moves).await?;
// The symbol is back where it was. The net is still called VCC.
```

The Rust examples use types from [Schematic](examples/schematic/), a small circuit editor built on Harmos.

## State

A change is a plain Rust value. It checks itself, applies itself and knows its inverse.

```rust
impl Transaction<Schematic> for MoveSymbol {
    type Error = SchematicError;

    fn check(&self, schematic: &Schematic) -> Result<(), SchematicError> {
        schematic.require_symbol(self.symbol)
    }

    fn apply(&self, schematic: &mut Schematic) {
        schematic.symbol_mut(self.symbol).position = self.to;
    }
}

impl Invertible<Schematic> for MoveSymbol {
    type Inverse = Self;

    fn inverse(&self, before: &Schematic) -> Self {
        Self { symbol: self.symbol, to: before.symbol(self.symbol).position }
    }
}
```

## Operations

Each kind of work states how long it may take, when to retry and how long it gets to stop.

```rust
const POLICY: OperationPolicy = OperationPolicy {
    timeout: Duration::from_secs(10),
    attempt_timeout: Duration::from_secs(2),
    cancellation_timeout: Duration::from_secs(1),
    retries: RetryPolicy::OnTransient {
        total_attempts: 3,
        backoff: Backoff::Fixed { delay: Duration::from_millis(100), jitter: Jitter::None },
    },
};
```

Results can arrive one by one. Cancelling waits until the work has really stopped.

```rust
let mut analysis = runtime.operations.download_protobuf::<AnalyzeSchematic>(request, buffer)?;
while let Some(finding) = analysis.next().await? {
    println!("{}", finding.text);
}
let result = analysis.join().await?;
// To stop early instead: analysis.cancel_and_settle().await?;
```

## Streams

Publish live measurements as typed rows. A slow reader is told what it missed.

```rust
runtime.streams.publish(NetVoltage { net, sampled_at_us, voltage_mv: 3_300 });

let mut voltage = runtime.streams.watch::<NetVoltage>();
while let Some(item) = voltage.next().await {
    match item {
        Item::Row(sample) => println!("{} mV", sample.value.voltage_mv),
        Item::Gap { missed } => println!("missed {missed} samples"),
    }
}
```

## Plugins

Extend your application from Rust, Python, C# or C++. A plugin runs in its own process, or as sandboxed WebAssembly.

```python
import asyncio

from google.protobuf.wrappers_pb2 import StringValue

from harmos import VISIBILITY_PUBLIC
from harmos.plugin import Catalog, Context, Plugin, operation


class Greeter:
    @operation("example.greet", request=StringValue, response=StringValue, visibility=VISIBILITY_PUBLIC)
    async def greet(self, context: Context, request: StringValue) -> StringValue:
        return StringValue(value=f"Hello, {request.value}")


plugin = Plugin(id="example", version="1.0.0", register=lambda ctx: ctx.register(Catalog(Greeter())))
asyncio.run(plugin.run("127.0.0.1:50051"))
```

| Language | Guide | Example |
| --- | --- | --- |
| Rust | [Rust SDK](docs/guides/sdks/rust.md) | [plugin.rs](sdk/rust/examples/plugin.rs) |
| Python | [Python SDK](docs/guides/sdks/python.md) | [plugin.py](sdk/python/examples/plugin.py) |
| C# | [C# SDK](docs/guides/sdks/csharp.md) | [Program.cs](sdk/csharp/examples/Plugin/Program.cs) |
| C++ | [C++ SDK](docs/guides/sdks/cpp.md) | [main.cpp](sdk/cpp/examples/plugin/main.cpp) |

## And

- **Recovery**: with durable storage, state and undo history come back after a crash. [→](docs/guides/state/recover-after-a-crash.md)
- **Storage**: save and query rows, objects and files. An in-memory backend is included; you bring the durable one. [→](docs/guides/storage/save-and-query.md)
- **Plugin management**: install, configure, restart and remove plugins while the application runs. [→](docs/guides/host/manage-plugins.md)
- **Remote access**: TLS, device pairing, health and diagnostics. [→](docs/guides/host/remote-access.md)
- **Simulation**: replay a workflow with the same seed and get the same run. [→](docs/guides/host/simulate.md)

## Install

| For | Install |
| --- | --- |
| **Application** | `cargo add harmos` |
| **Rust plugin or client** | `cargo add harmos --no-default-features` |
| **Python plugin** | `uv add harmos-sdk` |
| **C# or C++ plugin** | Not published yet; build from a checkout |

The runtime sits at the root of the crate (`harmos::Runtime`), the plugin SDK in `harmos::sdk`.
[Cargo features →](docs/reference/cargo-features.md)

Harmos is pre-1.0, so APIs, plugin contracts and stored data can change between releases. [Compatibility →](docs/reference/compatibility.md)

### Command-Line Tool

`harmos` exports the protocol, checks contracts and generates SDK bindings. Add it to your `mise.toml` and run `mise install`:

```toml
[tools]
"cargo:https://github.com/stokker-technologies/harmos" = { version = "tag:v0.1.46", crate = "harmos-cli", bin = "harmos" }
```

## Quick Start

Run the Schematic editor in your terminal:

```sh
git clone https://github.com/stokker-technologies/harmos.git
cd harmos/examples/schematic
cargo build -p schematic-sidecar
cargo run -p schematic-cli
```

It edits a circuit, asks a plugin for a route, undoes and redoes it, then saves and reopens the document:

```text
Placed R1 and U1, connected POWER, moved R1
Validation: 0 diagnostics
Applied route: [Point { x: 20, y: 20 }, Point { x: 60, y: 20 }, Point { x: 60, y: 40 }]
Undid and redid the route
Reopened: 2 symbols, 1 net, 3 route points
```

Read the [walkthrough](examples/schematic/cli/src/walkthrough.rs) next to the output. [About the example →](docs/getting-started/quickstart.md)

## Build

With [mise](https://mise.jdx.dev):

```sh
mise trust
mise install --locked
mise run prepare
mise run build
```

[Contributing](docs/guides/contributing.md) · [Architecture](docs/explanation/architecture.md) · [Releases](https://github.com/stokker-technologies/harmos/releases)

<sub>Built by [Stokker Technologies](https://stokkertechnologies.ch), [Apache-2.0](LICENSE).</sub>
