# Python API

What `harmos` and `harmos.plugin` contain. For how to use them, see [Write a Plugin in Python](../guides/sdks/python.md). The
package needs Python 3.13 and has type hints throughout.

## harmos.plugin

### Plugin

```python
Plugin(*, id, version, register, lanes=(), transfer=None, failure_mapper=None)
```

| Member | What it does |
| --- | --- |
| `register` | A function that gets a `Registrar` and registers catalogs |
| `lanes` | The lanes that the operations use |
| `failure_mapper` | Turns an exception into an `OperationError`, or returns `None` |
| `await run(address="127.0.0.1:0")` | Serves until the host stops the plugin |
| `await start(address)` | Serves in the background and returns an `Endpoint` with `address` and `stop()` |
| `declarations()` | Checks everything and returns it, without serving |

### Catalog

```python
Catalog(instance, *, requires=(), sections=(), settings=(), messages=())
```

Collects the decorated methods of `instance`. `requires` lists the operations the plugin calls, as `Operation` or
`HostOperation`. If the instance has `initialize(context)` and `finalize(context)`, they run at the start and at the end.

### Decorators

| Decorator | The method | Arguments |
| --- | --- | --- |
| `operation(id)` | `(self, context, request)`, returns the answer | `request`, `response`, `visibility`, `policy`, `description`, `replay_safe`, `lane` |
| `observer(id)` | `(self, context)`, returns one row | `row`, `interval` and the options below |
| `window_observer(id)` | `(self, context, window)`, returns columns | `row`, `columns`, `interval` and the options below |
| `collection()` | `(self, context)`, returns rows of several streams | `streams`, `interval` and the options below |
| `publisher(id)` | `(self, context, publisher)` | `row`, `description` |

Options for sampling: `interval_setting`, `window_setting`, `on_start`, `on_stop`, `strict`, and `description` except for
collections. All methods are `async`. Arguments after the id are named.

### Context

| Member | What it does |
| --- | --- |
| `await operation(request, *, policy=None)` | Calls an operation of this plugin |
| `await operation(name, data)` | Calls any operation with a dictionary, and returns one |
| `await subscribe(stream, row, *, max_item_bytes)` | Reads a stream: `StreamRow` and `Gap` items |
| `watch(operation, request, *, max_item_bytes)` | Reads the items of an operation |
| `await settings()` | The plugin's settings |
| `state` | The plugin's saved state: `get()`, `put(revision, value)` |
| `host` | Everything the host offers |
| `await sleep(duration)`, `await now()` | Wait, and the time, on the host's clock |
| `await cancelled()` | Waits until the call is cancelled, and returns the reason |
| `wind_down_requested` | Whether to finish soon |
| `sequence` | The number of the sample, in an observer |
| `scope()` | The text the caller attached |
| `set(value)`, `get(type)` | Keep a value for this one call |

### Other Types

| Type | What it is |
| --- | --- |
| `Model`, `Request` | Base classes for messages written in Python |
| `Lane(name, serial=True)`, `Lane(name, concurrent=4)` | A lane |
| `Operation(id, request, response, visibility, ...)` | An operation described without a handler, to require or call it |
| `Stream(id, row)` | A stream, for a collection |
| `Window` | `start`, `period`, `count`, `sequence` |
| `Publisher` | `await publish(row, at=None)` |
| `UInt64` | A whole number that needs 64 bits without a sign |

## harmos

| Name | What it is |
| --- | --- |
| `OperationError(kind, *, code, message, action)` | A failure. Also has `operation`, `retry` and `to_dict()` |
| `ProtocolError` | The other side broke the protocol |
| `Connection` | A gRPC connection for a generated client. `Connection.connect(address)`, `await close()` |
| `Source` | Where files come from: `plugin`, `host`, `ftp`, `ssh` |
| `VISIBILITY_PRIVATE`, `VISIBILITY_PROTECTED`, `VISIBILITY_PUBLIC` | Who may call an operation |
| `SettingDeclaration`, `SettingValue` | [Settings](../guides/plugins/settings.md) |
| `OperationPolicy`, `RetryPolicy` | [Policies](operation-policies.md) |
