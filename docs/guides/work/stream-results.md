# Stream Results and Cancel

Send results while the work is still running, and let the caller stop it early.

## Send While Working

Name the type of the stream as `output`. The operation still returns one final answer:

```rust
#[derive(harmos::Message, harmos::Request, Clone, Debug, Default)]
#[request(response = Summary, output = Voltage)]
pub struct Sweep {
    pub channel: u32,
    pub samples: u32,
}

#[derive(harmos::Message, Clone, Debug, Default)]
pub struct Summary {
    pub taken: u32,
}

static SWEEP: WireDeclaration = WireDeclaration::request::<Sweep>(
    "meter.sweep",
    OperationPolicy { retries: RetryPolicy::Never, ..POLICY },
);
```

For a stream, `timeout` limits the silence between two items rather than the whole run.

```rust
async fn sweep(request: Sweep, ctx: FunctionContext<Sweep>) -> Result<Response<Summary>, MeterError> {
    let meter = ctx.resource::<Meter>()?;
    let mut taken = 0;
    while taken < request.samples && !ctx.cancellation_requested() {
        let volts = meter.read(request.channel).await?;
        ctx.streams().send_with(8, || Ok(Voltage { volts })).await?;
        taken += 1;
    }
    Ok(Summary { taken }.into())
}
```

`send_with` takes the size of the item in bytes and waits when the caller falls behind. So a slow reader slows the sweep down
instead of filling the memory.

## Receive

The caller sets how much may wait in between:

```rust
let buffer = StreamSettings { items: count(16), bytes: count(64 * 1024) };
let mut samples = runtime.operations.download::<Sweep>(Sweep { channel: 1, samples: 100 }, buffer)?;
while let Some(sample) = samples.next().await? {
    println!("{:.2} V", sample.volts);
}
println!("took {} samples", samples.join().await?.taken);
```

Read to the end, then `join` for the final answer. `count` is a small helper around `NonZeroUsize::new(..)`.

## Stop Early

```rust
samples.cancel_and_settle().await?;
```

This asks the handler to stop and waits until it has. The handler above notices through `cancellation_requested`, leaves its
loop and returns. A handler that is waiting for something can wait for `ctx.cancelled()` as well:

```rust
tokio::select! {
    reading = meter.read(request.channel) => {
        let volts = reading?;
        ctx.streams().send_with(8, || Ok(Voltage { volts })).await?;
    }
    () = ctx.cancelled() => break,
}
```

A handler gets the policy's `cancellation_timeout` to clean up: close the relay, release the instrument. After that it is dropped
where it stands. With a timeout of zero, it is dropped right away.

## Stream or Live Data?

A download belongs to one caller, who gets every item. For values that keep coming and that any number of readers may watch,
[publish live data](publish-live-data.md) instead.
