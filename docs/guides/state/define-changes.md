# Define Changes

Describe an edit as a value, so Harmos can check it, record it and take it back. The examples continue the power supply from
[Build Your First Application](../../tutorials/first-application.md).

## Write a Change

A change is a type that implements `Transaction` for your state:

```rust
impl Transaction<Supply> for SetVoltage {
    type Error = SupplyError;

    fn check(&self, supply: &Supply) -> Result<(), SupplyError> {
        supply.require(self.channel)?;
        if self.millivolts > 30_000 {
            return Err(SupplyError::TooHigh(self.millivolts));
        }
        Ok(())
    }

    fn apply(&self, supply: &mut Supply) {
        supply.channels.entry(self.channel).or_default().millivolts = self.millivolts;
    }
}
```

- Put every rule in `check`. A refused change leaves no trace.
- Keep `apply` free of clocks, random numbers and files. Harmos runs it again when it recovers the history, and the result has
  to be the same. If you need the current time, read it first and store it in the change.
- Describe the outcome rather than the gesture. `SetVoltage` can be repeated and reversed; "the user turned the knob" cannot.

## Say How to Undo It

Each change declares one of two things in its entry. The runtime refuses to start if you leave it open.

**It has an inverse.** Name the type that reverses it and build one from the state before the change:

```rust
impl SetVoltage {
    const ENTRY: TransactionEntry<Supply, Self> = TransactionEntry {
        undo: Undo::inverse::<Self>(),
        ..TransactionEntry::new("supply.set_voltage")
    };
}

impl Invertible<Supply> for SetVoltage {
    type Inverse = Self;

    fn inverse(&self, before: &Supply) -> Self {
        Self { channel: self.channel, millivolts: before.channels[&self.channel].millivolts }
    }
}
```

A setter is its own inverse. Changes that come in pairs, such as `AddChannel` and `RemoveChannel`, name each other. The inverse
of a removal carries everything it needs to put the item back.

**It is a barrier.** Undo stops there and goes no further back:

```rust
const ENTRY: TransactionEntry<Supply, Self> = TransactionEntry {
    undo: Undo::Barrier,
    ..TransactionEntry::new("supply.calibrate")
};
```

Use a barrier for something that cannot be taken back, such as a calibration that was burned into the instrument.

## Register It

Add the change to the application's enum and to its catalog, as in
[step 5 of the tutorial](../../tutorials/first-application.md#5-collect-the-changes). The name you pass to
`TransactionEntry::new` is stored with every change. Keep it when you rename the Rust type.

## Commit It

```rust
let receipt = runtime.state.commit(SetVoltage { channel: 1, millivolts: 3_300 }).await?;
println!("position {}", receipt.position.0);
```

The receipt holds the change's **position** in the history. When `commit` returns, the change is applied and every reader sees
it. It may not be on disk yet; `runtime.state.wait_until_stored(receipt.position).await` waits for that.

| You want to | Use |
| --- | --- |
| Say who made the change, so they can undo it | `runtime.state.as_principal(alice).commit(..)` |
| Send the same change twice without applying it twice | `runtime.state.commit_keyed(RequestKey::new("order-17"), ..)` |
| Record that one change followed from another | `runtime.state.caused_by(receipt.position).commit(..)` |
| Commit from a thread without `async`, such as a UI thread | `runtime.state.blocking_commit(..)` |

## Read and Follow the State

Read through a closure and copy out what you need. The answer comes with the position it belongs to:

```rust
let supply = runtime.state.state().read(|supply| supply.channels[&1].millivolts).await?;
println!("{} mV at position {}", supply.value, supply.position.0);
```

To react to changes, watch the history from a position onwards. Undo and redo arrive as changes too:

```rust
let mut changes = Box::pin(runtime.state.watch::<Change>(supply.position));
while let Some(change) = changes.next().await {
    let change = change?;
    println!("{:?} at position {}", change.value, change.position.0);
}
```

## Change a Stored Type

Once a release has written changes to disk, a new version must still read them. Keep the old shape under a new name, say how it
becomes the new one, and register it next to the current one:

```rust
#[derive(harmos::Described, Deserialize)]
struct SetVoltageV1 {
    channel: u32,
    volts: u32,
}

impl harmos_domain::Superseded for SetVoltageV1 {
    type Next = SetVoltage;

    fn upgrade(self) -> harmos_domain::Result<SetVoltage> {
        Ok(SetVoltage { channel: self.channel, millivolts: self.volts * 1_000 })
    }
}

catalog.entries.push(StateEntry::superseded(TransactionEntry::<Supply, SetVoltageV1>::new("supply.set_voltage")));
```

The `Superseded` trait lives in the `harmos-domain` crate, so add that one too.

Both shapes share the stored name. Harmos upgrades old entries as it reads them and never rewrites them. Objects and records
work the same way, with `ObjectDefinition::superseded` and `RegistryEntry::superseded`.

Without the upgrade, the runtime refuses to open the old history. It never drops it.
