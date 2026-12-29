# Cargo Features

What the features of the `harmos` crate turn on. The minimum Rust version is 1.101.

| Feature | Default | Turns on |
| --- | --- | --- |
| `runtime` | Yes | The runtime at the root of the crate. Off for plugins |
| `grpc` | Yes | The server for [clients](../guides/host/serve-clients.md), with TLS and reflection |
| `fs` | Yes | Reading files from folders |
| `ftp` | Yes | Reading files from FTP servers |
| `ssh` | No | Reading files over SSH |
| `plugin-guest` | No | Running [WebAssembly plugins](../guides/plugins/webassembly.md) in the host |
| `simulation` | No | [Simulation](../guides/host/simulate.md), for tests |
| `wasm` | No | Compiling a plugin to WebAssembly |

`grpc`, `fs`, `ftp`, `ssh`, `plugin-guest` and `simulation` include `runtime`.

## Common Choices

| You are writing | `Cargo.toml` |
| --- | --- |
| An application | `harmos = "0.1.46"` |
| A plugin | `harmos = { version = "0.1.46", default-features = false }` |
| A WebAssembly plugin | `harmos = { version = "0.1.46", default-features = false, features = ["wasm"] }` |
| An application without a network server | `harmos = { version = "0.1.46", default-features = false, features = ["runtime"] }` |

Host and plugins need no matching features. Plugins started as programs work without `grpc` too.

## harmos-packaging

A separate crate for build scripts and release tools. It is [added from the
repository](../guides/host/manage-plugins.md#3-pack-a-plugin). Building bundles needs no feature.

| Feature | Turns on |
| --- | --- |
| `generate-proto` | Writing `.proto` files for your operations |
| `generate-python` | Writing Python bindings for them |
| `build-tools` | Building crates and watching files |
| `sidecar` | Building and starting plugin programs |
| `guest` | Turning a WebAssembly module into a plugin |
