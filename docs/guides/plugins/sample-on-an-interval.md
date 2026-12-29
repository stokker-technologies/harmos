# Sample on an Interval

Send measurements at a steady rate. You write a function that takes one sample; the host decides when.

```d2 title="The Host Keeps the Clock" pad=16
direction: right
host: Host
plugin: Plugin
host -> plugin: "10 samples, starting now, 1 ms apart"
plugin -> host: "10 values"
```

Asking for a **window** of several samples at once keeps fast streams cheap: one message there, one back.

## Sample One Value

```rust
let readings = Stream::<Reading>::new("thermometer.reading");
let sampler = Observer {
    interval: Some(Duration { seconds: 0, nanos: 1_000_000 }),
    ..Observer::new(&readings, read)
};
```

```python
@observer("thermometer.reading", row=DoubleValue, interval=Duration(nanos=1_000_000))
async def read(self, context: Context) -> DoubleValue:
    return DoubleValue(value=self.sensor.read())
```

```csharp
var interval = new Duration { Nanos = 1_000_000 };
ctx.Register<DoubleValue>("thermometer.reading", interval, context => Task.FromResult(Read()));
```

```cpp
google::protobuf::Duration interval;
interval.set_nanos(1'000'000);
Observer<DoubleValue> sampler{.stream = readings, .sample = [](Context &) { return read(); }, .interval = interval};
```

Harmos calls your function once per sample, in order. `context.sequence` (`Sequence` in C#) numbers them from 1.

A row for an interval stream holds single values only: no lists, maps or optional fields.

## Read a Whole Window at Once

Many instruments fill a buffer faster than you can ask for single values. Take the window and answer with columns: a message
that repeats every field of the row, with the same number and type.

```rust
#[derive(Message)]
struct Readings {
    celsius: Vec<f64>,
}

async fn read_many(_: &Context, window: &Window) -> Result<Readings> {
    Ok(Readings { celsius: vec![20.5; window.count as usize] })
}

let sampler = Observer {
    interval: Some(Duration { seconds: 0, nanos: 10_000 }),
    ..Observer::window(&readings, read_many)
};
```

```python
@window_observer("thermometer.reading", row=Reading, columns=Readings, interval=Duration(nanos=10_000))
async def read(self, context: Context, window: Window) -> Readings:
    return Readings(celsius=self.sensor.read_buffer(window.count))
```

```csharp
ctx.Register<Reading, Readings>("thermometer.reading", interval, async (context, window) =>
    await ReadBuffer(window.Count));
```

```cpp
Observer<Reading> sampler{
    .stream = readings,
    .window = columns<Readings>([](Context &, const Window &window) { return read_buffer(window.count); }),
    .interval = interval,
};
```

Return exactly `window.count` values in every column. `window.start` and `window.period` say when each belongs.

In Python, C# and C++, `Reading` and `Readings` are messages you generate from a `.proto` file.

## Open the Device Only When Somebody Listens

Without listeners, nothing is sampled. A start hook runs when the first one arrives and a stop hook when the last one leaves:

| | Start | Stop |
| --- | --- | --- |
| Rust, C++ | `on_start` | `on_stop` |
| Python | `on_start=` in the decorator | `on_stop=` |
| C# | `onStart:` in `Register` | `onStop:` |

## Let the User Choose the Rate

Declare a [setting](settings.md) of type duration and name it in `interval_setting` (`intervalSetting` in C#). The host reads it
when the plugin starts, so restart the plugin after a change. `window_setting` does the same for the length of a window.

## When a Sample Fails

The samples of that window are missing, and sampling goes on. Set `strict` if a missing sample should end the stream instead.

If the plugin falls behind, the host drops nothing silently: watchers see a gap, and a stream that stays behind is ended with
an error that names the stream.

## Send Rows When They Happen

For an alarm or a button there is no interval. Give the stream a producer instead of an observer:

```rust
async fn watch_alarm(_: &Context, publisher: Publisher<Alarm>) -> Result<()> {
    loop {
        publisher.publish(next_alarm().await).await?;
    }
}

let alarms = Stream {
    producer: Some(Producer::new(watch_alarm)),
    ..Stream::new("thermometer.alarm")
};
```

```csharp
ctx.Register<Alarm>("thermometer.alarm", async (context, publisher) =>
{
  while (!context.CancellationToken.IsCancellationRequested)
  {
    await publisher.PublishAsync(await NextAlarm(context.CancellationToken));
  }
});
```

```cpp
Stream<Alarm> alarms{
    .id = "thermometer.alarm",
    .producer = [](Context &, Publisher<Alarm> publisher) { publisher.publish(next_alarm()); },
};
```

The producer runs while somebody listens.
