/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typed Record Reads Upgrade Declared Superseded Shapes in Position Order

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroU32;
use std::sync::Arc;

// Third Party Imports

// Local Imports
use super::backend::{Backend, RecoveryBackend, history, storage_settings};
use super::waveforms::{self, Sample, objects_catalog};
use harmos_domain::model::storage::query::Query;
use harmos_domain::{Identifier, Message, Superseded};
use harmos_query::typed::{RecordRead, SupersededRecord};
use harmos_storage::query::{RecordSelection, RowSlice, Source};
use harmos_storage::{Error, RecordInput, SchemaKey, StorageBackends, StorageManager};

/* === Structs === */

/// The First Shape Stored Millivolts as an Integer.
#[derive(harmos_domain::Message, Clone, Debug, Default, PartialEq)]
struct SampleV1 {
    phase: u32,
    ordinal: u64,
    millivolts: i64,
}

/* === Implementations === */

impl Superseded for SampleV1 {
    type Next = Sample;
    fn upgrade(self) -> harmos_domain::Result<Sample> {
        Ok(Sample {
            phase: self.phase,
            ordinal: self.ordinal,
            value: self.millivolts as f64 / 1000.0,
        })
    }
}

/* === Private Functions === */

fn version(version: u32) -> SchemaKey {
    SchemaKey {
        version: NonZeroU32::new(version).unwrap(),
        ..waveforms::schema()
    }
}

fn record(schema: SchemaKey, payload: Vec<u8>) -> RecordInput {
    RecordInput {
        schema,
        scope: Some(Identifier::new("experiment").unwrap()),
        item: Identifier::new("phase-0").unwrap(),
        source: None,
        source_time: None,
        payload,
    }
}

fn selection() -> RecordSelection {
    RecordSelection {
        schema: version(2),
        scope: None,
        item: None,
        source_start: None,
        source_end: None,
        any_revision: false,
    }
}

async fn manager() -> StorageManager {
    let storage = StorageManager::with_catalog(
        objects_catalog(),
        StorageBackends {
            primary: Arc::new(Backend::with_catalog(objects_catalog(), history())),
            state: Arc::new(RecoveryBackend::new(history())),
        },
        storage_settings(),
    )
    .unwrap();
    super::fixture::start(&storage).await;
    storage.write_schema(version(1), waveforms::definition()).await.unwrap();
    storage.write_schema(version(2), waveforms::definition()).await.unwrap();
    // Old and New Shapes Interleave, as After a Rolling Upgrade.
    let records = (0..6)
        .map(|ordinal| match ordinal % 2 {
            0 => record(
                version(1),
                SampleV1 {
                    phase: 0,
                    ordinal,
                    millivolts: ordinal as i64 * 500,
                }
                .encode(),
            ),
            _ => record(
                version(2),
                Sample {
                    phase: 0,
                    ordinal,
                    value: ordinal as f64 / 2.0,
                }
                .encode(),
            ),
        })
        .collect::<Vec<_>>();
    storage.append_records(records).await.unwrap();
    storage.flush().await.unwrap();
    storage
}

async fn read(storage: &StorageManager, superseded: Vec<SupersededRecord>) -> harmos_storage::Result<Vec<(u64, f64, SchemaKey)>> {
    let read = RecordRead {
        at: storage.get_saved_position(),
        selection: selection(),
        after: 0,
        superseded,
    };
    let pages = storage.list_records::<Sample>(read).await?.collect().await?;
    Ok(pages
        .iter()
        .flat_map(|page| page.iter())
        .map(|record| (record.payload.ordinal, record.payload.value, record.schema.clone()))
        .collect())
}

/* === Tests === */

#[tokio::test]
async fn superseded_record_shapes_upgrade_in_position_order() {
    let storage = manager().await;

    let current = read(&storage, Vec::new()).await.unwrap();
    assert_eq!(current.iter().map(|(ordinal, ..)| *ordinal).collect::<Vec<_>>(), [1, 3, 5]);

    let upgraded = read(&storage, [SupersededRecord::of::<SampleV1>(version(1), version(2))].into()).await.unwrap();
    assert_eq!(upgraded.iter().map(|(ordinal, ..)| *ordinal).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
    for (ordinal, value, schema) in &upgraded {
        assert_eq!(*value, *ordinal as f64 / 2.0);
        assert_eq!(*schema, version(2));
    }
}

#[tokio::test]
async fn superseded_record_shapes_must_reach_the_selection() {
    let storage = manager().await;
    let other = SchemaKey {
        id: Identifier::new("storage.other").unwrap(),
        ..version(1)
    };
    for superseded in [
        [SupersededRecord::of::<SampleV1>(other.clone(), version(2))].to_vec(),
        [SupersededRecord::of::<SampleV1>(version(1), version(3))].to_vec(),
        [SupersededRecord::of::<SampleV1>(version(2), version(1))].to_vec(),
    ] {
        let error = read(&storage, superseded).await.unwrap_err();
        assert!(matches!(error, Error::InvalidInput { field: "superseded records", .. }), "{error:?}");
    }
}

#[tokio::test]
async fn untyped_queries_cannot_select_every_record_revision() {
    let storage = manager().await;
    let query = Query {
        at: storage.get_saved_position(),
        source: Source::Records(RecordSelection { any_revision: true, ..selection() }),
        merge: None,
        transforms: Vec::new(),
        slice: RowSlice { offset: 0, limit: None },
    };
    let error = storage.query(query).await.err().expect("refused");
    assert!(error.to_string().contains("only available to typed record reads"), "{error:?}");
}
