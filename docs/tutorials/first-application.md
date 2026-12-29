# Build Your First Application

Build the panel of a bench power supply: two channels, each with a voltage and an output switch. By the end you can undo the
last voltage without touching the switch you turned on after it.

You need [Rust](../getting-started/installation.md) and about half an hour. There is no hardware involved.

## 1. Create the Project

```sh
cargo new bench-supply
cd bench-supply
cargo add harmos thiserror
cargo add serde --features derive
cargo add tokio --features macros,rt-multi-thread
```

Replace `src/main.rs` with the code from the steps below, in order.

## 2. Describe the State

State is a plain Rust type. Start with the imports and the panel's data:

```rust
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::result::Result;

use harmos::DefinitionId;
use harmos::prelude::*;
use harmos::state::{CatalogCodec, Focus, PrincipalId, StateCatalog, StateEntry, TransactionEntry, Undo};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default)]
struct Supply {
    channels: BTreeMap<u32, Channel>,
}

#[derive(Clone, Debug, Default)]
struct Channel {
    millivolts: u32,
    enabled: bool,
}

#[derive(Clone, Debug, thiserror::Error)]
enum SupplyError {
    #[error("channel {0} does not exist")]
    UnknownChannel(u32),
    #[error("{0} mV is above the 30 V limit")]
    TooHigh(u32),
}

impl Supply {
    fn require(&self, channel: u32) -> Result<(), SupplyError> {
        self.channels.contains_key(&channel).then_some(()).ok_or(SupplyError::UnknownChannel(channel))
    }
}
```

The prelude brings Harmos's own `Result`, so the file imports the standard one to keep it.

## 3. Write the First Change

Nothing edits the state directly. Every edit is a value, called a **transaction**, that answers three questions: is it
allowed, what does it do, and what would undo it?

```rust
#[derive(harmos::Described, Clone, Debug, Deserialize, Serialize)]
struct SetVoltage {
    channel: u32,
    millivolts: u32,
}

impl SetVoltage {
    const ENTRY: TransactionEntry<Supply, Self> = TransactionEntry {
        undo: Undo::inverse::<Self>(),
        ..TransactionEntry::new("supply.set_voltage")
    };
}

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

impl Invertible<Supply> for SetVoltage {
    type Inverse = Self;

    fn inverse(&self, before: &Supply) -> Self {
        Self { channel: self.channel, millivolts: before.channels[&self.channel].millivolts }
    }
}
```

`check` decides, `apply` cannot fail, and `inverse` looks at the state from just before the change. `ENTRY` gives the change a
name that stays the same when you rename the Rust type.

## 4. Write the Second

The output switch follows the same pattern:

```rust
#[derive(harmos::Described, Clone, Debug, Deserialize, Serialize)]
struct SetOutput {
    channel: u32,
    enabled: bool,
}

impl SetOutput {
    const ENTRY: TransactionEntry<Supply, Self> = TransactionEntry {
        undo: Undo::inverse::<Self>(),
        ..TransactionEntry::new("supply.set_output")
    };
}

impl Transaction<Supply> for SetOutput {
    type Error = SupplyError;

    fn check(&self, supply: &Supply) -> Result<(), SupplyError> {
        supply.require(self.channel)
    }

    fn apply(&self, supply: &mut Supply) {
        supply.channels.entry(self.channel).or_default().enabled = self.enabled;
    }
}

impl Invertible<Supply> for SetOutput {
    type Inverse = Self;

    fn inverse(&self, before: &Supply) -> Self {
        Self { channel: self.channel, enabled: before.channels[&self.channel].enabled }
    }
}
```

## 5. Collect the Changes

The application has one enum with every change it knows. Each arm passes the call on to the change inside:

```rust
#[derive(Clone, Debug)]
enum Change {
    SetVoltage(SetVoltage),
    SetOutput(SetOutput),
}

impl From<SetVoltage> for Change {
    fn from(change: SetVoltage) -> Self {
        Self::SetVoltage(change)
    }
}

impl From<SetOutput> for Change {
    fn from(change: SetOutput) -> Self {
        Self::SetOutput(change)
    }
}

impl Transaction<Supply> for Change {
    type Error = SupplyError;

    fn check(&self, supply: &Supply) -> Result<(), SupplyError> {
        match self {
            Self::SetVoltage(change) => change.check(supply),
            Self::SetOutput(change) => change.check(supply),
        }
    }

    fn apply(&self, supply: &mut Supply) {
        match self {
            Self::SetVoltage(change) => change.apply(supply),
            Self::SetOutput(change) => change.apply(supply),
        }
    }
}

impl CatalogCodec for Change {
    fn identify(&self) -> (DefinitionId, u32) {
        match self {
            Self::SetVoltage(_) => SetVoltage::ENTRY.definition(),
            Self::SetOutput(_) => SetOutput::ENTRY.definition(),
        }
    }

    fn encode<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::SetVoltage(change) => change.serialize(serializer),
            Self::SetOutput(change) => change.serialize(serializer),
        }
    }
}
```

