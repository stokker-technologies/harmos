# Harmos Rust SDK

[![crates.io](https://img.shields.io/crates/v/harmos)](https://crates.io/crates/harmos)
[![docs.rs](https://img.shields.io/docsrs/harmos)](https://docs.rs/harmos)

The `harmos` crate supplies the connection plumbing and native or WebAssembly
plugin carriers that [Harmos](https://github.com/stokker-technologies/harmos) products build their SDKs and
generated clients on. Host applications depend on
[`harmos-runtime`](https://crates.io/crates/harmos-runtime) instead.

## Install

```sh
cargo add harmos
```

Enable the `wasm` feature for WebAssembly guest plugins.

## Quick Start

Import shared values from `harmos`, client facilities from `harmos::client` and
plugin facilities from `harmos::plugin`. A plugin registers the host operations it
calls, then reads them through its context:

```rust
use harmos::plugin::{Context, HostOperation, Plugin, Registrar};

fn register(ctx: &mut Registrar<'_>) -> harmos::Result<()> {
    ctx.register(HostOperation::PluginsSettingsList)?;
    ctx.register(HostOperation::TimeGet)?;
    Ok(())
}

let plugin = Plugin::new("example", "1.0.0").register(register)?;

async fn observe(context: &Context) -> harmos::Result<()> {
    let settings = context.settings().list().await?;
    let now = context.now().await?;
    Ok(())
}
```

The [served plugin example](https://github.com/stokker-technologies/harmos/blob/dev/sdk/rust/examples/plugin.rs)
declares a typed setting and serves an operation end to end.

## Documentation

- [Rust SDK guide](https://github.com/stokker-technologies/harmos/blob/dev/docs/sdks/rust.md)
- [Product guide](https://github.com/stokker-technologies/harmos/blob/dev/docs/index.md)
- [Releases](https://github.com/stokker-technologies/harmos/releases)

## License

Apache-2.0
