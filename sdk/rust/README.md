# Harmos

[![crates.io](https://img.shields.io/crates/v/harmos)](https://crates.io/crates/harmos)
[![docs.rs](https://img.shields.io/docsrs/harmos)](https://docs.rs/harmos)

**Build stateful Rust applications with history, live data and plugins.**

[Harmos](https://github.com/stokker-technologies/harmos) brings managed state, undo,
recovery, background work and typed streams into one runtime. This crate holds that
runtime and the SDK for Rust plugins and clients.

## Install

| Use | Install |
| --- | --- |
| Application | `cargo add harmos` |
| Rust plugin or client | `cargo add harmos --no-default-features` |
| WebAssembly guest plugin | `cargo add harmos --no-default-features --features wasm` |

The default features include the runtime. Plugins and clients only need
`harmos::sdk`, so turn the default features off or they compile the whole runtime.

| Feature | Enables |
| --- | --- |
| `runtime` | The application runtime at the crate root; on by default. |
| `grpc` | External host gRPC listener, reflection and TLS; on by default. |
| `fs`, `ftp` | File and FTP sources; on by default. |
| `ssh` | SSH sources. |
| `plugin-guest` | Hosting WebAssembly guest plugins. |
| `simulation` | Deterministic runtime simulation. |
| `wasm` | Writing WebAssembly guest plugins with `harmos::sdk`. |

## Applications

Import the runtime from the crate root, such as `harmos::Runtime`, `harmos::state`
and `harmos::prelude`. The
[Schematic example](https://github.com/stokker-technologies/harmos/tree/dev/examples/schematic)
is a complete application.

## Plugins and Clients

Import shared values from `harmos::sdk`, client facilities from `harmos::sdk::client`
and plugin facilities from `harmos::sdk::plugin`. A plugin registers the host
operations it calls, then reads them through its context:

```rust
use harmos::sdk::plugin::{Context, HostOperation, Plugin, Registrar};

fn register(ctx: &mut Registrar<'_>) -> harmos::sdk::Result<()> {
    ctx.register(HostOperation::PluginsSettingsList)?;
    ctx.register(HostOperation::TimeGet)?;
    Ok(())
}

let plugin = Plugin::new("example", "1.0.0", register)?;

async fn observe(context: &Context) -> harmos::sdk::Result<()> {
    let settings = context.settings().list().await?;
    let now = context.now().await?;
    Ok(())
}
```

The [served plugin example](https://github.com/stokker-technologies/harmos/blob/dev/sdk/rust/examples/plugin.rs)
declares a typed setting and serves an operation end to end.

## Upgrading a Plugin

Up to 0.1.45, `harmos` held only the SDK. In a plugin or client:

1. Set `default-features = false` on the `harmos` dependency.
2. Change `harmos::` imports to `harmos::sdk::`, such as `harmos::sdk::plugin::Plugin`.
3. Regenerate Rust bindings with the matching `harmos` command-line tool.

Applications on `harmos-runtime` keep working. To move to this crate, change the
dependency to `harmos` and `harmos_runtime::` to `harmos::`.

## Documentation

- [Rust SDK guide](https://github.com/stokker-technologies/harmos/blob/dev/docs/guides/sdks/rust.md)
- [Product guide](https://github.com/stokker-technologies/harmos/blob/dev/docs/index.md)
- [Releases](https://github.com/stokker-technologies/harmos/releases)

## License

Apache-2.0
