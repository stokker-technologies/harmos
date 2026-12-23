/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    future::{Future, poll_fn},
    num::{NonZeroU32, NonZeroUsize},
    sync::{Arc, atomic::Ordering},
    task::Poll,
    time::{Duration, UNIX_EPOCH},
};

// Third Party Imports
use arrow_array::{Float64Array, StringArray, UInt64Array};

// Local Imports
use crate::manager::backend;
use crate::manager::fixture::{self, Fixture};
use harmos_domain::config::SchemaSettings;
use harmos_domain::model::storage::catalog::object_schema;
use harmos_domain::schema::graph;
use harmos_domain::{Identified, Message, schema::Described};
use harmos_query::columnar::Cancellation;
use harmos_query::columnar::ColumnKind;
use harmos_query::columnar::ColumnPredicate;
use harmos_query::columnar::ColumnSource;
use harmos_query::columnar::TimeBounds;
use harmos_query::columnar::{self, ArrowScan, ScanEvidence};
use harmos_query::{arrow::ArrowBatch, source};
use harmos_storage::query::StreamSelection;
use harmos_storage::query::columnar::list_column_rows;
use harmos_storage::*;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos_domain::Message, Clone, Debug, Default)]
struct Sample {
    time_ns: i64,
    value: f64,
    unused: Vec<u8>,
}

#[derive(harmos_domain::Message)]
struct Reading {
    amplitude: f64,
}

#[derive(harmos_domain::Message, Clone)]
struct TextObject {
    id: String,
    value: u64,
    unused: Vec<u8>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Identified for TextObject {
    const ID: &'static str = "test.text-object";
}

impl StoredObject for TextObject {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::All;

