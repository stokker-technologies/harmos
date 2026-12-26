/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! 128 streams at 1 kHz in 100 ms columnar windows, from IPC decode through durable completion.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc, time::Instant};

// Third Party Imports
use arrow_array::{ArrayRef, Float64Array, RecordBatch, StringArray, StructArray, UInt64Array};
use arrow_schema::{self, DataType};

// Local Imports
use super::report;
use crate::writes::{self, DecodedBatch};
use crate::{Identifier, MutationId, PayloadEncoding, SchemaKey, StorageManager};
use harmos_domain::schema::{Cardinality, graph};
use harmos_query::{arrow::ArrowBatch, source};

/* === Constants === */

pub const CASE: &str = "append.128_streams_1khz";
const STREAMS: u64 = 128;
const WINDOWS: u64 = 10;
const ROWS: u64 = 100;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Run once on a started, empty manager. Batch preparation is untimed.
pub async fn run(storage: &StorageManager) {
    // Register the Sample Schema.
    let key = SchemaKey {
        id: Identifier::new("sample").unwrap(),
        version: NonZeroU32::MIN,
        payload_encoding: PayloadEncoding::PostcardV1,
    };
    let graph = graph::Schema {
        representations: BTreeMap::new(),
        root: 0,
        definitions: vec![vec![graph::Field {
            name: "value".into(),
            tag: 1,
            kind: graph::Kind::F64,
            cardinality: Cardinality::Required,
        }]],
    };
    storage.write_schema(key.clone(), graph).await.unwrap();
    storage.flush().await.unwrap();
    let schema = storage.lookup_schema(&key).await.unwrap();
    let scope = Identifier::new("execution").unwrap();

    // Prepare One Columnar IPC Batch per Stream Window, Without Row Payloads.
    let payload = StructArray::try_new(
        source::payload_fields(&schema.schema).unwrap(),
        vec![Arc::new(Float64Array::from_iter_values((0..ROWS).map(|row| row as f64)))],
        None,
    )
    .unwrap();
    let mut batches = Vec::new();
    let window = storage.mutation_window().unwrap().id;
    for index in 0..WINDOWS {
        for stream in 0..STREAMS {
            let destination = Identifier::new(format!("stream.{stream}")).unwrap();
            let metadata = StructArray::from(vec![
                (
                    Arc::new(arrow_schema::Field::new("item", DataType::Utf8, false)),
                    Arc::new(StringArray::from(vec!["execution"; ROWS as usize])) as ArrayRef,
                ),
                (
                    Arc::new(arrow_schema::Field::new("scope", DataType::Utf8, false)),
                    Arc::new(StringArray::from(vec![scope.as_str(); ROWS as usize])) as ArrayRef,
                ),
                (
                    Arc::new(arrow_schema::Field::new("stream", DataType::Utf8, false)),
                    Arc::new(StringArray::from(vec![destination.as_str(); ROWS as usize])) as ArrayRef,
                ),
                (
                    Arc::new(arrow_schema::Field::new("sequence", DataType::UInt64, false)),
                    Arc::new(UInt64Array::from_iter_values((index * ROWS + 1)..=(index * ROWS + ROWS))) as ArrayRef,
                ),
            ]);
            let batch = RecordBatch::try_from_iter(vec![
                ("_storage", Arc::new(metadata) as ArrayRef),
                ("payload", Arc::new(payload.clone()) as ArrayRef),
            ])
            .unwrap();
            let data = ArrowBatch::try_new(batch).unwrap().into();
            let batch = writes::DataBatch {
                sequence: index + 1,
                schema: key.clone(),
                destination,
                data,
            };
            let mutation = MutationId {
                window: window.clone(),
                key: Identifier::new(format!("window.{index}.{stream}")).unwrap(),
            };
            batches.push((mutation, batch));
        }
    }

    let started = Instant::now();
    for (mutation, batch) in batches {
        let batch = DecodedBatch::of(batch).unwrap();
        storage.append_sample_batch(Some(&mutation), Some(&scope), &batch).await.unwrap();
    }
    storage.flush().await.unwrap();
    let seconds = started.elapsed().as_secs_f64();
    report::row(CASE, "time", "s", seconds);
    report::row(CASE, "throughput", "samples/s", (STREAMS * WINDOWS * ROWS) as f64 / seconds);
}

/* === Private Functions === */

/* === Tests === */
