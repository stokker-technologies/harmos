# Write a Plugin in Python

What you need beyond [the tutorial](../../tutorials/first-plugin.md): messages, errors, calls to others, and state that survives a
crash. [Python API](../../reference/python.md) lists everything.

## Set Up

```sh
uv init thermometer --python 3.13
cd thermometer
uv add harmos-sdk
```

The package is called `harmos-sdk` and imported as `harmos`. It has type hints throughout.

## Describe Messages

Write a class with annotated fields:

```python
from harmos.plugin import Model, Request


class Calibrated(Model):
    offset: float


class Calibrate(Request[Calibrated]):
    reference: float
```

`Request[Calibrated]` says which answer belongs to the request. Fields are numbered in the order you write them, so add new ones
at the end.

A stream row has to be a Protobuf class: a ready one such as `DoubleValue`, or your own from a `.proto` file.

## Report an Error

Any exception becomes a permanent failure with its text. To tell the caller more, raise an `OperationError`:

```python
raise OperationError(
    "transient",
    code="sensor_busy",
    message="the sensor is measuring",
    action="try again in a second",
)
```

The kind is `transient`, `permanent`, `refused`, `invalid` or `cancelled`. A transient failure may be retried by the host. To
translate the exceptions of a library, pass `failure_mapper` to `Plugin`.

## Call the Host or Another Plugin

```python
reply = await context.operation("meter.read_voltage", {"channel": 1})
print(reply["volts"])
```

Call an operation of your own plugin with its request: `await context.operation(Calibrate(reference=20.0))`.

Wait with `context.sleep` and read the time with `context.now` instead of `asyncio.sleep`, so that a test can control the time.
Add `HostOperation.TIME_SLEEP` and `HostOperation.TIME_GET` to `requires` for that.

## Run One Thing at a Time

A device that takes one command at a time gets a lane:

```python
sensor = Lane("sensor", serial=True)


class Thermometer:
    @operation("thermometer.calibrate", request=Calibrate, visibility=VISIBILITY_PUBLIC, lane=sensor, replay_safe=True)
    async def calibrate(self, context: Context, request: Calibrate) -> Calibrated: ...


plugin = Plugin(id="thermometer", version="0.1.0", register=register, lanes=[sensor])
```

`replay_safe` says that the host may repeat the operation after a lost connection.

Handlers share one event loop. Put calls that block, such as a serial read, in `asyncio.to_thread`.

## Keep State

Remember something across a crash, such as an output you switched on and must switch off again. Add
`HostOperation.PLUGINS_STATE_GET` and `HostOperation.PLUGINS_STATE_PUT` to `requires`:

```python
saved = await context.state.get()
await context.state.put(saved.revision, session.SerializeToString())
```

`put` returns once the host has saved it. Save before you touch the device, then you can always clean up. This needs a host with a
[plugin manager](../host/manage-plugins.md).

## Start and Clean Up

Give the class two async methods. Both are optional:

```python
class Thermometer:
    async def initialize(self, context: Context) -> None:
        self.port = await open_port()

    async def finalize(self, context: Context) -> None:
        await self.port.close()
```

## Test It Alone

`plugin.declarations()` checks everything you registered without starting anything, which makes a good first test. To call the
plugin in a test, start the [host of the tutorial](../../tutorials/first-plugin.md#2-create-the-host).
