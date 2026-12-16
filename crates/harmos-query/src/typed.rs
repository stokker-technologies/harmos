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
use std::marker::PhantomData;
use std::num::NonZeroUsize;

// Third Party Imports

// Local Imports
use crate::batches::QueryFuture;
use crate::{BackendFailure, Error, Result};
use harmos_domain::model::storage::catalog::decode_admitted;
use harmos_domain::model::storage::query::{ObjectVersions, RecordSelection, StreamSelection};
use harmos_domain::model::storage::{
    ObjectCatalog, ObjectEntry, ObjectRevision, ReadBatch, ReadPages, SchemaKey, StorageCursor, StoredObject, StoredRecord, StoredRow,
};
use harmos_domain::{MemorySize, Message};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct ObjectRead<'a, T: StoredObject> {
    pub at: StorageCursor,
    pub key: Option<&'a T::Key>,
    pub versions: ObjectVersions,
}

pub struct RecordRead {
    pub at: StorageCursor,
    pub selection: RecordSelection,
    pub after: u64,
    /// Older Shapes of `selection.schema`; Their Records Are Read Too and Upgraded on Decode.
    pub superseded: Vec<SupersededRecord>,
}

/// One Older Record Shape and the Step That Rewrites It as the Next Shape's Bytes.
#[derive(Clone, Debug)]
pub struct SupersededRecord {
    pub schema: SchemaKey,
    pub next: SchemaKey,
    upgrade: fn(&[u8]) -> Result<Vec<u8>>,
}

pub struct StreamRead {
    pub at: StorageCursor,
    pub selection: StreamSelection,
}

pub struct StreamReader {
    pages: DecodedPages<StoredRow>,
}

pub struct ObjectReader<T> {
    pages: DecodedPages<ObjectEntry>,
    schema: SchemaKey,
    upgrades: Option<Upgrades>,
    _value: PhantomData<fn() -> T>,
}

/// The Catalog That Upgrades Superseded Revisions to the Reader's Definition.
struct Upgrades {
    catalog: ObjectCatalog,
    max_payload_bytes: NonZeroUsize,
}

pub struct RecordReader<T> {
    pages: DecodedPages<StoredRecord>,
    upgrades: Option<RecordUpgrades>,
    _payload: PhantomData<fn() -> T>,
}

/// The Target Shape and the Steps That Reach It From Each Superseded Shape.
struct RecordUpgrades {
    schema: SchemaKey,
    steps: Vec<SupersededRecord>,
}

struct DecodedPages<E> {
    source: Option<Box<dyn PageSource<E>>>,
    failed: bool,
}

/* === Enums === */

/* === Traits === */

pub trait PageSource<E>: Send {
    fn next(&mut self) -> QueryFuture<'_, Option<ReadBatch<Vec<E>>>>;
}

/* === Implementations === */

impl<E> DecodedPages<E> {
    fn new(source: Box<dyn PageSource<E>>) -> Self {
        Self { source: Some(source), failed: false }
    }
    async fn next<V: MemorySize>(&mut self, build: impl Fn(E) -> Result<V>) -> Result<Option<ReadBatch<Vec<V>>>> {
        if self.failed {
            return Err(Error::NotReady { domain: "read failed typed query" });
        }
        let Some(source) = &mut self.source else {
            return Ok(None);
        };
        self.failed = true;
        let page = source.next().await?;
        let Some(page) = page else {
            self.source = None;
            self.failed = false;
            return Ok(None);
        };
        let values = page.try_map(|entries| entries.into_iter().map(build).collect::<Result<Vec<_>>>())?;
        self.failed = false;
        Ok(Some(values))
    }
}

impl StreamReader {
    pub fn new(source: Box<dyn PageSource<StoredRow>>) -> Self {
        Self { pages: DecodedPages::new(source) }
    }
}

impl<T> ObjectReader<T> {
    pub fn new(source: Box<dyn PageSource<ObjectEntry>>, schema: SchemaKey) -> Self {
        Self {
            pages: DecodedPages::new(source),
            schema,
            upgrades: None,
            _value: PhantomData,
        }
    }

    /// Read Every Stored Revision of the Definition, Upgrading Superseded Ones Through `catalog`.
    pub fn upgrading(
        source: Box<dyn PageSource<ObjectEntry>>, schema: SchemaKey, catalog: ObjectCatalog, max_payload_bytes: NonZeroUsize,
    ) -> Self {
        Self {
            pages: DecodedPages::new(source),
            schema,
            upgrades: Some(Upgrades { catalog, max_payload_bytes }),
            _value: PhantomData,
        }
    }
}

impl<T> RecordReader<T> {
    pub fn new(source: Box<dyn PageSource<StoredRecord>>) -> Self {
        Self {
            pages: DecodedPages::new(source),
            upgrades: None,
            _payload: PhantomData,
        }
    }

    /// Read Records of `schema` and of Its Superseded Shapes, Upgrading the Latter on Decode.
    pub fn upgrading(source: Box<dyn PageSource<StoredRecord>>, schema: SchemaKey, steps: Vec<SupersededRecord>) -> Result<Self> {
        validate_record_upgrades(&schema, &steps)?;
        Ok(Self {
            pages: DecodedPages::new(source),
            upgrades: Some(RecordUpgrades { schema, steps }),
            _payload: PhantomData,
        })
    }
}

