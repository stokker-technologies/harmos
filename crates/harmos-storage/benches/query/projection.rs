/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */
/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::num::{NonZeroU32, NonZeroUsize};

// Third Party Imports
use arrow_array::Float64Array;
use gungraun::{library_benchmark, library_benchmark_group};
use tokio::runtime::{Builder, Runtime};

// Local Imports
use super::fixture;
use harmos_domain::config::SchemaSettings;
use harmos_domain::model::storage::query::Query;
use harmos_domain::schema::{Described, graph::Schema};
use harmos_query::QueryArrow;
use harmos_query::transform::{
    FieldPath, Transform,
    project::{Project, Projection},
};
use harmos_storage::query::{RecordSelection, RowSlice, Source};
use harmos_storage::{Identifier, Message, PayloadEncoding, RecordInput, SchemaKey, StorageCursor};

/* === Structs === */

pub struct Mapped {
    fixture: fixture::Fixture,
    schema: SchemaKey,
    at: StorageCursor,
}

#[derive(harmos_domain::Message, Clone, Debug, Default)]
struct PlotSample {
    x: f64,
    y: f64,
}

/* === Implementations === */

impl Mapped {
    async fn finish(self) {
        self.fixture.finish().await;
    }
}

/* === Public Functions === */

library_benchmark_group!(name = storage_projection, benchmarks = [projection]);

/* === Private Functions === */

const ROWS: usize = 40_000;

/// Stored Records And The Rows A Scan Selects, Written Outside The Measured Query.
fn mapped(window: bool) -> (Runtime, Mapped, usize, usize) {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let mapped = runtime.block_on(prepare(ROWS));
    let (offset, limit) = if window { (ROWS / 3, 4096) } else { (0, ROWS) };
    (runtime, mapped, offset, limit)
}

#[library_benchmark]
#[bench::full_40000(setup = mapped, args = (false), teardown = close)]
#[bench::window_40000(setup = mapped, args = (true), teardown = close)]
fn projection((runtime, mapped, offset, limit): (Runtime, Mapped, usize, usize)) -> (Runtime, Mapped) {
    black_box(runtime.block_on(scan(&mapped, black_box(offset), black_box(limit))));
    (runtime, mapped)
}

fn close((runtime, mapped): (Runtime, Mapped)) {
    runtime.block_on(mapped.finish());
}

async fn prepare(rows: usize) -> Mapped {
    let mut seed = 0x1234_5678_u64;
    let payloads = (0..rows)
        .map(|row| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            PlotSample {
                x: row as f64,
                y: (seed >> 11) as f64 / (1_u64 << 53) as f64,
            }
        })
        .collect::<Vec<_>>();

    let mut settings = fixture::config();
    settings.response.batch_rows = NonZeroUsize::new(16_384).unwrap();
    settings.response.batch_bytes = NonZeroUsize::new(8 * 1024 * 1024).unwrap();
    let fixture = fixture::Fixture::new(settings).await;
    let storage = &fixture.storage;
    let schema = SchemaKey {
        id: Identifier::new("plot-sample").unwrap(),
        version: NonZeroU32::MIN,
        payload_encoding: PayloadEncoding::PostcardV1,
    };
    let graph = Schema::from_declaration(PlotSample::DEFINITION, &SchemaSettings::default()).unwrap();
    storage.write_schema(schema.clone(), graph).await.unwrap();
    for (chunk, payloads) in payloads.chunks(4096).enumerate() {
        let records = payloads
            .iter()
            .enumerate()
            .map(|(index, payload)| RecordInput {
                schema: schema.clone(),
                scope: None,
                item: Identifier::new(format!("row-{}", chunk * 4096 + index)).unwrap(),
                source: None,
                source_time: None,
                payload: payload.encode(),
            })
            .collect();
        storage.append_records(records).await.unwrap();
    }
    let at = storage.flush().await.unwrap();
    Mapped { fixture, schema, at }
}

async fn scan(mapped: &Mapped, offset: usize, limit: usize) -> Vec<(f64, f64)> {
    let mut query = Query {
        merge: None,
        at: mapped.at.clone(),
        source: Source::Records(RecordSelection {
            schema: mapped.schema.clone(),
            scope: None,
            item: None,
            source_start: None,
            source_end: None,
            any_revision: false,
        }),
        transforms: vec![],
        slice: RowSlice { offset: 0, limit: None },
    };
    query.transforms.push(Transform::Project(Project {
        fields: vec![
            Projection {
                field: FieldPath::from("payload.x"),
                name: "x".into(),
            },
            Projection {
                field: FieldPath::from("payload.y"),
                name: "y".into(),
            },
        ],
    }));
    query.slice = RowSlice {
        offset: offset as u64,
        limit: Some(limit as u64),
    };
    let mut reader = mapped.fixture.storage.query(query).await.unwrap();
    let mut actual = Vec::new();
    while let Some(output) = reader.next().await.unwrap() {
        let QueryArrow::Batch(batch) = output else { continue };
        let batch = batch.as_record_batch();
        let x = batch.column(0).as_any().downcast_ref::<Float64Array>().unwrap();
        let y = batch.column(1).as_any().downcast_ref::<Float64Array>().unwrap();
        let points = x.values().iter().copied().zip(y.values().iter().copied());
        actual.extend(points);
    }
    black_box(reader.completion().unwrap());
    actual
}
