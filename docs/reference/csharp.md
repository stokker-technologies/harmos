# C# API

What the `Harmos` library contains. For how to use it, see [Write a Plugin in C#](../guides/sdks/csharp.md). It targets .NET 10.

| Namespace | Holds |
| --- | --- |
| `Harmos` | Failures, policies, settings and other shared values |
| `Harmos.Plugins` | Everything for writing a plugin |
| `Harmos.Clients` | Messages for clients |

## Plugin

```csharp
new Plugin(id, version, register) { Lanes = [], OnStop = [], FailureMapper = null, Transfer = new() }
```

| Member | What it does |
| --- | --- |
| `RunAsync(address, remote, cancellationToken)` | Serves until the host stops the plugin |
| `StartAsync(address, remote, cancellationToken)` | Serves in the background and returns a `Listener` with `Address` and `WaitAsync` |
| `Declarations()` | Checks everything and returns it, without serving |

`remote: true` keeps the process running after a host has stopped the plugin.

## Registrar

`Register` has one form for each thing:

| Call | Registers |
| --- | --- |
| `Register(operation, handler)` | An operation of this plugin |
| `Register(operation)` | An operation the plugin needs |
| `Register(HostOperation.TimeSleep)` | A host operation the plugin needs |
| `Register<Row>(stream, interval, context => ...)` | A stream sampled one value at a time |
| `Register<Row, Columns>(stream, interval, (context, window) => ...)` | A stream sampled a window at a time |
| `Register(streams, interval, observer)` | One function that fills several streams |
| `Register<Row>(stream, (context, publisher) => ...)` | A stream that sends rows when they happen |
| `Register(name, value, title, description)` | A setting |
| `Register(new Descriptor<Message>())` | A message that nothing else mentions |

Sampled streams also take `description`, `intervalSetting`, `windowSetting`, `onStart`, `onStop` and `strict`.

## Operation and Lane

```csharp
new Operation<TRequest, TResponse>(id, visibility, policy, description, replaySafe, watch, lane)
Lane.Serial(name)
Lane.Concurrent(name, width)
Lane.Unbounded(name)
```

Only `id` and `visibility` are required.

## Context

| Member | What it does |
| --- | --- |
| `Operation(operation, request, ...)` | Calls an operation |
| `Operation(name, data, ...)` | Calls any operation by name, with JSON |
| `SubscribeAsync<Row>(stream, maxItemBytes)` | Reads a stream: `StreamRow<Row>` and `Gap<Row>` items |
| `WatchAsync(operation, request, ...)` | Reads the items of an operation |
| `State` | The plugin's saved state: `Get`, `Put` |
| `Host` | Everything the host offers, such as `Host.Time.Sleep` and `Host.Plugins.Settings.List` |
| `CancellationToken` | Ends when the call is cancelled |
| `CancelledAsync()` | Waits for that, and returns the reason |
| `WindDownRequested` | Whether to finish soon |
| `OperationId`, `Invocation`, `Attempt`, `Plugin` | Which call this is |
| `Sequence`, `At` | The number and the time of the sample, in an observer |
| `Scope()` | The text the caller attached |
| `Set(value)`, `Get<T>()` | Keep a value for this one call |

## OperationException

`new OperationException(failure)`. To read one: `Kind`, `Code`, `Message`, `Action`, `Operation`, `Retry`, or `Failure` for all of
it.