impl SupersededRecord {
    /// Declare `Old`, Stored as `schema`, as Superseded by `Old::Next`, Stored as `next`.
    pub fn of<Old>(schema: SchemaKey, next: SchemaKey) -> Self
    where
        Old: Message + harmos_domain::Superseded,
        Old::Next: Message,
    {
        Self {
            schema,
            next,
            upgrade: upgrade_record::<Old>,
        }
    }
}

impl RecordUpgrades {
    fn apply(&self, schema: SchemaKey, payload: Vec<u8>) -> Result<(SchemaKey, Vec<u8>)> {
        let (mut schema, mut payload) = (schema, payload);
        for _ in 0..=self.steps.len() {
            if schema == self.schema {
                return Ok((schema, payload));
            }
            let Some(step) = self.steps.iter().find(|step| step.schema == schema) else {
                break;
            };
            payload = (step.upgrade)(&payload)?;
            schema = step.next.clone();
        }
        Err(Error::backend(
            "upgrade record",
            BackendFailure::Corrupt,
            std::io::Error::other(format!("stored record revision {} of {} has no upgrade path", schema.version, schema.id)),
        ))
    }
}

impl StreamReader {
    pub async fn next(&mut self) -> Result<Option<ReadBatch<Vec<StoredRow>>>> {
        self.pages.next(Ok).await
    }
}

impl<T: StoredObject> ObjectReader<T> {
    #[tracing::instrument(name = "storage.query.typed.next", level = "trace", skip_all)]
    pub async fn next(&mut self) -> Result<Option<ReadBatch<Vec<ObjectRevision<T>>>>> {
        let schema = &self.schema;
        let upgrades = &self.upgrades;
        self.pages
            .next(|entry| {
                let value = match upgrades {
                    Some(upgrades) if entry.value.schema != *schema => {
                        upgrades.catalog.decode_current::<T>(&entry.value, upgrades.max_payload_bytes)?
                    }
                    _ => decode_admitted::<T>(&entry.value, schema)?,
                };
                Ok(ObjectRevision {
                    value,
                    position: entry.position,
                    version: entry.version,
                })
            })
            .await
    }

    #[tracing::instrument(name = "storage.query.typed.collect", level = "trace", skip_all)]
    pub async fn collect(mut self) -> Result<ReadPages<ObjectRevision<T>>> {
        let mut pages = Vec::new();
        while let Some(page) = self.next().await? {
            pages.try_reserve(1).map_err(|_| Error::ResourceExhausted { resource: "typed page collection" })?;
            pages.push(page);
        }
        Ok(ReadBatch::new(pages))
    }
}

impl<T: Message + MemorySize> RecordReader<T> {
    #[tracing::instrument(name = "storage.query.typed.next", level = "trace", skip_all)]
    pub async fn next(&mut self) -> Result<Option<ReadBatch<Vec<StoredRecord<T>>>>> {
        self.pages
            .next(|record| {
                let (schema, payload) = match &self.upgrades {
                    Some(upgrades) => upgrades.apply(record.schema, record.payload)?,
                    None => (record.schema, record.payload),
                };
                Ok(StoredRecord {
                    payload: T::decode(&payload).map_err(|error| Error::backend("decode record", BackendFailure::Corrupt, error))?,
                    position: record.position,
                    schema,
                    scope: record.scope,
                    item: record.item,
                    source: record.source,
                    source_time: record.source_time,
                })
            })
            .await
    }

    #[tracing::instrument(name = "storage.query.typed.collect", level = "trace", skip_all)]
    pub async fn collect(mut self) -> Result<ReadPages<StoredRecord<T>>> {
        let mut pages = Vec::new();
        while let Some(page) = self.next().await? {
            pages.try_reserve(1).map_err(|_| Error::ResourceExhausted { resource: "typed page collection" })?;
            pages.push(page);
        }
        Ok(ReadBatch::new(pages))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn upgrade_record<Old>(payload: &[u8]) -> Result<Vec<u8>>
where
    Old: Message + harmos_domain::Superseded,
    Old::Next: Message,
{
    let old = Old::decode(payload).map_err(|error| Error::backend("decode superseded record", BackendFailure::Corrupt, error))?;
    let next = old.upgrade().map_err(|error| Error::backend("upgrade record", BackendFailure::Corrupt, error))?;
    Ok(next.encode())
}

// Every Step Stays Within One Id, Is Declared Once and Reaches `schema` Without a Cycle.
fn validate_record_upgrades(schema: &SchemaKey, steps: &[SupersededRecord]) -> Result<()> {
    let invalid = |reason| Err(Error::InvalidInput { field: "superseded records", reason });
    for (index, step) in steps.iter().enumerate() {
        if step.schema.id != schema.id || step.next.id != schema.id {
            return invalid("superseded record shapes must keep the selected schema id");
        }
        if step.schema == *schema || steps[..index].iter().any(|other| other.schema == step.schema) {
            return invalid("each superseded record shape is declared once and differs from the selected one");
        }
        let mut next = &step.next;
        for _ in 0..steps.len() {
            if next == schema {
                break;
            }
            match steps.iter().find(|other| other.schema == *next) {
                Some(other) => next = &other.next,
                None => return invalid("every superseded record shape must reach the selected schema"),
            }
        }
        if next != schema {
            return invalid("superseded record shapes must not form a cycle");
        }
    }
    Ok(())
}

/* === Tests === */
