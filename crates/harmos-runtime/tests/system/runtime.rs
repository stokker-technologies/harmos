/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Host Alone: Boot, Serve Its Catalog, Persist Records, Shut Down

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use arrow_array::{Array, Int64Array, StringArray, StructArray};

// Local Imports
use super::fixture::{Backend, RecoveryBackend, StorageBackends};
use super::fixture::{Bank, Identifier, Ledger, Runtime, SchemaKey, StorageManager, catalog, config, history, record, schema};
use harmos_operations::storage::{AppendRecords, GetFileBytes, ListRows};
use harmos_query::QueryArrow;
use harmos_runtime::Message;
use harmos_runtime::config::SchemaSettings;
use harmos_runtime::operations::NativeOperation;
use harmos_runtime::storage::query::RecordSelection;
use harmos_runtime::storage::query::RowSlice;
use harmos_runtime::storage::query::Source;
use std::sync::Arc;
use {harmos_runtime::schema::Described, harmos_runtime::schema::graph};

/* === Structs === */

#[derive(harmos_runtime::Message, Clone, Debug, Default)]
struct Reading {
    value: i64,
}

/* === Private Functions === */

// Every Saved Record of One Schema as (Item, Value), Through the Query Path
async fn saved(storage: &StorageManager, schema: &SchemaKey) -> Vec<(String, i64)> {
    let query = harmos_domain::model::storage::query::Query {
        merge: None,
        at: storage.get_saved_position(),
        source: Source::Records(RecordSelection {
            schema: schema.clone(),
            scope: None,
            item: None,
            source_start: None,
            source_end: None,
            any_revision: false,
        }),
        transforms: Vec::new(),
        slice: RowSlice::default(),
    };
    let mut reader = storage.query(query).await.unwrap();
    let mut rows = Vec::new();
    while let Some(output) = reader.next().await.unwrap() {
        let QueryArrow::Batch(batch) = output else {
            continue;
        };
        let batch = batch.as_record_batch();
        let column = |owner: &str, name: &str| {
            let owner = batch.column_by_name(owner).unwrap();
            let owner = owner.as_any().downcast_ref::<StructArray>().unwrap();
            owner.column_by_name(name).unwrap().clone()
        };
        let items = column("_storage", "item");
        let items = items.as_any().downcast_ref::<StringArray>().unwrap();
        let values = column("payload", "value");
        let values = values.as_any().downcast_ref::<Int64Array>().unwrap();
        for row in 0..batch.num_rows() {
            rows.push((items.value(row).to_owned(), values.value(row)));
        }
    }

    rows
}

fn served(runtime: &Runtime<Bank>) -> Vec<String> {
    runtime.operations.definitions().into_iter().map(|definition| definition.id.to_string()).collect()
}

/* === Tests === */

#[tokio::test]
async fn runtime_baseline_walks() {
    let _report = crate::support::report::system();
    // Boot the Host over Shared In-Memory Owners
    let data = Arc::new(Backend::new(history()));
    let recovery = Arc::new(RecoveryBackend::new(history()));
    let backends = StorageBackends {
        primary: data.clone(),
        state: recovery.clone(),
    };
    let storage: StorageManager = StorageManager::new(backends, config()).unwrap();
    let runtime = Runtime::<Bank>::start_with(Ledger::default(), (), |setup| {
        setup.settings().register(catalog());
        setup.settings().storage(&storage);
        setup.resource::<StorageManager>(storage.clone());
    })
    .await
    .unwrap();
    assert!(storage.status().running);

    // Read the Catalog Before and After Serving Storage
    assert!(!served(&runtime).iter().any(|id| id.starts_with("storage.")), "nothing is served before the host registers it");
    runtime
        .operations
        .register_catalog(harmos_operations::storage::storage_catalog(), harmos_runtime::operations::Lane::default())
        .await
        .unwrap();
    let catalogue = served(&runtime);
    for required in [ListRows::ID, AppendRecords::ID, GetFileBytes::ID] {
        assert!(catalogue.iter().any(|id| id == required), "missing {required}");
    }

    // Declare a Schema, Write Records of It and Read Them Back Once Saved
    let schema = schema();
    let declaration = <Reading as Described>::DEFINITION;
    let graph = graph::Schema::from_declaration(declaration, &SchemaSettings::default()).unwrap();
    storage.write_schema(schema.clone(), graph.clone()).await.unwrap();
    let first = Identifier::new("first").unwrap();
    let second = Identifier::new("second").unwrap();
    let low = Message::encode(&Reading { value: -3 });
    let high = Message::encode(&Reading { value: 8 });
    let records = [record(&schema, &first, &low), record(&schema, &second, &high)];
    let written = storage.append_records((records).to_vec()).await.unwrap();
    storage.flush().await.unwrap();
    assert!(storage.get_saved_position().sequence >= written.sequence);
    let expected = saved(&storage, &schema).await;
    assert_eq!(expected, [("first".to_owned(), -3), ("second".to_owned(), 8)]);

    // Shut Down; The Runtime Closes The Storage It Owns
    runtime.stop().await.unwrap();
    assert!(!storage.status().running);
    assert!(storage.status().closed);

    // Reopening The Backends Proves Shutdown Released Their Ownership.
    let backends = StorageBackends { primary: data, state: recovery.clone() };
    let reopened: StorageManager = StorageManager::new(backends, config()).unwrap();
    let runtime = Runtime::<Bank>::start_with(Ledger::default(), (), |setup| {
        setup.settings().register(catalog());
        setup.settings().storage(&reopened);
    })
    .await
    .unwrap();
    assert_eq!(saved(&reopened, &schema).await, expected);
    runtime.stop().await.unwrap();
    assert!(reopened.status().closed);
}