`CatalogCodec` tells Harmos how to write a change into the history. The **catalog** is the way back, from a stored name to
your type:

```rust
fn changes() -> StateCatalog<Supply, Change> {
    StateCatalog {
        entries: vec![
            StateEntry::of(SetVoltage::ENTRY, Change::SetVoltage, |change| match change {
                Change::SetVoltage(change) => Some(change),
                _ => None,
            }),
            StateEntry::of(SetOutput::ENTRY, Change::SetOutput, |change| match change {
                Change::SetOutput(change) => Some(change),
                _ => None,
            }),
        ],
    }
}
```

## 6. Define the Application

An application names its state and its changes, and registers what it needs before it starts:

```rust
struct Panel;

impl Lifecycle for Panel {
    type Config = ();
    type Error = Infallible;
    type Context = Startup<Self>;

    async fn prepare(_config: (), setup: &mut Setup<Self>) -> Result<Self, Infallible> {
        setup.settings().register(changes());
        Ok(Self)
    }
}

impl Application for Panel {
    type State = Supply;
    type Transaction = Change;
    type Record = ();
}
```

## 7. Use It

Start the runtime with the first state, then commit as somebody. That somebody is a **principal**, and undo works per
principal:

```rust
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let supply = Supply { channels: BTreeMap::from([(1, Channel::default()), (2, Channel::default())]) };
    let runtime = Runtime::<Panel>::start(supply, ()).await?;

    let alice = PrincipalId::new("alice");
    let panel = runtime.state.as_principal(alice.clone());

    panel.commit(SetVoltage { channel: 1, millivolts: 3_300 }).await?;
    panel.commit(SetOutput { channel: 1, enabled: true }).await?;
    panel.commit(SetVoltage { channel: 1, millivolts: 5_000 }).await?;
    show("After three changes", &runtime).await?;

    let refused = panel.commit(SetVoltage { channel: 1, millivolts: 48_000 }).await;
    println!("Refused: {}", refused.unwrap_err());

    let voltages = Focus::matching(|change| matches!(change, Change::SetVoltage(_)));
    panel.commit(SetOutput { channel: 2, enabled: true }).await?;
    panel.undo(alice.clone(), voltages.clone()).await?;
    show("After undoing the voltage", &runtime).await?;

    panel.redo(alice, voltages).await?;
    show("After redoing it", &runtime).await?;

    runtime.stop().await?;
    Ok(())
}

async fn show(label: &str, runtime: &Runtime<Panel>) -> Result<(), Box<dyn std::error::Error>> {
    let supply = runtime.state.state().read(Clone::clone).await?;
    println!("{label} (position {}):", supply.position.0);
    for (number, channel) in &supply.value.channels {
        println!("  channel {number}: {} mV, {}", channel.millivolts, if channel.enabled { "on" } else { "off" });
    }
    Ok(())
}
```

Run it:

```sh
cargo run
```

```text
After three changes (position 3):
  channel 1: 5000 mV, on
  channel 2: 0 mV, off
Refused: the transaction was refused: 48000 mV is above the 30 V limit
After undoing the voltage (position 5):
  channel 1: 3300 mV, on
  channel 2: 0 mV, on
After redoing it (position 6):
  channel 1: 5000 mV, on
  channel 2: 0 mV, on
```

Channel 2 was switched on after the voltage changed. Undoing the voltage went past it and left it on. The refused change never
reached the state, so it took no position in the history.

## Next

- Add a plugin to the panel in [Write Your First Plugin](first-plugin.md).
- Keep the history across a crash: [Recover After a Crash](../guides/state/recover-after-a-crash.md).
- Test it on a virtual clock: [Simulate](../guides/host/simulate.md).
- Read why it works this way in [State and History](../explanation/state-and-history.md).
