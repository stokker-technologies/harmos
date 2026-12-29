# Write a Storage Backend

Put the data where you want it: in SQLite, in files, in a database you already run. Harmos ships one backend, which keeps
everything in memory and is for tests and data that may go away with the process.

## What a Backend Is

Two traits, both in `harmos::backend`. They can share a database or not.

| Trait | Keeps | Example in memory |
| --- | --- | --- |
| `StorageBackend` | Objects, records, stream samples and files | `Backend` |
| `StateBackend` | The state's changes and snapshots, for recovery | `RecoveryBackend` |

Your code stores and reads. The storage manager above it does the rest: it queues and groups writes, retries, runs queries and
enforces budgets.

## 1. Implement the Required Methods

Start from the [memory backend](../../../crates/harmos-storage/src/memory) and the trait definitions in
[backend.rs](../../../crates/harmos-storage/src/backend.rs) and [state/mod.rs](../../../crates/harmos-storage/src/state/mod.rs).
The comments there are the contract. Most of it comes down to four promises:

- **Saved means saved.** Return from an append only once the data would survive a power cut.
- **All or nothing.** A batch becomes visible as a whole or not at all.
- **A snapshot does not move.** Whoever reads at a position gets the same rows, whatever is written meanwhile.
- **Never repair by deleting.** If the data is damaged or from an unknown version, refuse to open it and leave it alone.

## 2. Say What You Support

`capabilities()` tells the manager what your backend can do itself. For the rest it uses a slower shared path or refuses, but it
never pretends.

| Capability | Without it |
| --- | --- |
| `native_arrow`, `native_index` | Harmos reads rows and filters or sorts them itself |
| `conditional_objects`, `compound_mutations` | `set_object` and `mutate` are refused |
| `durable_projections` | Stored projections are refused |
| `file_sessions`, `file_deletion`, `mutation_receipts` | The matching file and retry features are refused |

Turn one on only if your storage can do it in one atomic step. Reading first and writing after is not enough.

## 3. Declare the Format

Both traits include `StorageLayout`, so every backend states which version of its own format it writes and how far back it can
upgrade:

```rust
fn format(&self) -> StorageFormat {
    StorageFormat {
        id: Identifier::new("acme.sqlite").expect("a valid name"),
        version: NonZeroU32::new(10).unwrap(),
        minimum: NonZeroU32::new(8).unwrap(),
    }
}
```

`StorageFormat::classify` compares that with the version found on disk. Upgrade older data before you report the store as open,
in one atomic step. How you do it is up to you, for example with a migration library for your database.

This is about tables and files. Changes to your own types are handled separately, by
[superseded types](../state/define-changes.md#change-a-stored-type).

## 4. Prove It

`harmos::storage::conformance` holds tests that any backend can run against itself. `conformance::formats::check` compares your
format with a `storage.lock` file, so a changed layout cannot ship without a new version number.
[Harmos's own test](../../../crates/harmos-storage/tests/integration/formats.rs) shows how to call it.

## 5. Register It

```rust
let backends = StorageBackends { primary: Arc::new(primary), state: Arc::new(recovery) };
let storage = StorageManager::with_catalog(catalog, backends, storage_settings())?;

setup.settings().storage(&storage);
```

Let one process open a store at a time. A backup, the location on disk and who may read it are your application's business.

## Help the User

`harmos::storage::tools::status` reports the format of both halves, and `tools::downgrade` rewrites one to an older version,
before an older release is installed. Offer them as commands in your own command line.
