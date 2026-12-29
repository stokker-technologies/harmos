# Manage Installed Plugins

Let users add, configure, switch off and remove plugins while the application runs. The **plugin manager** unpacks them, starts
them, checks their settings and starts them again when they crash.

It works from memory. Your application keeps the bundles and the settings, wherever it keeps its other data, and installs them at
every start.

## 1. Create the Manager

```rust
use harmos::plugin::manager::{Manager, PluginManagerSettings};

let manager = Manager::new(PluginManagerSettings {
    namespace: "station-plugins".into(),
    state: Default::default(),
    directory: data_directory.join("plugins"),
    target: "x86_64-unknown-linux-gnu".into(),
    placement: placement_settings(),
    bundle: Default::default(),
    entries: count(16),
    command_capacity: count(16),
    retained_cuts: count(64),
    watch_capacity: count(64),
    response_bytes: count(1024 * 1024),
})?;
```

| Field | Meaning |
| --- | --- |
| `namespace` | A name for this manager. [State that plugins keep](../sdks/rust.md#keep-state) is stored under it |
| `directory` | Where plugins are unpacked. The manager owns this folder and it can be deleted between runs |
| `target` | Which build of a plugin fits this machine |
| `placement` | The [placement settings](host-plugins.md#say-how-much-it-may-take) for every plugin |
| `bundle` | How large a bundle may be |
| the rest | How many plugins, waiting commands, readers and bytes to allow |

`count` is a small helper around `NonZeroUsize::new`.

## 2. Start It With the Runtime

```rust
let runtime = Runtime::<Station>::start_with((), (), |setup| {
    setup.settings().plugins(manager.clone());
}).await?;
let runtime = Arc::new(runtime);
manager.start(&runtime).await?;
```

## 3. Pack a Plugin

A plugin travels as a **bundle**: one file with the program and a description. Build it in your release script with the
`harmos-packaging` crate:

```rust
use harmos_packaging::bundle::{self, Identity, Source};

let program = std::fs::read("target/release/thermometer")?;
let bundle = bundle::build(
    Identity {
        name: "thermometer".into(),
        version: "0.1.0".parse()?,
        description: "Bench thermometer".into(),
        package: Default::default(),
    },
    &[Source { path: "thermometer", bytes: &program, executable: None }],
    Some(&["./thermometer".to_owned()]),
    Default::default(),
)?;
std::fs::write("thermometer.bundle", bundle.bytes())?;
```

The third argument is the command that starts the plugin. Every file gets a checksum, which the host checks when it installs the
bundle and again when it starts the program.

`harmos-packaging` is not on crates.io. Add it from the repository, at the same version as `harmos`:

```sh
cargo add harmos-packaging --git https://github.com/stokker-technologies/harmos --tag v0.1.46 --no-default-features
```

## 4. Install It

```rust
use harmos::plugin::manager::{Install, InstallSource, Management};

let entry = manager.install(Install {
    name: "thermometer".into(),
    source: InstallSource::Bundle(std::fs::read("thermometer.bundle")?),
    enabled: true,
    origin: String::new(),
    settings: Default::default(),
}).await?;
```

`settings` are the values the user saved last time; settings that are missing get their defaults. For a plugin on another
computer, use `InstallSource::Remote(url)`.

The plugin starts in the background, so several can start at once. Its entry tells when it is ready, or what went wrong:

```rust
let entry = manager.get(PluginsGetRequest { name: "thermometer".into(), at: None }).await?.entry;
```

The request types come from `harmos_protocol::host`.

## 5. Change It

| Method | What it does |
| --- | --- |
| `list`, `get`, `watch` | Show the plugins, one plugin, or every change |
| `set` | Switches a plugin on or off |
| `restart` | Ends it and starts it again |
| `delete` | Stops it and removes its files and settings |
| `settings_list`, `settings_set` | Read and save its [settings](../plugins/settings.md) |

An entry has a revision. Send the one you last read with every change. If somebody else was faster, the change is refused; read
again and decide again.

To install another version, delete the plugin and install the new bundle under the same name.

Saving settings does not restart the plugin. Restart it if it reads them only at the start.

## When a Plugin Crashes

A plugin from a bundle is started again, after a second at first and after at most a minute while it keeps crashing. A remote
plugin is connected again. In the meantime the entry is `Unavailable`, or `Offline` for a remote one, and its `failure` says
why. One failing plugin does not affect the others or the host.

## What Is Left to You

- **Who may do this.** The manager does whatever the application asks. Check the user's rights before.
- **An interface.** The manager has no network service. [Serve operations of your own](serve-clients.md) that call it.
- **Remembering.** Save the bundle, the settings and whether the plugin is on. `watch` reports every change.
