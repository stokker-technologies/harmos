/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Select Stream Rows by Scope, Item, Stream, Position and Source Time Through Column Scans

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroU32;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Third Party Imports
use arrow_array::{Array, Int64Array, RecordBatch, StructArray};

// Local Imports
use super::manager::fixture::{self, Fixture};
use harmos_domain::model::storage::query::{Query, RowSlice, Source, StreamSelection};
use harmos_domain::model::storage::{PayloadEncoding, RecordInput, SchemaKey, StreamInput};
use harmos_domain::schema::{
    Cardinality,
    graph::{Field, Kind, Schema},
};
use harmos_domain::{Identifier, Message};
use harmos_query::{
    QueryArrow,
    transform::{
        FieldPath, Transform,
        project::{Project, Projection},
    },
};

/* === Constants === */

const ROWS: i64 = 24;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos_domain::Message, Clone)]
struct Reading {
    value: i64,
}

/// One Selection and the Values It Must Return.
struct Case {
    scope: Option<&'static str>,
    item: Option<&'static str>,
    stream: Option<&'static str>,
    window: Option<(u64, u64)>,
    after: i64,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn schema() -> SchemaKey {
    SchemaKey {
        id: Identifier::new("stream.reading").unwrap(),
        version: NonZeroU32::MIN,
        payload_encoding: PayloadEncoding::PostcardV1,
    }
}

fn identity(value: i64) -> (&'static str, &'static str, &'static str) {
    (["a", "b"][value as usize % 2], ["x", "y"][value as usize / 2 % 2], ["s1", "s2"][value as usize / 4 % 2])
}

async fn setup() -> Fixture {
    let fixture = Fixture::new(fixture::config()).await;
    let definition = Schema {
        root: 0,
        representations: Default::default(),
        definitions: vec![vec![Field {
            name: "value".into(),
            tag: 1,
            kind: Kind::I64,
            cardinality: Cardinality::Required,
        }]],
    };
    fixture.storage.write_schema(schema(), definition).await.unwrap();
    let rows = (0..ROWS)
        .map(|value| {
            let (scope, item, stream) = identity(value);
            StreamInput {
                record: RecordInput {
                    schema: schema(),
                    scope: Some(Identifier::new(scope).unwrap()),
                    item: Identifier::new(item).unwrap(),
                    source: None,
                    source_time: Some(UNIX_EPOCH + Duration::from_secs(value as u64)),
                    payload: Reading { value }.encode(),
                },
                stream: Identifier::new(stream).unwrap(),
                sequence: value as u64,
            }
        })
        .collect();
    harmos_storage::conformance::append_rows(&fixture.storage, rows).await.unwrap();
    fixture.storage.flush().await.unwrap();
    fixture
}

async fn read(fixture: &Fixture, source: Source, transforms: Vec<Transform>) -> Vec<RecordBatch> {
    let query = Query {
        at: fixture.storage.get_saved_position(),
        source,
        merge: None,
        transforms,
        slice: RowSlice::default(),
    };
    let mut reader = fixture.storage.query(query).await.unwrap();
    let mut batches = Vec::new();
    while let Some(output) = reader.next().await.unwrap() {
        if let QueryArrow::Batch(batch) = output {
            batches.push(batch.as_record_batch().clone());
        }
    }
    batches
}

fn column(batch: &RecordBatch, path: &[&str]) -> Vec<i64> {
    let mut array = batch.column_by_name(path[0]).unwrap().clone();
    for name in &path[1..] {
        array = array.as_any().downcast_ref::<StructArray>().unwrap().column_by_name(name).unwrap().clone();
    }
    array.as_any().downcast_ref::<Int64Array>().unwrap().values().to_vec()
}

fn time(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/* === Tests === */

#[tokio::test]
async fn stream_queries_select_scope_item_stream_position_and_time() {
    let fixture = setup().await;
    let positions = read(
        &fixture,
        Source::Stream(StreamSelection {
            schema: schema(),
            scope: None,
            item: None,
            stream: None,
            source_start: None,
            source_end: None,
            after: 0,
        }),
        Vec::new(),
    )
    .await;
    let all = positions.iter().flat_map(|batch| column(batch, &["payload", "value"])).collect::<Vec<_>>();
    assert_eq!(all, (0..ROWS).collect::<Vec<_>>());
    let position = |value: i64| {
        positions
            .iter()
            .flat_map(|batch| {
                batch
                    .column_by_name("_storage")
                    .unwrap()
                    .as_any()
                    .downcast_ref::<StructArray>()
                    .unwrap()
                    .column_by_name("position")
                    .unwrap()
                    .as_any()
                    .downcast_ref::<arrow_array::UInt64Array>()
                    .unwrap()
                    .values()
                    .to_vec()
            })
            .nth(value as usize)
            .unwrap()
    };
    let cases = [
        Case {
            scope: Some("a"),
            item: None,
            stream: None,
            window: None,
            after: -1,
        },
        Case {
            scope: Some("b"),
            item: Some("y"),
            stream: None,
            window: None,
            after: -1,
        },
        Case {
            scope: None,
            item: None,
            stream: Some("s2"),
            window: Some((3, 17)),
            after: -1,
        },
        Case {
            scope: Some("a"),
            item: Some("x"),
            stream: Some("s1"),
            window: Some((1, 20)),
            after: 8,
        },
    ];
    for case in cases {
        let expected = (0..ROWS)
            .filter(|value| {
                let (scope, item, stream) = identity(*value);
                case.scope.is_none_or(|selected| selected == scope)
                    && case.item.is_none_or(|selected| selected == item)
                    && case.stream.is_none_or(|selected| selected == stream)
                    && case.window.is_none_or(|(start, end)| (start as i64..end as i64).contains(value))
                    && *value > case.after
            })
            .collect::<Vec<_>>();
        let selection = StreamSelection {
            schema: schema(),
            scope: case.scope.map(|value| Identifier::new(value).unwrap()),
            item: case.item.map(|value| Identifier::new(value).unwrap()),
            stream: case.stream.map(|value| Identifier::new(value).unwrap()),
            source_start: case.window.map(|(start, _)| time(start)),
            source_end: case.window.map(|(_, end)| time(end)),
            after: if case.after < 0 { 0 } else { position(case.after) },
        };
        let nested = read(&fixture, Source::Stream(selection.clone()), Vec::new()).await;
        assert_eq!(nested.iter().flat_map(|batch| column(batch, &["payload", "value"])).collect::<Vec<_>>(), expected);
        // A Payload-Only Projection and One Mixing Storage Fields Both Read Only Their Columns.
        for metadata in [false, true] {
            let mut fields = vec![Projection {
                field: FieldPath::from("payload.value"),
                name: "value".into(),
            }];
            if metadata {
                fields.push(Projection {
                    field: FieldPath::from("_storage.sequence"),
                    name: "sequence".into(),
                });
            }
            let projected = read(&fixture, Source::Stream(selection.clone()), vec![Transform::Project(Project { fields })]).await;
            assert_eq!(projected.iter().flat_map(|batch| column(batch, &["value"])).collect::<Vec<_>>(), expected);
        }
    }
    fixture.finish().await;
}

#[derive(harmos_domain::Message, Clone)]
struct Inner {
    store: String,
}

#[derive(harmos_domain::Message, Clone)]
struct Holder {
    value: i64,
    inner: Option<Inner>,
}

#[tokio::test]
async fn stream_queries_read_rows_that_leave_a_nested_message_unset() {
    // Rows Alternate Between a Set and an Unset Message of Required Fields
    let fixture = Fixture::new(fixture::config()).await;
    let key = SchemaKey {
        id: Identifier::new("stream.holder").unwrap(),
        ..schema()
    };
    let field = |name: &'static str, tag, kind, cardinality| Field {
        name: name.into(),
        tag,
        kind,
        cardinality,
    };
    let definition = Schema {
        root: 0,
        representations: Default::default(),
        definitions: vec![
            vec![
                field("value", 1, Kind::I64, Cardinality::Required),
                field("inner", 2, Kind::Message { definition: 1 }, Cardinality::Optional),
            ],
            vec![field("store", 1, Kind::String, Cardinality::Required)],
        ],
    };
    fixture.storage.write_schema(key.clone(), definition).await.unwrap();
    let rows = (0..ROWS)
        .map(|value| StreamInput {
            record: RecordInput {
                schema: key.clone(),
                scope: None,
                item: Identifier::new("x").unwrap(),
                source: None,
                source_time: Some(time(value as u64)),
                payload: Holder {
                    value,
                    inner: (value % 2 == 0).then(|| Inner { store: "s".into() }),
                }
                .encode(),
            },
            stream: Identifier::new("s").unwrap(),
            sequence: value as u64,
        })
        .collect();
    harmos_storage::conformance::append_rows(&fixture.storage, rows).await.unwrap();
    fixture.storage.flush().await.unwrap();

    // Whole Rows and a Projection of the Message Both Read Every Row
    let selection = StreamSelection {
        schema: key,
        scope: None,
        item: None,
        stream: None,
        source_start: None,
        source_end: None,
        after: 0,
    };
    let whole = read(&fixture, Source::Stream(selection.clone()), Vec::new()).await;
    let values = whole.iter().flat_map(|batch| column(batch, &["payload", "value"])).collect::<Vec<_>>();
    assert_eq!(values, (0..ROWS).collect::<Vec<_>>());
    let project = Project {
        fields: ["payload.inner", "payload.value"]
            .into_iter()
            .map(|name| Projection {
                field: FieldPath::from(name),
                name: name.into(),
            })
            .collect(),
    };
    let projected = read(&fixture, Source::Stream(selection), vec![Transform::Project(project)]).await;
    assert_eq!(projected.iter().map(RecordBatch::num_rows).sum::<usize>(), ROWS as usize);
}
