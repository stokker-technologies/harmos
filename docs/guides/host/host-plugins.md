# Host Plugins

Start a plugin, use what it offers and deal with it when it stops. This page is for a host that always runs the same plugins.
If users install and remove them, use the [plugin manager](manage-plugins.md), which builds on the same parts.

## Choose Where It Runs

```rust
use harmos::plugin::grpc::{Managed, Placement};

// Harmos starts the program and ends it again.
let placement = Placement::Managed(Managed {
    executable: "plugins/thermometer".into(),
    arguments: Vec::new(),
    directory: None,
    environment: Default::default(),
});

// Somebody else runs the program; Harmos only connects.
let placement = Placement::Remote("http://192.168.1.20:53125".into());
```

A remote plugin keeps running when the host stops, and Harmos connects again when the network comes back. The connection is not
encrypted, so use it inside a network you trust.

## Say How Much It May Take

```rust
let settings = PlacementSettings {
    reconnect_delay: Duration::from_millis(100),
    stop_grace: Duration::from_secs(5),
    stream_window: NonZeroUsize::new(256).expect("a positive window"),
    interval_window: Duration::from_millis(100),
    interval_lag: Default::default(),
};
```

| Field | Meaning |
| --- | --- |
| `reconnect_delay` | The wait before connecting again |
| `stop_grace` | How long each step of stopping may take before the program is killed |
| `stream_window` | How many rows of each stream stay in memory |
| `interval_window` | How much time one message of samples covers. Longer is cheaper, shorter is sooner |
| `interval_lag` | How far a stream may fall behind before it is stopped. By default ten windows, three times in a row |

## Attach It

```rust
let plugin = runtime.attach_grpc(placement, settings).await?;
```

This returns when the plugin is ready. On the way, Harmos checks that every operation, message and stream the plugin declares fits
together. A plugin that does not pass is refused, and nothing of it becomes visible.

## Call It

A plugin's operation is called by its name, with an encoded request:

```rust
#[derive(harmos::sdk::Message)]
struct ConvertRequest {
    celsius: f64,
}

let request = ConvertRequest { celsius: 21.5 };
let reply = runtime.operations.call_encoded("thermometer.convert", request.encode_to_vec()).await?;
```

`encode_to_vec` comes from the `prost::Message` trait. Host and plugin have to agree on the message, so put its definition in a
crate or `.proto` file that both use.

## Watch Its Streams

```rust
let stream = runtime.streams.current_publication("thermometer.reading").ok_or("the plugin has no such stream")?;
let mut readings = stream.watch();
```

The plugin measures only while such a watch exists. Keep one for every stream you want to record.
[The tutorial](../../tutorials/first-plugin.md#2-create-the-host) shows how to decode the rows.

After a plugin was replaced by a version with other rows, take a new watch.

## Notice Problems

```rust
let mut status = plugin.status();
while status.changed().await.is_ok() {
    if let Some(failure) = &status.borrow().failure {
        eprintln!("the plugin has a problem: {failure}");
    }
}
```

- A **managed** plugin that ends stays ended. Attach it again to start a new one.
- A **remote** plugin is connected again on its own.
- Calls that were under way fail, and Harmos repeats only those that are safe to repeat.
- Samples from the time in between are lost and show up as a gap.

`plugin.activation()` tells you about the current run: its number, when it started, the process, and a checksum of the program.

## Stop It

```rust
plugin.stop("the user closed the bench").await?;
```

Harmos ends the streams, tells the plugin to clean up and waits for it to exit, up to `stop_grace` for each step. After that it
kills the process. `runtime.stop()` does the same for all plugins.

## Give Plugins Less Trust

- An operation is `Private`, `Protected` or `Public`. Plugins reach the public ones of the host and of other plugins; the host also
  reaches protected ones.
- Read `plugin.activation()` before you use a plugin: its `description` says who it claims to be and what it needs.
- For code you do not trust, run a [WebAssembly plugin](../plugins/webassembly.md). A separate process protects you from crashes,
  not from malice: it can do whatever its user account can.
