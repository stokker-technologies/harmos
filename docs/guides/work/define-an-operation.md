# Define an Operation

Give a piece of work a name, a deadline and rules for trying again. This page reads a voltage from a bench meter that sometimes
does not answer.

## 1. Write the Request and the Answer

Both are plain structs. The request names its answer:

```rust
#[derive(harmos::Message, harmos::Request, Clone, Debug, Default)]
#[request(response = Voltage)]
pub struct ReadVoltage {
    pub channel: u32,
}

#[derive(harmos::Message, Clone, Debug, Default)]
pub struct Voltage {
    pub volts: f64,
}
```

## 2. Set the Policy

The policy belongs to the operation, so every caller gets the same behavior:

```rust
const POLICY: OperationPolicy = OperationPolicy {
    timeout: Duration::from_secs(10),
    attempt_timeout: Duration::from_secs(2),
    cancellation_timeout: Duration::from_secs(1),
    retries: RetryPolicy::OnTransient {
        total_attempts: 3,
        backoff: Backoff::Fixed { delay: Duration::from_millis(100), jitter: Jitter::None },
    },
};

const READ_VOLTAGE: WireDeclaration = WireDeclaration {
    replay: ReplaySafety::Idempotent,
    ..WireDeclaration::request::<ReadVoltage>("meter.read_voltage", POLICY)
};
```

One try gets two seconds, all of them together ten. `Idempotent` says that reading twice does no harm. Harmos retries only
operations that promise this, and refuses a policy with retries on one that does not. [Operation
Policies](../../reference/operation-policies.md) lists every option.

## 3. Write the Handler

A handler is an async function. It gets the request and a context, from which it takes what it needs:

```rust
async fn read_voltage(request: ReadVoltage, ctx: FunctionContext<ReadVoltage>) -> Result<Response<Voltage>, MeterError> {
    let meter = ctx.resource::<Meter>()?;
    let volts = meter.read(request.channel).await?;
    Ok(Voltage { volts }.into())
}
```

`Meter` is a **resource**: something the application owns and lends to handlers, such as a connection.

Then sort your errors by whether another try could help:

```rust
fn classify(error: &MeterError) -> FailureKind {
    match error {
        MeterError::Timeout => FailureKind::Transient,
        MeterError::UnknownChannel(_) => FailureKind::Invalid,
        _ => FailureKind::Permanent,
    }
}
```

`MeterError` also needs a variant for `harmos::operations::InvocationError`, which is what `ctx.resource` returns when the
resource is missing. With `thiserror`, that is one `#[from]` line.

## 4. Register It

Collect the operations in a catalog, listing the resources each one uses:

```rust
const RESOURCES: &[harmos::Resource] = &[harmos::Resource::of::<Meter>()];

fn meter_operations() -> Result<Catalog, ServingError> {
    Ok(Catalog {
        name: "meter",
        operations: vec![OperationFactory::function(OperationSpec::new(&READ_VOLTAGE), RESOURCES, read_voltage, classify)?],
        ..Default::default()
    })
}
```

Register the catalog, the resource and a **lane** in `prepare`:

```rust
async fn prepare(_config: (), setup: &mut Setup<Self>) -> Result<Self, harmos::Error> {
    const INSTRUMENT: Lane = Lane::new("instrument", Capacity::serial());
    setup.settings().lanes(LaneSet::new([INSTRUMENT])?);
    setup.resource::<Meter>(Arc::new(Meter::connect()));
    setup.catalog(meter_operations().expect("valid declarations"), INSTRUMENT);
    Ok(Self)
}
```

A lane says how much of its work runs at once. This one is serial, because the meter takes one command at a time. Work in other
lanes does not wait for it. `Capacity::concurrent(4)` allows four at once.

## 5. Call It

```rust
let voltage = runtime.operation(ReadVoltage { channel: 1 }).await?;
println!("{:.2} V", voltage.volts);
```

If the first try times out, the call waits 100 ms and tries again. The caller sees only the final answer or the final error.

For one call that must not be repeated, add `.retry(RetryPolicy::Never)` before `.await`.

## Call Other Operations

An operation can use others. Say which, then call them through the context:

```rust
const CALLEES: &[WireDeclaration] = &[READ_VOLTAGE];

async fn sum(request: Sum, ctx: FunctionContext<Sum>) -> Result<Response<Voltage>, MeterError> {
    let a = ctx.operation::<ReadVoltage>(OperationSpec::new(&READ_VOLTAGE), ReadVoltage { channel: request.a }).await?;
    let b = ctx.operation::<ReadVoltage>(OperationSpec::new(&READ_VOLTAGE), ReadVoltage { channel: request.b }).await?;
    Ok(Voltage { volts: a.volts + b.volts }.into())
}
```

Declare `SUM` with `RetryPolicy::Never`: the inner calls already retry on their own. Register it with
`OperationSpec { callees: CALLEES, ..OperationSpec::new(&SUM) }`. The inner calls belong to the outer one:
cancel it, and they stop too.

Put the outer operation in another lane than the inner ones. In the same serial lane it would wait for itself, so Harmos
refuses the call.

## Next

- [Stream Results and Cancel](stream-results.md), for work that reports as it goes.
- [Build Plugins](../plugins/settings.md), for operations that live outside the application.
