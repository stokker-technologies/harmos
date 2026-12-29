# Save and Query

Store typed objects, read them back and let the storage do the filtering. The example keeps the calibration of each instrument on
a bench.

The runtime always has storage. If you register none, it uses an empty one in memory. Register your own to choose what it holds,
how large it may grow and where it goes.

## 1. Describe an Object

```rust
#[derive(harmos::Message, Clone, Debug, Default)]
struct Calibration {
    instrument: String,
    offset: f64,
    technician: String,
}

impl Identified for Calibration {
    const ID: &'static str = "bench.calibration";
}

impl StoredObject for Calibration {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::All;

    fn key(&self) -> &String {
        &self.instrument
    }
}
```

`ID` is the stored name; keep it when you rename the type. Writing a second object with the same key adds a version. How many
stay is up to `RETENTION`: `Latest`, `Versions(n)`, `All`, or `UntilReleased`, which keeps them until you delete them.

## 2. Open the Storage

```rust
let catalog = ObjectCatalog { entries: vec![ObjectDefinition::of::<Calibration>()] };
let storage = StorageManager::in_memory(catalog, storage_settings())?;

let runtime = Runtime::<App>::start_with((), (), |setup| {
    setup.settings().storage(&storage);
    setup.catalog(harmos::catalog::storage_catalog(), Lane::default());
}).await?;
```

The second line in the closure adds the built-in storage operations, which queries need. Memory is right for tests. For data
that survives the process, pass a [backend of your own](storage-backends.md).

## Set the Budgets

Harmos does not guess how much memory your application may use, so `storage_settings` states it:

```rust
fn storage_settings() -> StorageSettings {
    StorageSettings {
        transfer: Default::default(),
        policy: Default::default(),
        request: StorageRequestSettings {
            max_file_productions: count(16),
            max_mutation_receipts: count(1024),
            max_pending_queries: count(8),
            max_active_queries: count(4),
            max_pending_write_batches: count(8),
            max_active_file_operations: count(4),
            max_pending_write_bytes: count(16 * 1024 * 1024),
        },
        response: StorageResponseSettings { batch_rows: count(64), batch_bytes: count(4 * 1024 * 1024) },
        filesystem: StorageFilesystemSettings {
            poll_interval: Duration::from_secs(1),
            max_entries: count(256),
            event_capacity: count(64),
        },
    }
}

const fn count(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).expect("a positive count")
}
```

`policy` holds deadlines and retries for the disk. Its defaults are 30 seconds for one read or write and four tries.

## 3. Write and Read

```rust
storage.write_object(&Calibration { instrument: "dmm-01".into(), offset: 0.02, technician: "Alice".into() }).await?;
storage.flush().await?;

let latest = storage.get_object::<Calibration>(&"dmm-01".to_owned(), ObjectVersion::Latest).await?;
println!("{:?}", latest.map(|calibration| calibration.value.offset));
```

`write_object` returns when the write is accepted. `flush` waits until everything accepted so far is saved, and reads see saved
data only.

## 4. Query

A query names a source and a list of **transforms**. They run next to the data, so only the result comes back:

```rust
let context = CallContext::default();
let request = ListRowsRequest {
    source: Some(Source::Objects(ObjectSelection {
        schema: Some(ObjectDefinition::of::<Calibration>().schema()?),
        key: None,
        versions: ObjectVersions::Latest,
        any_revision: false,
    })),
    transforms: vec![Transform::Scale(Scale {
        field: "payload.offset".into(),
        name: "offset_mv".into(),
        factor: 1_000.0,
    })],
    page: Some(PageRequest { page_size: 100, max_bytes: 1024 * 1024, page_token: String::new() }),
    merge: None,
    at: None,
};
let answer = runtime.for_call(&context).storage().list_rows(request).await?;
```

Your fields are under `payload.`; Harmos's own, such as the position, are under `_storage.`.
[Query Transforms](../../reference/query-transforms.md) lists what else a query can do: filter, sort, group, take statistics,
thin out a waveform for a plot.

## 5. Read the Pages

Rows arrive as [Arrow](https://arrow.apache.org) batches, one page at a time:

```rust
for row in &answer.rows {
    if let RowOutput::Batch(bytes) = row {
        let batch = ArrowBatch::from_ipc(bytes.clone())?;
        println!("{} rows", batch.as_record_batch().num_rows());
    }
}
```

Keep asking until `next_page_token` is empty. Send it back in `page_token`, and send `answer.resolved_at` back in `at`, so every
page shows the same moment even while others write. A page may be empty, or hold only the schema, and still have a next one.

`ArrowBatch` comes from `harmos::backend::query`, the request types from `harmos::facade::storage` and
`harmos::storage::query`.

## Replace Without Overwriting Others

When two people may edit the same object, send the version you started from with `set_object`. If somebody was faster, the write
is refused and you read again. `mutate` does the same for several objects and records at once: either all of them change or none.

## Store Files

A file is written in pieces, then published. Nobody can read it before that, and nobody can change it after:

1. `create_file_production` starts a file.
2. `append_file_bytes` adds a piece. It can be sent again if the answer was lost.
3. `publish_file_production` checks the length and the SHA-256, then makes the file readable.
4. `get_file_bytes` reads any part of it.

All are methods of `runtime.for_call(&context).storage()`. If a writer disappears, `create_file_writer` continues where it stopped
and locks the old writer out.
