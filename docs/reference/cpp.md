# C++ API

What `harmos/harmos.hpp` contains. For how to use it, see [Write a Plugin in C++](../guides/sdks/cpp.md). It needs C++20.

| Namespace | Holds |
| --- | --- |
| `harmos` | Failures, policies, settings and other shared values |
| `harmos::plugin` | Everything for writing a plugin |

Options are plain structs, so you name the fields you set: `{.lane = sensor, .replay_safe = true}`.

## Plugin

```cpp
Plugin(std::string id, std::string version, std::function<void(Registrar &)> catalog, PluginOptions options);
```

| Member | What it does |
| --- | --- |
| `PluginOptions` | `lanes`, `on_stop`, `failure_mapper`, `transfer` |
| `run(address)` | Serves until the host stops the plugin. The address is optional |
| `start(address)` | Serves in the background and returns a `Listener` with `address`, `wait` and `close` |
| `declarations()` | Everything that was registered |

## What You Can Register

`Registrar::add` takes any of these:

| Type | Fields |
| --- | --- |
| `Operation<Request, Response>` | `id`, `visibility`, `handler`, and options `lane`, `policy`, `replay_safe`, `description`, `watch` |
| `Dependency<Operation<...>>` | An operation the plugin needs |
| `HostOperation` | A host operation the plugin needs |
| `Stream<Row>` | `id`, `description`, `producer` |
| `Observer<Row>` | `stream`, `sample` or `window`, `interval`, `interval_setting`, `window_setting`, `on_start`, `on_stop`, `strict` |
| `Collection` | `streams`, `observer`, and the same options |
| `DynamicObserver` | An observer whose row type is known only at run time |
| `harmos::SettingDeclaration` | A setting |
| `Descriptor<Message>` | A message that nothing else mentions |

`columns<Columns>(function)` turns a function that answers whole windows into the `window` field.

`Lane::serial(name)`, `Lane::concurrent(name, width)` and `Lane::unbounded(name)` create lanes.

## Context

| Member | What it does |
| --- | --- |
| `operation(operation, request, policy)` | Starts a call and returns a `Call` with `get` and `cancel` |
| `subscribe<Row>(stream, max_item_bytes)` | Reads a stream. `next()` returns a `StreamRow` or a `Gap`, or nothing at the end |
| `watch(operation, request, max_item_bytes)` | Reads the items of an operation |
| `settings()`, `state()`, `host()` | The plugin's settings, its saved state, everything else the host offers |
| `sleep(duration)`, `now()` | Wait, and the time, on the host's clock |
| `cancelled()` | Waits until the call is cancelled, and returns the reason |
| `wind_down_requested()` | Whether to finish soon |
| `invocation`, `attempt`, `sequence` | Which call this is, and the number of the sample |
| `scope()` | The text the caller attached |
| `set(value)`, `get<T>()` | Keep a value for this one call |

All of them block, so a handler reads from top to bottom.

## Errors

| Type | Meaning |
| --- | --- |
| `harmos::OperationError` | An operation failed. `kind`, `code`, `message`, `action`, `operation`, `retry`, or `value` for all of it |
| `harmos::TransportError` | The connection failed. `code` is the gRPC status |
