# Publish Live Data

Publish measurements as rows, and let any number of readers watch them.

## 1. Describe the Row

```rust
#[derive(harmos::Row, Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct Reading {
    channel: u32,
    volts: f64,
}

impl StreamRow for Reading {
    const ENTRY: StreamEntry<Self> = StreamEntry { label: "Meter Reading", ..StreamEntry::new("meter.reading", 256) };
}
```

`"meter.reading"` is the name that readers and storage use. The **window**, here 256, is how many of the latest rows stay in
memory.

## 2. Publish From a Service

A **service** runs for as long as the application does. This one polls the meter:

```rust
async fn poll(mut context: ServiceContext<Bench>) -> Result<(), MeterError> {
    let meter = context.resource::<Meter>()?;
    context.ready();
    while !context.rest(Duration::from_millis(100)).await {
        let volts = meter.read(1).await?;
        context.streams().publish(Reading { channel: 1, volts });
    }
    Ok(())
}
```

`ready` lets the application finish starting. `rest` waits, and returns `true` when the application is stopping.

If the service returns an error, Harmos starts it again: up to three times, waiting 10 ms at first and at most 5 s. Once it has
run well for a while, the count starts over. `service_with` takes a `ServicePolicy` if you need something else.

## 3. Register Both

```rust
setup.settings().register(vec![Reading::ENTRY.build()?]);
setup.settings().service("meter.poll", poll);
```

## 4. Watch

```rust
let mut readings = runtime.streams.watch::<Reading>();
while let Some(item) = readings.next().await {
    match item {
        Item::Row(reading) => println!("{:.2} V", reading.value.volts),
        Item::Gap { missed } => println!("missed {missed} readings"),
    }
}
```

Publishing never waits for a reader. A reader that falls more than one window behind is told how many rows it missed and
continues with the rows that are left. Show the gap or ignore it, but do not draw a line across it.

`next` comes from `futures_util::StreamExt`.

## Sample Only When Somebody Looks

Reading an instrument costs time. Ask how many readers there are:

```rust
let demand = runtime.streams.demand::<Reading>();
if *demand.borrow() > 0 {
    // Somebody is watching.
}
```

`demand.changed().await` waits until the number changes. Plugins get this for free: the host calls their
[observers](../plugins/sample-on-an-interval.md) only while somebody watches.

## Keep the Rows

A stream shows what is happening now. To keep the rows, attach a consumer that writes them down:

```rust
struct Recorder {
    reached: Cursor,
}

impl StreamConsumer<Bench> for Recorder {
    fn resume(&self) -> Cursor {
        self.reached
    }

    async fn drain(&mut self, batch: Batch<Bench>) -> Cursor {
        for reading in batch.select::<Reading>() {
            println!("store {:.2} V", reading.value.volts);
        }
        self.reached = batch.reaches();
        self.reached
    }
}

setup.settings().attach_streams(Recorder { reached: Cursor::ORIGIN });
```

`drain` gets the new rows of every stream in order, and returns how far it got. If the consumer falls more than a window behind,
`batch.incomplete()` names the streams that lost rows. `Batch`, `Cursor` and `StreamConsumer` come from `harmos::storage`.