    fn key(&self) -> &String {
        &self.id
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn nz(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}

/* === Tests === */

#[tokio::test]
async fn text_prefix_pages_match_filter_after_read_at_saved_object_revisions() {
    let history = backend::history();
    let catalog = ObjectCatalog {
        entries: vec![ObjectDefinition::of::<TextObject>()],
    };
    let primary = backend::Backend::with_catalog(catalog, history.clone());
    primary.create_session().await.unwrap();
    let key = object_schema::<TextObject>().unwrap();
    let graph = graph::Schema::from_declaration(TextObject::DEFINITION, &SchemaSettings::default()).unwrap();
    let schema = StorageSchema::new(StorageCursor { history: history.clone(), sequence: 1 }, key.clone(), graph);
    primary.append_schemas(StorageBatch::new(vec![schema.clone()]).into()).await.unwrap();
    let mut entries = Vec::new();
    for revision in 0..3 {
        for index in 0..48 {
            let prefix = ["other/", "group/", "grouped/", "é/", "group/"][index % 5];
            let value = TextObject {
                id: format!("{prefix}{index}"),
                value: (revision * 100 + index) as u64,
                unused: vec![7; 64],
            };
            let position = StorageCursor {
                history: history.clone(),
                sequence: entries.len() as u64 + 2,
            };
            entries.push(ObjectEntry {
                version: ObjectVersionToken::new(position.clone()),
                position,
                value: ObjectValue {
                    scope: None,
                    schema: key.clone(),
                    item: ObjectKey::new(&value.id, nz(256)).unwrap(),
                    payload: value.encode(),
                },
            });
        }
    }
    primary.append_object_revisions(StorageBatch::new(entries[..96].to_vec())).await.unwrap();
    let cut = StorageCursor { history: history.clone(), sequence: 97 };
    let saved = primary.create_snapshot(&cut).await.unwrap();
    primary.append_object_revisions(StorageBatch::new(entries[96..].to_vec())).await.unwrap();
    let current = primary.create_snapshot(&entries.last().unwrap().position).await.unwrap();

    for snapshot in [&saved, &current] {
        let read = ArrowScan {
            source: ColumnSource {
                kind: ColumnKind::Objects,
                schema: key.clone(),
            },
            columns: vec!["_storage.position".into(), "_storage.item".into(), "payload.value".into()],
            scope: None,
            predicate: None,
            time: None,
            start: 0,
            after: None,
            limits: ReadLimits { rows: nz(64), bytes: nz(65536) },
            work: ReadLimits { rows: nz(64), bytes: nz(65536) },
        };
        let all = collect_text_columns(&primary, snapshot, read.clone()).await.0;
        assert_eq!(all.len(), 48);
        for prefix in ["group/", "é/", "absent/"] {
            let expected = all.iter().filter(|(_, key, _)| key.starts_with(prefix)).cloned().collect::<Vec<_>>();
            for rows in [1, 3, 7] {
                let mut selected = read.clone();
                selected.limits.rows = nz(rows);
                selected.predicate = Some(ColumnPredicate {
                    column: "_storage.item".into(),
                    lower: None,
                    upper: None,
                    prefix: Some(prefix.into()),
                });
                let (actual, decoded, scanned) = collect_text_columns(&primary, snapshot, selected).await;
                assert_eq!(actual, expected);
                assert_eq!(decoded, expected.len());
                assert_eq!(scanned, all.len());
            }
        }
        let mut payload_prefix = read.clone();
        payload_prefix.predicate = Some(ColumnPredicate {
            column: "payload.id".into(),
            lower: None,
            upper: None,
            prefix: Some("group/".into()),
        });
        let expected = all.iter().filter(|(_, key, _)| key.starts_with("group/")).cloned().collect::<Vec<_>>();
        assert_eq!(collect_text_columns(&primary, snapshot, payload_prefix).await.0, expected);
        let mut byte_limited = read.clone();
        byte_limited.limits.bytes = nz(1536);
        byte_limited.predicate = Some(ColumnPredicate {
            column: "_storage.item".into(),
            lower: None,
            upper: None,
            prefix: Some("g".into()),
        });
        let expected = all.iter().filter(|(_, key, _)| key.starts_with('g')).cloned().collect::<Vec<_>>();
        assert_eq!(collect_text_columns(&primary, snapshot, byte_limited).await.0, expected);

        // Compare the Eager Reference Executor with the Staged Backend Executor.
        let rows =
            entries.iter().filter(|entry| entry.position.sequence <= snapshot.at.sequence).rev().take(48).cloned().collect::<Vec<_>>();
        let mut rows = rows;
        rows.sort_by_key(|entry| entry.position.sequence);
        let batch = columnar::objects(&schema, &rows).unwrap();
        let mut selected = read.clone();
        selected.predicate = Some(ColumnPredicate {
            column: "_storage.item".into(),
            lower: None,
            upper: None,
            prefix: Some("group/".into()),
        });
        let eager = columnar::finish_page(
            snapshot,
            &selected,
            &batch,
            ScanEvidence {
                complete: true,
                bytes: 0,
                columns: selected.required_columns(),
                payload_rows: rows.len(),
            },
            &Cancellation::default(),
        )
        .unwrap();
        let staged = list_column_rows(&primary, snapshot, &selected, &Cancellation::default()).await.unwrap();
        assert_eq!(staged.batch, eager.batch);
        let mut replayed = selected.clone();
        replayed.limits.rows = nz(1);
        replayed.after = list_column_rows(&primary, snapshot, &replayed, &Cancellation::default()).await.unwrap().next;
        assert!(replayed.after.is_some());
        replayed.predicate.as_mut().unwrap().prefix = Some("other/".into());
        assert!(list_column_rows(&primary, snapshot, &replayed, &Cancellation::default()).await.is_err());
    }
    primary.delete_snapshot(&saved).await.unwrap();
    primary.delete_snapshot(&current).await.unwrap();
    primary.delete_session().await.unwrap();
}

async fn collect_text_columns(
    primary: &dyn StorageBackend, snapshot: &BackendSnapshot, mut read: ArrowScan,
) -> (Vec<(u64, String, u64)>, usize, usize) {
    let mut result = Vec::new();
    let mut decoded = 0;
    let mut scanned = 0;
    loop {
        let page = list_column_rows(primary, snapshot, &read, &Cancellation::default()).await.unwrap();
        assert!(columnar::page_bytes(&page.batch).unwrap() <= read.limits.bytes.get());
        let positions = page.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap();
        let keys = page.batch.column(1).as_any().downcast_ref::<StringArray>().unwrap();
        let values = page.batch.column(2).as_any().downcast_ref::<UInt64Array>().unwrap();
        for row in 0..page.batch.num_rows() {
            result.push((positions.value(row), keys.value(row).to_owned(), values.value(row)));
        }
        decoded += page.payload_rows;
        scanned += page.scanned;
        if page.complete {
            break;
        }
        let next = page.next.unwrap();
        assert!(next.position > read.after.as_ref().map_or(read.start, |after| after.position));
        read.after = Some(next);
    }
    (result, decoded, scanned)
}

#[tokio::test]
async fn key_prefix_rejects_rows_before_decoding_their_payloads() {
    let history = backend::history();
    let primary = backend::Backend::new(history.clone());
    primary.create_session().await.unwrap();
    let key = SchemaKey {
        id: Identifier::new("prefix-record").unwrap(),
        version: NonZeroU32::MIN,
        payload_encoding: PayloadEncoding::PostcardV1,
    };
    let graph = graph::Schema::from_declaration(Sample::DEFINITION, &SchemaSettings::default()).unwrap();
    let schema = StorageSchema::new(StorageCursor { history: history.clone(), sequence: 1 }, key.clone(), graph);
    primary.append_schemas(StorageBatch::new(vec![schema]).into()).await.unwrap();
    let rows = (0..32)
        .map(|index| StoredRecord {
            position: StorageCursor {
                history: history.clone(),
                sequence: index + 2,
            },
            schema: key.clone(),
            scope: None,
            item: Identifier::new(if index == 31 { "group-match".to_owned() } else { format!("other-{index}") }).unwrap(),
            source: None,
            source_time: None,
            payload: if index == 31 {
                Sample {
                    time_ns: 1,
                    value: 42.0,
                    unused: vec![0; 1024],
                }
                .encode()
            } else {
                vec![255]
            },
        })
        .collect::<Vec<_>>();
    primary.append_records(StorageBatch::new(rows)).await.unwrap();
    let saved = primary.create_snapshot(&StorageCursor { history, sequence: 33 }).await.unwrap();
    let mut read = ArrowScan {
        source: ColumnSource { kind: ColumnKind::Records, schema: key },
        columns: vec!["payload.value".into()],
        scope: None,
        predicate: Some(ColumnPredicate {
            column: "_storage.item".into(),
            lower: None,
            upper: None,
            prefix: Some("group-".into()),
        }),
        time: None,
        start: 0,
        after: None,
        limits: ReadLimits { rows: nz(32), bytes: nz(8192) },
        work: ReadLimits { rows: nz(32), bytes: nz(65536) },
    };
    let page = list_column_rows(&primary, &saved, &read, &Cancellation::default()).await.unwrap();
    assert_eq!(page.payload_rows, 1);
    assert_eq!(page.scanned, 32);
    assert_eq!(page.batch.column(0).as_any().downcast_ref::<Float64Array>().unwrap().values(), &[42.0]);
    read.predicate.as_mut().unwrap().prefix = Some("missing-".into());
    let page = list_column_rows(&primary, &saved, &read, &Cancellation::default()).await.unwrap();
    assert_eq!(page.payload_rows, 0);
    assert_eq!(page.batch.num_rows(), 0);
    assert!(page.complete);
    read.columns = vec!["_storage.item".into()];
    read.predicate.as_mut().unwrap().prefix = Some("group-".into());
    let page = list_column_rows(&primary, &saved, &read, &Cancellation::default()).await.unwrap();
    assert_eq!(page.payload_rows, 0);
    assert_eq!(page.batch.num_rows(), 1);
    primary.delete_snapshot(&saved).await.unwrap();
    primary.delete_session().await.unwrap();
}

#[tokio::test]
async fn saved_windows_match_fallback_while_live_writes_and_cancellation_advance() {
    // Open Both Backends And Declare One Stored Shape.
    let history = backend::history();
    let policy = backend::storage_settings();
    let primary = backend::Backend::new(history.clone());
    let fallback = Arc::new(backend::Backend::new(history.clone()));
    primary.create_session().await.unwrap();
    fallback.create_session().await.unwrap();
    let key = SchemaKey {
        id: Identifier::new("sample").unwrap(),
        version: NonZeroU32::MIN,
        payload_encoding: PayloadEncoding::PostcardV1,
    };
    let graph = graph::Schema::from_declaration(Sample::DEFINITION, &SchemaSettings::default()).unwrap();
    let schema = StorageSchema::new(StorageCursor { history: history.clone(), sequence: 1 }, key.clone(), graph);
    primary.append_schemas(StorageBatch::new(vec![schema.clone()]).into()).await.unwrap();
    fallback.append_schemas(StorageBatch::new(vec![schema]).into()).await.unwrap();
    let records = (0..8)
        .map(|index| StoredRecord {
            position: StorageCursor {
                history: history.clone(),
                sequence: index + 2,
            },
            schema: key.clone(),
            scope: None,
            item: Identifier::new(format!("sample-{index}")).unwrap(),
            source: None,
            source_time: None,
            payload: Sample {
                time_ns: index as i64,
                value: index as f64,
                unused: vec![7; 1024],
            }
            .encode(),
        })
        .collect::<Vec<_>>();
    primary.append_records(StorageBatch::new(records.clone())).await.unwrap();
    fallback.append_records(StorageBatch::new(records.clone())).await.unwrap();
    let cut = StorageCursor { history: history.clone(), sequence: 9 };
    let saved = primary.create_snapshot(&cut).await.unwrap();
    let saved_fallback = fallback.create_snapshot(&cut).await.unwrap();

    // Save A Later Sample Without Changing Either Retained Cut.
    let mut late = records[4].clone();
    late.position.sequence = 10;
    primary.append_records(StorageBatch::new(vec![late.clone()])).await.unwrap();
    fallback.append_records(StorageBatch::new(vec![late])).await.unwrap();
    let read = ArrowScan {
        source: ColumnSource { kind: ColumnKind::Records, schema: key },
        columns: vec!["_storage.position".into(), "payload.value".into()],
        scope: None,
        predicate: Some(ColumnPredicate {
            column: "payload.value".into(),
            lower: Some(3.0),
            upper: Some(6.0),
            prefix: None,
        }),
        time: Some(TimeBounds {
            column: "payload.time_ns".into(),
            lower_ns: 2,
            upper_ns: 7,
        }),
        start: 0,
        after: None,
        limits: ReadLimits { rows: nz(2), bytes: nz(4096) },
        work: ReadLimits {
            rows: nz(4),
            bytes: policy.response.batch_bytes,
        },
    };
    for (backend, snapshot) in [(&primary as &dyn StorageBackend, &saved), (fallback.as_ref() as &dyn StorageBackend, &saved_fallback)] {
        let mut read = read.clone();
        let mut values = Vec::new();
        let mut positions = Vec::new();
        loop {
            let page = list_column_rows(backend, snapshot, &read, &Cancellation::default()).await.unwrap();
            values.extend_from_slice(page.batch.column(1).as_any().downcast_ref::<Float64Array>().unwrap().values());
            positions.extend_from_slice(page.batch.column(0).as_any().downcast_ref::<UInt64Array>().unwrap().values());

            if page.complete {
                break;
            }
            let next = page.next.unwrap();
            assert!(next.position > read.after.as_ref().map_or(read.start, |after| after.position));
            read.after = Some(next);
        }
        assert_eq!(values, vec![3.0, 4.0, 5.0]);
        assert_eq!(positions, vec![5, 6, 7]);
    }

    // Reject A Changed Plan And Cancel An Already Entered Fallback Read.
    let page = list_column_rows(&primary, &saved, &read, &Cancellation::default()).await.unwrap();
    let mut changed = read.clone();
    changed.after = page.next;
    changed.columns.reverse();
    assert!(list_column_rows(&primary, &saved, &changed, &Cancellation::default()).await.is_err());
    fallback.control.block_read.store(true, Ordering::SeqCst);
    let cancelled = Cancellation::default();
    let pending = {
        let fallback = fallback.clone();
        let snapshot = saved_fallback.clone();
        let read = read.clone();
        let cancel = cancelled.clone();
        tokio::spawn(async move { list_column_rows(fallback.as_ref(), &snapshot, &read, &cancel).await })
    };
    fallback.control.read_entered.notified().await;
    cancelled.cancel();
    fallback.control.read_release.notify_one();
    assert!(pending.await.unwrap().is_err());
    fallback.control.block_read.store(false, Ordering::SeqCst);

    // Refuse Released And Restarted Snapshot Tokens.
    primary.delete_snapshot(&saved).await.unwrap();
    assert!(list_column_rows(&primary, &saved, &read, &Cancellation::default()).await.is_err());
    primary.delete_session().await.unwrap();

    primary.create_session().await.unwrap();
    assert!(list_column_rows(&primary, &saved, &read, &Cancellation::default()).await.is_err());
    let current = primary.create_snapshot(&cut).await.unwrap();
    assert_ne!(current.token, saved.token);
    primary.delete_snapshot(&current).await.unwrap();
    primary.delete_session().await.unwrap();
    fallback.delete_snapshot(&saved_fallback).await.unwrap();
    fallback.delete_session().await.unwrap();
}

fn sample_columns(schema: &StorageSchema, scope: &Identifier, count: usize) -> writes::DecodedBatch {
    stream_columns(schema, scope, "columnar.samples", count)
}

fn stream_columns(schema: &StorageSchema, scope: &Identifier, stream: &str, count: usize) -> writes::DecodedBatch {
    let stream = Identifier::new(stream).unwrap();
    let rows = (0..count)
        .map(|index| StoredRow {
            record: StoredRecord {
                position: schema.position.clone(),
                schema: schema.key.clone(),
                scope: Some(scope.clone()),
                item: Identifier::new("execution").unwrap(),
                source: Some(Identifier::new("device").unwrap()),
                source_time: Some(UNIX_EPOCH + Duration::from_secs(index as u64)),
                payload: Sample {
                    time_ns: index as i64,
                    value: index as f64,
                    unused: vec![],
                }
                .encode(),
            },
            stream: stream.clone(),
            sequence: index as u64 + 1,
        })
        .collect::<Vec<_>>();
    writes::DecodedBatch {
        schema: schema.key.clone(),
        destination: stream,
        data: ArrowBatch::try_new(source::stream(schema, &rows).unwrap()).unwrap(),
    }
}

async fn columnar_fixture(settings: StorageSettings) -> (Fixture, StorageSchema) {
    let fixture = Fixture::new(settings).await;
    let key = SchemaKey {
        id: Identifier::new("sample.columns").unwrap(),
        version: NonZeroU32::MIN,
        payload_encoding: PayloadEncoding::PostcardV1,
    };
    let graph = graph::Schema::from_declaration(Sample::DEFINITION, &SchemaSettings::default()).unwrap();
    fixture.storage.write_schema(key.clone(), graph).await.unwrap();
    fixture.storage.flush().await.unwrap();
    let schema = fixture.storage.lookup_schema(&key).await.unwrap();
    (fixture, schema)
}

#[tokio::test]
async fn columnar_append_conformance_and_reopened_receipt() {
    let (fixture, schema) = columnar_fixture(backend::storage_settings()).await;
    let scope = Identifier::new("execution.columns").unwrap();
    let batch = sample_columns(&schema, &scope, 100);
    let (mutation, accepted) = conformance::columnar_appends(&fixture.storage, &scope, &batch).await.unwrap();
    let transient = fixture.data.create_snapshot(&accepted).await.unwrap();
    let snapshot = fixture.storage.snapshot(&accepted).await.unwrap();
    let retained = snapshot.retain(Some(&scope)).await.unwrap();
    drop(snapshot);
    let primary = fixture.data.clone();
    let reopened = fixture.storage.new_session().unwrap();
    fixture.finish().await;
    fixture::start(&reopened).await;
    conformance::columnar_reopened(&reopened, &scope, &batch, &mutation, &accepted).await.unwrap();

    // Session Tokens Expire While Scoped Columnar Ownership Survives.
    let selection = StreamSelection {
        schema: schema.key,
        scope: Some(scope),
        item: None,
        stream: Some(batch.destination),
        source_start: None,
        source_end: None,
        after: 0,
    };
    let page = ScanPage {
        after: 0,
        rows: nz(100),
        bytes: nz(64 * 1024),
    };
    assert!(primary.list_samples(&transient, &selection, page).await.is_err());
    let snapshot = primary.open_retained_snapshot(&retained).await.unwrap();
    let rows = primary.list_samples(&snapshot, &selection, page).await.unwrap();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows.last().unwrap().record.position, accepted);
    primary.delete_snapshot(&snapshot).await.unwrap();
    reopened.release_retained_snapshot(&retained).await.unwrap();
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn columnar_append_acceptance_waits_for_atomic_durability_and_bounds_batches() {
    let mut settings = backend::storage_settings();
    settings.request.max_pending_write_batches = NonZeroUsize::MIN;
    let (fixture, schema) = columnar_fixture(settings).await;
    let scope = Identifier::new("execution.columns").unwrap();
    let batch = sample_columns(&schema, &scope, 100);
    fixture.data.control.block_flush.store(true, Ordering::SeqCst);
    let (mutation, accepted) = conformance::columnar_pending(&fixture.storage, &scope, &batch).await.unwrap();
    let flushing = tokio::spawn({
        let storage = fixture.storage.clone();
        async move { storage.flush().await }
    });
    fixture.data.control.flush_entered.notified().await;
    assert!(!fixture.storage.mutation_durable(&mutation, &accepted).unwrap());
    assert_eq!(fixture.storage.append_sample_batch(Some(&mutation), Some(&scope), &batch).await.unwrap(), accepted);
    assert!(fixture.data.rows.lock().unwrap().is_empty());
    let second = MutationId {
        key: Identifier::new("second").unwrap(),
        ..mutation.clone()
    };
    let mut waiting = Box::pin(fixture.storage.append_sample_batch(Some(&second), Some(&scope), &batch));
    assert!(poll_fn(|context| Poll::Ready(waiting.as_mut().poll(context))).await.is_pending());
    assert_eq!(fixture.storage.status().pending_batches, 1);
    assert!(fixture.storage.status().pending_bytes <= fixture.storage.settings().request.max_pending_write_bytes.get());
    fixture.data.control.block_flush.store(false, Ordering::SeqCst);
    fixture.data.control.flush_release.notify_one();
    flushing.await.unwrap().unwrap();
    let second = waiting.await.unwrap();
    assert_eq!(second.sequence, accepted.sequence + 100);
    fixture.storage.flush().await.unwrap();
    assert!(fixture.storage.mutation_durable(&mutation, &accepted).unwrap());
    fixture.finish().await;
}

#[tokio::test]
async fn columnar_appends_from_every_stream_share_one_group_commit() {
    let (fixture, schema) = columnar_fixture(backend::storage_settings()).await;
    let scope = Identifier::new("execution.columns").unwrap();
    let window = fixture.storage.mutation_window().unwrap().id;
    let mutation = |key: &str| MutationId {
        window: window.clone(),
        key: Identifier::new(key).unwrap(),
    };
    let commits = fixture.data.control.committed_bytes.lock().unwrap().len();
    // Hold the Writer in Its First Commit While Other Streams Queue Behind It.
    fixture.data.control.block_flush.store(true, Ordering::SeqCst);
    let first = mutation("stream.0");
    let accepted =
        fixture.storage.append_sample_batch(Some(&first), Some(&scope), &stream_columns(&schema, &scope, "stream.0", 10)).await.unwrap();
    let flushing = tokio::spawn({
        let storage = fixture.storage.clone();
        async move { storage.flush().await }
    });
    fixture.data.control.flush_entered.notified().await;
    let mut queued = Vec::new();
    for index in 1..=3 {
        let id = mutation(&format!("stream.{index}"));
        let batch = stream_columns(&schema, &scope, &format!("stream.{index}"), 10);
        let through = fixture.storage.append_sample_batch(Some(&id), Some(&scope), &batch).await.unwrap();
        queued.push((id, through));
    }
    fixture.data.control.block_flush.store(false, Ordering::SeqCst);
    fixture.data.control.flush_release.notify_one();
    flushing.await.unwrap().unwrap();
    fixture.storage.flush().await.unwrap();
    // The First Commit, Then One Group for All Three Queued Streams.
    assert_eq!(fixture.data.control.committed_bytes.lock().unwrap().len(), commits + 2);
    assert_eq!(fixture.data.control.write_sizes.lock().unwrap().last(), Some(&1));
    assert!(fixture.storage.mutation_durable(&first, &accepted).unwrap());
    for (id, through) in &queued {
        assert!(fixture.storage.mutation_durable(id, through).unwrap());
    }
    assert_eq!(fixture.storage.get_saved_position(), queued.last().unwrap().1);
    assert_eq!(fixture.data.rows.lock().unwrap().len(), 40);
    fixture.finish().await;
}

#[tokio::test]
async fn columnar_append_refuses_oversized_retention_and_conflicting_metadata() {
    let mut settings = backend::storage_settings();
    settings.request.max_pending_write_bytes = nz(64 * 1024);
    let (fixture, schema) = columnar_fixture(settings).await;
    let scope = Identifier::new("execution.columns").unwrap();
    let oversized = sample_columns(&schema, &scope, 10_000);
    conformance::columnar_admission_bounds(&fixture.storage, &scope, &oversized).await.unwrap();
    let batch = sample_columns(&schema, &scope, 2);
    let mutation = MutationId {
        window: fixture.storage.mutation_window().unwrap().id,
        key: Identifier::new("refused").unwrap(),
    };
    let foreign = Identifier::new("foreign").unwrap();
    assert!(fixture.storage.append_sample_batch(Some(&mutation), Some(&foreign), &batch).await.is_err());
    let mut changed = batch.clone();
    changed.destination = foreign;
    assert!(fixture.storage.append_sample_batch(Some(&mutation), Some(&scope), &changed).await.is_err());
    let accepted = fixture.storage.append_sample_batch(Some(&mutation), Some(&scope), &batch).await.unwrap();
    assert_eq!(accepted.sequence, schema.position.sequence + 2);
    fixture.finish().await;
}

#[tokio::test]
async fn columnar_append_replays_after_lost_durable_acknowledgement() {
    let (fixture, schema) = columnar_fixture(backend::storage_settings()).await;
    let scope = Identifier::new("execution.columns").unwrap();
    let batch = sample_columns(&schema, &scope, 100);
    let mutation = MutationId {
        window: fixture.storage.mutation_window().unwrap().id,
        key: Identifier::new("lost.acknowledgement").unwrap(),
    };
    fixture.data.control.flush_failures.store(1, Ordering::SeqCst);
    let accepted = fixture.storage.append_sample_batch(Some(&mutation), Some(&scope), &batch).await.unwrap();
    assert!(fixture.storage.flush().await.is_err());
    assert_eq!(fixture.data.rows.lock().unwrap().len(), 100);
    assert!(!fixture.storage.mutation_durable(&mutation, &accepted).unwrap());
    fixture.storage.retry_transient_persistence();
    assert_eq!(fixture.storage.append_sample_batch(Some(&mutation), Some(&scope), &batch).await.unwrap(), accepted);
    fixture.storage.flush().await.unwrap();
    fixture.storage.wait_mutation_durable(&mutation, &accepted).await.unwrap();
    assert_eq!(fixture.data.rows.lock().unwrap().len(), 100);
    assert_eq!(fixture.data.control.write_sizes.lock().unwrap().last(), Some(&1));
    fixture.finish().await;
}

#[tokio::test]
async fn unidentified_columnar_appends_store_no_receipt_and_replay_by_range() {
    let (fixture, schema) = columnar_fixture(backend::storage_settings()).await;
    let scope = Identifier::new("execution.columns").unwrap();
    let receipts = fixture.data.mutation_receipts.lock().unwrap().len();
    fixture.data.control.flush_failures.store(1, Ordering::SeqCst);
    let through = fixture.storage.append_sample_batch(None, Some(&scope), &sample_columns(&schema, &scope, 100)).await.unwrap();
    // The Group Committed but Its Acknowledgement Was Lost; the Retry Finds Its Committed Range.
    assert!(fixture.storage.flush().await.is_err());
    fixture.storage.retry_transient_persistence();
    fixture.storage.flush().await.unwrap();
    assert_eq!(fixture.storage.get_saved_position(), through);
    assert_eq!(fixture.data.rows.lock().unwrap().len(), 100);
    assert_eq!(fixture.data.mutation_receipts.lock().unwrap().len(), receipts);
    fixture.finish().await;
}

#[tokio::test]
async fn columnar_appends_preserve_multiple_registered_schemas() {
    let (fixture, sample_schema) = columnar_fixture(backend::storage_settings()).await;
    let scope = Identifier::new("execution.columns").unwrap();
    let samples = sample_columns(&sample_schema, &scope, 2);
    let window = fixture.storage.mutation_window().unwrap().id;
    let first = MutationId {
        window: window.clone(),
        key: Identifier::new("sample.first").unwrap(),
    };
    fixture.storage.append_sample_batch(Some(&first), Some(&scope), &samples).await.unwrap();
    let key = SchemaKey {
        id: Identifier::new("reading.columns").unwrap(),
        ..sample_schema.key.clone()
    };
    let graph = graph::Schema::from_declaration(Reading::DEFINITION, &SchemaSettings::default()).unwrap();
    fixture.storage.write_schema(key.clone(), graph).await.unwrap();
    fixture.storage.flush().await.unwrap();
    let reading_schema = fixture.storage.lookup_schema(&key).await.unwrap();
    let stream = Identifier::new("columnar.readings").unwrap();
    let rows = [2.0, 3.0]
        .into_iter()
        .enumerate()
        .map(|(index, amplitude)| StoredRow {
            record: StoredRecord {
                position: reading_schema.position.clone(),
                schema: key.clone(),
                scope: Some(scope.clone()),
                item: Identifier::new("execution").unwrap(),
                source: None,
                source_time: None,
                payload: Reading { amplitude }.encode(),
            },
            stream: stream.clone(),
            sequence: index as u64 + 1,
        })
        .collect::<Vec<_>>();
    let readings = writes::DecodedBatch {
        schema: key.clone(),
        destination: stream.clone(),
        data: ArrowBatch::try_new(source::stream(&reading_schema, &rows).unwrap()).unwrap(),
    };
    let second = MutationId {
        window: window.clone(),
        key: Identifier::new("reading").unwrap(),
    };
    fixture.storage.append_sample_batch(Some(&second), Some(&scope), &readings).await.unwrap();
    let third = MutationId {
        window,
        key: Identifier::new("sample.repeat").unwrap(),
    };
    fixture.storage.append_sample_batch(Some(&third), Some(&scope), &samples).await.unwrap();
    fixture.storage.flush().await.unwrap();
    let cut = fixture.data.create_snapshot(&fixture.storage.get_saved_position()).await.unwrap();
    let selection = StreamSelection {
        schema: key,
        scope: Some(scope),
        item: None,
        stream: Some(stream),
        source_start: None,
        source_end: None,
        after: 0,
    };
    let page = ScanPage {
        after: 0,
        rows: nz(10),
        bytes: nz(64 * 1024),
    };
    let actual = fixture.data.list_samples(&cut, &selection, page).await.unwrap();
    assert_eq!(
        actual.iter().map(|row| row.record.payload.clone()).collect::<Vec<_>>(),
        rows.iter().map(|row| row.record.payload.clone()).collect::<Vec<_>>()
    );
    let selection = StreamSelection {
        schema: sample_schema.key,
        stream: Some(samples.destination),
        ..selection
    };
    let actual = fixture.data.list_samples(&cut, &selection, page).await.unwrap();
    assert_eq!(actual.len(), 4);
    fixture.data.delete_snapshot(&cut).await.unwrap();
    fixture.finish().await;
}

#[tokio::test]
async fn columnar_watch_pages_replay_complete_frontiers_and_resync_scope_deletion() {
    // Register Accepted, Durable and Filtered Followers Before Admission.
    let mut settings = backend::storage_settings();
    settings.response.batch_bytes = NonZeroUsize::MIN;
    let (fixture, schema) = columnar_fixture(settings).await;
    let opening = fixture.storage.get_saved_position();
    let scope = Identifier::new("watched.columns").unwrap();
    let batch = sample_columns(&schema, &scope, 3);
    let selection = StreamSelection {
        schema: schema.key,
        scope: Some(scope.clone()),
        item: None,
        stream: Some(batch.destination.clone()),
        source_start: None,
        source_end: None,
        after: 0,
    };
    let mut accepted = fixture.storage.follow::<StoredRow>(Some(&opening), selection.clone()).await.unwrap();
    let mut durable = fixture.storage.follow::<StoredRow>(Some(&opening), selection.clone()).await.unwrap();
    let prefix = StreamSelection {
        source_start: Some(UNIX_EPOCH),
        source_end: Some(UNIX_EPOCH + Duration::from_secs(2)),
        ..selection.clone()
    };
    let mut filtered = fixture.storage.follow::<StoredRow>(Some(&opening), prefix).await.unwrap();
    let mutation = MutationId {
        window: fixture.storage.mutation_window().unwrap().id,
        key: Identifier::new("watch.columns").unwrap(),
    };
    let through = fixture.storage.append_sample_batch(Some(&mutation), Some(&scope), &batch).await.unwrap();

    // Accepted Followers Project Columns Before the Backend Commits.
    let page = accepted.next().await.unwrap();
    assert_eq!(page.entries().len(), 3);
    for (index, row) in page.entries().iter().enumerate() {
        assert_eq!(row.record.position.sequence, opening.sequence + index as u64 + 1);
        assert_eq!(row.sequence, index as u64 + 1);
        let sample = Sample::decode(&row.record.payload).unwrap();
        assert_eq!(sample.value, index as f64);
    }
    drop(accepted);
    fixture.storage.flush().await.unwrap();

    // Bounded Pages and Historical Resume Never Publish an Interior Cut.
    let mut replay = fixture.storage.follow::<StoredRow>(Some(&opening), selection).await.unwrap();
    for index in 0..3 {
        let (page, cursor) = durable.next_durable().await.unwrap();
        let (replayed, resumed) = replay.next_durable().await.unwrap();
        assert_eq!(page.entries().len(), 1);
        assert_eq!(page.entries()[0].record.position.sequence, opening.sequence + index + 1);
        assert_eq!(cursor, if index == 2 { through.clone() } else { opening.clone() });
        assert_eq!(resumed, cursor);
        assert_eq!(replayed.entries(), page.entries());
        if index < 2 {
            assert!(fixture.storage.snapshot(&page.entries()[0].record.position).await.is_err());
        }
    }

    // An Unmatched Suffix Advances Only After the Complete Batch Is Scanned.
    for _ in 0..2 {
        let (page, cursor) = filtered.next_durable().await.unwrap();
        assert_eq!(page.entries().len(), 1);
        assert_eq!(cursor, opening);
    }
    let (page, cursor) = filtered.next_durable().await.unwrap();
    assert!(page.entries().is_empty());
    assert_eq!(cursor, through);

    // Deleting the Watched Scope Requires Resync for Every Durable Observer.
    let deletion = MutationId {
        key: Identifier::new("watch.delete").unwrap(),
        ..mutation
    };
    fixture.storage.mutate_once(&deletion, vec![MutationItem::DeleteScope(scope)]).await.unwrap();
    assert!(matches!(durable.next_durable().await, Err(Error::Gap { .. })));
    assert!(matches!(replay.next_durable().await, Err(Error::Gap { .. })));
    assert!(matches!(filtered.next_durable().await, Err(Error::Gap { .. })));
    drop((durable, replay, filtered));
    fixture.finish().await;
}
