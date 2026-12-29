# Recover After a Crash

Write every change to storage, and start again where the last run stopped, undo history included.

## Before You Start

- Your state type and its parts derive `Serialize` and `Deserialize`.
- You have a storage backend. This page uses the one in memory, which survives a restart of the runtime but not of the
  process. For a real application, bring one that writes to disk: see
  [Write a Storage Backend](../storage/storage-backends.md).

## 1. Turn On Managed Storage

Ask for it in `prepare`, next to your changes:

```rust
async fn prepare(_config: (), setup: &mut Setup<Self>) -> Result<Self, Infallible> {
    let page = ReadLimits { rows: count(1_000), bytes: count(4 * 1024 * 1024) };
    setup.settings().register(changes()).managed_storage(ManagedStorageSettings {
        replay: page,
        capture: page,
        snapshots: None,
        journal_tail: 1_000,
    });
    Ok(Self)
}
```

`replay` and `capture` bound one read and one write. `journal_tail` is how many recent changes stay in memory for readers.
`count` is a small helper around `NonZeroUsize::new(..)`.

## 2. Open the Storage

Storage has two halves: one for your data, one for the state's history. Both carry the identity of the history they hold:

```rust
let history = StoreHistory { store: Identifier::new("bench-supply")?, epoch: Identifier::new("first")? };
let backends = StorageBackends {
    primary: Arc::new(Backend::new(history.clone())),
    state: Arc::new(RecoveryBackend::new(history)),
};
let storage = StorageManager::new(backends, storage_settings())?;
```

`storage_settings` returns your budgets; [Save and Query](../storage/save-and-query.md#set-the-budgets) shows a complete one.

## 3. Start With It

```rust
let runtime = Runtime::<Panel>::start_with(supply, (), |setup| {
    setup.settings().storage(&storage);
}).await?;
```

On an empty store, the runtime starts from the state you pass. Otherwise it reads the history, applies it to that state and
continues at the next position. So pass the same first state every time.

## 4. Know When a Change Is Safe

`commit` returns when the change is applied, a moment before it is stored. Wait when it matters, such as before you tell another
system about it:

```rust
let receipt = runtime.state.commit(SetVoltage { channel: 1, millivolts: 3_300 }).await?;
runtime.state.wait_until_stored(receipt.position).await;
```

`runtime.stop().await?` stores everything that is still on its way.

## Start Faster With Snapshots

Recovery applies every change since the beginning. When that takes too long, keep a snapshot of the state from time to time:

```rust
snapshots: Some(SnapshotPolicy {
    schema: SchemaKey {
        id: Identifier::new("bench.supply")?,
        version: NonZeroU32::new(1).unwrap(),
        payload_encoding: PayloadEncoding::PostcardV1,
    },
    every: NonZeroU64::new(10_000).unwrap(),
    max_bytes: NonZeroUsize::new(16 * 1024 * 1024).unwrap(),
    superseded: Vec::new(),
}),
```

Recovery then starts at the latest snapshot. Raise `version` when the shape of your state changes, and list the old shape in
`superseded` so its snapshots can be upgraded.

## When It Refuses to Start

The runtime stops with an error if the stored history is damaged or holds a type it does not know. It leaves the data alone.
Bring back the missing type, [upgrade it](define-changes.md#change-a-stored-type) or, after a backup, point the application at an
empty store.
