# Write a Plugin in Rust

What you need beyond [the tutorial](../../tutorials/first-plugin.md): messages, errors, calls to others, and state that survives a
crash. The plugin side of Harmos lives in `harmos::sdk`; [Rust API](../../reference/rust.md) lists it.

## Set Up

```sh
cargo new thermometer
cd thermometer
cargo add harmos --no-default-features
```

Without the default features, the crate has only what a plugin needs and compiles quickly.

## Describe Messages

Derive `Message` on a struct with named fields:

```rust
#[derive(Message)]
struct Reading {
    #[harmos(tag = 1)]
    celsius: f64,
    #[harmos(tag = 3)]
    channel: Option<u32>,
}
```

Fields are numbered in order, from 1. Other programs find a field by its number, so set `tag` once you have released a message,
and never use a number again for something else.

For enums, maps and `oneof`, write a `.proto` file and generate the type.

## Report an Error

An error of any type becomes a permanent failure:

```rust
let text = std::fs::read_to_string(path).map_err(Error::other)?;
```

To tell the caller more, say what kind it is, give it a code and say what to do:

```rust
return Err(Error::failure(
    Classification::Transient,
    "sensor_busy",
    "the sensor is measuring",
    "try again in a second",
));
```

A `Transient` failure may be retried by the host. For your own error type, set `failure_mapper` on the plugin once instead of
converting at every place.

## Call the Host or Another Plugin

By name, with JSON:

```rust
let reply = context.operation(untyped("meter.read_voltage", json!({ "channel": 1 }))).await?;
```

Or typed, which is checked when the plugin starts. Describe the operation, then declare that you need it:

```rust
impl OperationRequest for ReadVoltage {
    type Response = Voltage;
    const ID: &'static str = "meter.read_voltage";
}

ctx.register(Dependency::<ReadVoltage>::new())?;

let voltage = context.operation(ReadVoltage { channel: 1 }).await?;
```

Wait with `context.sleep` and read the time with `context.now` instead of using your own clock, so that a test can control the
time. Declare `HostOperation::TimeSleep` and `HostOperation::TimeGet` for that.

## Run One Thing at a Time

A device that takes one command at a time gets a lane:

```rust
let sensor = Lane::serial("sensor");
let calibrate = Operation {
    lane: Some(sensor.clone()),
    replay_safe: true,
    ..Operation::new("thermometer.calibrate", Visibility::Public, calibrate)
};
let plugin = Plugin {
    lanes: vec![sensor],
    ..Plugin::new("thermometer", "0.1.0", |ctx| ctx.register(calibrate))?
};
```

`replay_safe` says that the host may repeat the operation after a lost connection.

## Keep State

Remember something across a crash, such as an output you switched on and must switch off again. Declare
`HostOperation::PluginsStateGet` and `HostOperation::PluginsStatePut`:

```rust
let state = context.state();
let mut session: Session = state.get().await?;
session.output_on = true;
state.put(&session).await?;
```

`put` returns once the host has saved it. Save before you touch the device, then you can always clean up. This needs a host with a
[plugin manager](../host/manage-plugins.md).

## Clean Up

```rust
let plugin = Plugin {
    on_stop: vec![Box::new(|| close_port())],
    ..plugin
};
```

The host waits for these functions before it ends the process.

## Test It Alone

`plugin.declarations()` checks everything you registered without starting anything, which makes a good first test. To call the
plugin in a test, start the [host of the tutorial](../../tutorials/first-plugin.md#2-create-the-host).
