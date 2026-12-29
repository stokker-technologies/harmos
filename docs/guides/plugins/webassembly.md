# Compile a Plugin to WebAssembly

A plugin in Rust can run inside the host instead of as a separate program. It ships as one file for every operating system, and
it can reach nothing that the host does not hand to it.

Choose it for calculations and rules. A plugin that talks to a device, opens files or uses a C library has to stay a program of
its own.

| | Program | WebAssembly |
| --- | --- | --- |
| Languages | Rust, Python, C#, C++ | Rust |
| Operations | Yes | Yes |
| Streams | Yes | No |
| Files, network, devices | Yes | No |
| Builds needed | One per operating system | One |

## 1. Set Up the Crate

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
harmos = { version = "0.1.46", default-features = false, features = ["wasm"] }
```

```sh
rustup target add wasm32-unknown-unknown
```

## 2. Export the Plugin

There is no `main`. The host asks for the plugin through one function, in `src/lib.rs`:

```rust
use harmos::sdk::plugin::{Context, Operation, Plugin};
use harmos::sdk::wasm::Registration;
use harmos::sdk::{Message, Result, Visibility};

#[derive(Message)]
struct ConvertRequest {
    celsius: f64,
}

#[derive(Message)]
struct ConvertResponse {
    fahrenheit: f64,
}

async fn convert(_: &Context, request: ConvertRequest) -> Result<ConvertResponse> {
    Ok(ConvertResponse { fahrenheit: request.celsius * 9.0 / 5.0 + 32.0 })
}

#[unsafe(no_mangle)]
pub fn harmos_register() -> Registration {
    let convert = Operation::new("thermometer.convert", Visibility::Public, convert);
    let plugin = Plugin::new("thermometer", "0.1.0", |ctx| ctx.register(convert)).expect("a valid plugin");
    Registration::new(plugin)
}
```

`Registration` has more fields: `capacity` for calls at the same time, and `on_initialize` for a function that receives the
host's configuration.

```sh
cargo build --release --target wasm32-unknown-unknown
```

## 3. Turn It Into a Component

The compiler writes a plain module. One more step adds the plugin's description, so that a host can check it before running it:

```rust
let module = std::fs::read("target/wasm32-unknown-unknown/release/thermometer.wasm")?;
std::fs::write("thermometer.component.wasm", harmos_packaging::componentize(&module)?)?;
```

This needs the `guest` feature of [harmos-packaging](../host/manage-plugins.md#3-pack-a-plugin).

## 4. Load It in the Host

Turn on the `plugin-guest` feature of `harmos` in the host. Guests need a [plugin manager](../host/manage-plugins.md) and a memory
budget for preparing their messages:

```rust
let runtime = Runtime::<Station>::start_with((), (), |setup| {
    setup.settings().plugins(manager.clone()).operation_settings(harmos::operations::Settings {
        preparation_bytes: Some(count(32 * 1024 * 1024)),
        ..Default::default()
    });
}).await?;
let runtime = Arc::new(runtime);
manager.start(&runtime).await?;
```

Then load the file:

```rust
use harmos::config::PluginSettings;
use harmos::guest::Host;
use harmos::operations::Lane;

let component = std::fs::read("thermometer.component.wasm")?;
let loaded = Host::new(&runtime)?.load(&component)?;
runtime.plugin.register_guest(loaded, PluginSettings::default(), Lane::default()).await?;
runtime.plugin.initialize().await?;
```

Its operations are now [called](../host/host-plugins.md#call-it) like those of any other plugin.

`PluginSettings` says what the plugin may use. `host_operations` lists the host operations it may call, `configuration` is passed
to `on_initialize`, and `encoding_memory_bytes` limits its messages.

The [Schematic guest](../../../examples/schematic/guest) is a complete plugin built this way.
