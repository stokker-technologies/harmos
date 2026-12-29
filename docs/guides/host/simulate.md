# Test With a Simulation

Test your changes without a clock, a disk or a network. A simulated runtime runs the same code in one thread, so a test takes
milliseconds and gives the same result every time.

This page tests the panel from [Build Your First Application](../../tutorials/first-application.md).

## 1. Turn On the Feature

```sh
cargo add harmos --dev --features simulation
```

## 2. Write a Test

```rust
#[test]
fn undo_survives_a_restart() {
    let supply = Supply { channels: BTreeMap::from([(1, Channel::default())]) };
    let mut simulated = Runtime::<Panel>::simulate(supply, (), 7).expect("the panel starts");
    let alice = PrincipalId::new("alice");

    simulated.commit(alice.clone(), SetVoltage { channel: 1, millivolts: 3_300 }).unwrap();
    simulated.commit(alice.clone(), SetVoltage { channel: 1, millivolts: 5_000 }).unwrap();
    simulated.reboot().unwrap();
    simulated.undo(alice, Focus::all()).unwrap();

    assert_eq!(simulated.state().unwrap().value.channels[&1].millivolts, 3_300);
}
```

`7` is the seed for everything random. Run a test with many seeds to try many orders of events; a failing one can be repeated
with its seed.

The state needs `Clone`, `Debug` and `PartialEq`.

## 3. Check the Rules

Two checks find most mistakes in a change, whatever your test did before:

```rust
simulated.assert_replay_equivalent();
simulated.assert_inverses_restore();
```

The first replays the history and compares the result: it fails if `apply` depends on anything besides the state and the change,
such as the time. The second undoes each change and compares: it fails if an `inverse` forgets something.

## More Tools

| Method | What it does |
| --- | --- |
| `submit`, `settle` | Start an operation and run it to the end |
| `advance_ms` | Lets time pass, for deadlines and retries |
| `fault` | Makes a simulated service fail |
| `publish` | Publishes a stream row |
| `reboot` | Stops and starts from the history |
| `assert_same` | Compares two runs |

## What It Leaves Out

Stream consumers, storage recovery, snapshots and plugins need the real runtime. An application that registers one of the first
three is refused by `simulate`. So are services, unless you register them with `simulated_service`, which runs them in both.
Test the rest with `Runtime::start`; storage in memory keeps such tests fast too.
