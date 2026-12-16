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
use std::fmt;
use std::num::{NonZeroU32, NonZeroUsize};
// Third Party Imports
// Local Imports
use crate::model::storage::{ObjectRetention, ObjectValue, SchemaKey, check_length, invalid, object_key};
use crate::{Error, Identified, Identifier, MemorySize, Result, schema};

/* === Constants === */

const MAX_DEFINITIONS: usize = 4096;
const MAX_IDENTITY_BYTES: usize = 1024;

const VALIDATION_BYTES: usize = 8 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Copy, Debug)]
pub struct ObjectDefinition {
    type_id: fn() -> std::any::TypeId,
    schema: fn() -> Result<SchemaKey>,
    declaration: schema::declaration::Definition,
    retention: ObjectRetention,
    verify: fn(&ObjectValue, NonZeroUsize) -> Result<()>,

    verify_admitted: fn(&ObjectValue, NonZeroUsize, usize) -> Result<()>,
    upgrade: Option<fn() -> Upgrade>,
}

/// The Declared Step From a Superseded Stored Shape to Its Successor.
#[derive(Clone, Copy, Debug)]
struct Upgrade {
    next: fn() -> Result<SchemaKey>,
    apply: fn(&ObjectValue, NonZeroUsize) -> Result<ObjectValue>,
}

#[derive(Clone, Debug, Default)]
pub struct ObjectCatalog {
    entries: Vec<ObjectDefinition>,
}

pub struct ObjectHandle<T: StoredObject> {
    definition: ObjectDefinition,
    marker: std::marker::PhantomData<fn() -> T>,
}

struct KeyMatch<'a> {
    expected: &'a str,
    offset: usize,
}

/* === Enums === */

/* === Traits === */

pub trait StoredObject: Identified + schema::Described + crate::Message + MemorySize + 'static {
    type Key: fmt::Display + ?Sized;

    const RETENTION: ObjectRetention;

    fn key(&self) -> &Self::Key;

    fn scope(&self) -> Option<&Identifier> {
        None
    }

    fn validate(&self) -> Result<()> {
        Ok(())
    }
}

/// A Stored Shape Replaced by a Newer Definition of the Same Identity. Register Objects With
/// `ObjectDefinition::superseded`, Transactions With `StateCatalog::superseded` and Records With
/// `RecordRegistry::superseded`; Stored Revisions Then Upgrade on Read and Replay.
/// Superseded Types Are Read-Only: Writes and Typed Reads Use the Current Definition.
pub trait Superseded: Sized {
    type Next;

    /// Pure and Deterministic: Replaying One Cut Must Yield One Value. The Key and Scope Must Not Change.
    fn upgrade(self) -> Result<Self::Next>;

    /// Convert at an Edge, Such as an Export or an Older Client; Never Used to Rewrite Storage.
    fn downgrade(_next: Self::Next) -> Result<Self> {
        Err(invalid("this stored shape declares no downgrade"))
    }
}

/* === Implementations === */

impl ObjectCatalog {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn entry(mut self, entry: ObjectDefinition) -> Self {
        self.entries.push(entry);
        self
    }
    pub fn extend(mut self, catalog: Self) -> Self {
        self.entries.extend(catalog.entries);
        self
    }
    pub fn build(self) -> Result<Self> {
        self.validate()?;
        Ok(self)
    }
    pub fn definitions(&self) -> &[ObjectDefinition] {
        &self.entries
    }
    pub fn definition_count(&self) -> usize {
        self.entries.len()
    }
    pub fn handle<T: StoredObject>(&self) -> Result<ObjectHandle<T>> {
        self.validate()?;
        let definition = self
            .entries
            .iter()
            .find(|entry| (entry.type_id)() == std::any::TypeId::of::<T>())
            .copied()
            .ok_or_else(|| invalid("object type is absent from the catalog"))?;
        if definition.upgrade.is_some() {
            return Err(invalid("object type is superseded; use its current definition"));
        }
        Ok(ObjectHandle {
            definition,
            marker: std::marker::PhantomData,
        })
    }
    pub fn encode<T: StoredObject>(&self, value: &T, max_payload_bytes: NonZeroUsize) -> Result<ObjectValue> {
        self.handle::<T>()?.encode(value, max_payload_bytes)
    }
    pub fn decode<T: StoredObject>(&self, value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<T> {
        self.handle::<T>()?.decode(value, max_payload_bytes)
    }

    /// Whether Any Superseded Shape of `id` Is Registered.
    pub fn has_superseded(&self, id: &Identifier) -> Result<bool> {
        for definition in self.definitions().iter().filter(|definition| definition.is_superseded()) {
            if definition.schema()?.id == *id {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Decode a Stored Revision as `T`, Upgrading Superseded Shapes Through Their Declared Steps.
    /// A Revision Without a Path to `T` Is Refused Rather Than Converted.
    pub fn decode_current<T: StoredObject>(&self, value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<T> {
        let schema = object_schema::<T>()?;
        if value.schema == schema {
            return decode_admitted::<T>(value, &schema);
        }
        let mut current = self.definition(&value.schema)?.upgrade_value(value, max_payload_bytes)?;
        for _ in 0..MAX_DEFINITIONS {
            if current.schema == schema {
                return decode_admitted::<T>(&current, &schema);
            }
            current = self.definition(&current.schema)?.upgrade_value(&current, max_payload_bytes)?;
        }
        Err(invalid("object upgrades do not reach the requested definition"))
    }
    pub fn validate(&self) -> Result<()> {
        let count = self.definition_count();
        if count > MAX_DEFINITIONS {
            return Err(invalid("object catalog exceeds its definition limit"));
        }
        let entries = self.definitions();
        let mut visited = 0usize;
        entries.iter().try_for_each(|_| {
            visited += 1;
            if visited > count {
                return Err(invalid("object catalog projection count differs"));
            }
            Ok(())
        })?;
        if visited != count {
            return Err(invalid("object catalog projection count differs"));
        }
        let bytes = count
            .checked_mul(std::mem::size_of::<(SchemaKey, ObjectRetention)>() + MAX_IDENTITY_BYTES)
            .and_then(|bytes| bytes.checked_add(MAX_IDENTITY_BYTES + std::mem::size_of::<Vec<(SchemaKey, ObjectRetention)>>()))
            .ok_or_else(|| invalid("object catalog validation size overflow"))?;
        if bytes > VALIDATION_BYTES {
            return Err(invalid("object catalog exceeds its validation byte limit"));
        }
        let mut identities = Vec::with_capacity(count);
        entries.iter().try_for_each(|entry| {
            if identities.len() >= count {
                return Err(invalid("object catalog projection count differs"));
            }
            let key = entry.schema()?;
            if key.id.as_str().len() > MAX_IDENTITY_BYTES {
                return Err(invalid("object schema identity exceeds its byte limit"));
            }
            let mut settings = crate::config::SchemaSettings::default();
            settings.preparation_bytes = NonZeroUsize::new(settings.preparation_bytes.get().min(VALIDATION_BYTES - bytes))
                .ok_or_else(|| invalid("object schema preparation exceeds allowance"))?;
            entry.graph(&settings)?;
            identities.push((key, entry.retention));
            Ok(())
        })?;
        if identities.len() != count {
            return Err(invalid("object catalog projection count differs"));
        }
        identities.sort_unstable_by(|(left, _), (right, _)| (left.id.as_str(), left.version).cmp(&(right.id.as_str(), right.version)));
        for pair in identities.windows(2) {
            if pair[0].0.id == pair[1].0.id {
                if pair[0].1 != pair[1].1 {
                    return Err(invalid("codec versions disagree on object retention"));
                }
                if pair[0].0.version == pair[1].0.version {
                    return Err(invalid("duplicate object schema identity and version"));
                }
            }
        }
        self.validate_upgrades(count)
    }

    /// Each Superseded Shape Names a Registered Successor of Its Identity, and Following
    /// Successors Reaches a Current Definition Without a Cycle.
    fn validate_upgrades(&self, count: usize) -> Result<()> {
        for entry in self.definitions() {
            let mut cursor = *entry;
            let mut steps = 0usize;
            while let Some(upgrade) = cursor.upgrade.map(|upgrade| upgrade()) {
                let from = cursor.schema()?;
                let next = (upgrade.next)()?;
                if next.id != from.id {
                    return Err(invalid("an object upgrade changes its schema identity"));
                }
                cursor = self.definition(&next).map_err(|_| invalid("an object upgrade targets an unregistered definition"))?;
                steps += 1;
                if steps > count {
                    return Err(invalid("object upgrades form a cycle"));
                }
            }
        }
        Ok(())
    }

    pub fn validate_value(&self, value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<()> {
        self.validate()?;
        check_length(value.payload.len(), max_payload_bytes)?;
        let mut verify = None;
        self.definitions().iter().try_for_each(|entry| {
            if verify.is_none() && entry.schema()? == value.schema {
                verify = Some(entry.verify);
            }
            Ok::<(), Error>(())
        })?;
        match verify {
            Some(verify) => verify(value, max_payload_bytes),
            None => Err(invalid("object schema is absent from the catalog")),
        }
    }
}
impl<T: StoredObject> ObjectHandle<T> {
    pub fn definition(&self) -> ObjectDefinition {
        self.definition
    }
    pub fn encode(&self, value: &T, max_payload_bytes: NonZeroUsize) -> Result<ObjectValue> {
        encode::<T>(value, max_payload_bytes)
    }

    pub fn decode(&self, value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<T> {
        decode::<T>(value, max_payload_bytes)
    }
}

impl ObjectDefinition {
    pub fn retention(&self) -> ObjectRetention {
        self.retention
    }

    pub fn schema(&self) -> Result<SchemaKey> {
        (self.schema)()
    }

    pub fn declaration(&self) -> schema::declaration::Definition {
        self.declaration
    }

    pub fn graph(&self, settings: &crate::config::SchemaSettings) -> Result<schema::graph::Schema> {
        schema::graph::Schema::from_declaration(self.declaration, settings)
            .map_err(|_| invalid("invalid object schema or preparation allowance"))
    }

    pub fn validate_admitted(&self, value: &ObjectValue, payload: NonZeroUsize, allowance: usize) -> Result<()> {
        check_length(value.payload.len(), payload)?;
        check_length(value.item.as_str().len(), payload)?;
        (self.verify_admitted)(value, payload, allowance)
    }
}

impl ObjectDefinition {
    pub const fn of<T: StoredObject>() -> Self {
        Self {
            type_id: std::any::TypeId::of::<T>,
            schema: object_schema::<T>,
            declaration: T::DEFINITION,
            retention: T::RETENTION,
            verify: verify::<T>,
            verify_admitted: verify_admitted::<T>,
            upgrade: None,
        }
    }

    /// Register a Superseded Shape: Its Revisions Stay Readable and Upgrade to `T::Next` on Read.
    pub const fn superseded<T: Superseded + StoredObject>() -> Self
    where
        T::Next: StoredObject,
    {
        Self {
            type_id: std::any::TypeId::of::<T>,
            schema: object_schema::<T>,
            declaration: T::DEFINITION,
            retention: T::RETENTION,
            verify: verify::<T>,
            verify_admitted: verify_admitted::<T>,
            upgrade: Some(upgrade_of::<T>),
        }
    }

    pub fn is_superseded(&self) -> bool {
        self.upgrade.is_some()
    }

    fn upgrade_value(&self, value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<ObjectValue> {
        let upgrade = self
            .upgrade
            .map(|upgrade| upgrade())
            .ok_or_else(|| invalid("stored object revision has no path to the requested definition"))?;
        (upgrade.apply)(value, max_payload_bytes)
    }
}

impl ObjectCatalog {
    pub fn definition(&self, key: &SchemaKey) -> Result<ObjectDefinition> {
        let mut found = None;
        self.definitions().iter().try_for_each(|entry| {
            if found.is_none() && entry.schema()? == *key {
                found = Some(*entry);
            }
            Ok::<(), Error>(())
        })?;
        found.ok_or_else(|| invalid("object schema is absent from the catalog"))
    }
    pub fn retention(&self, key: &SchemaKey) -> Result<ObjectRetention> {
        let mut retention = ObjectRetention::All;
        self.definitions().iter().try_for_each(|entry| {
            if entry.schema()? == *key {
                retention = entry.retention();
            }
            Ok::<(), Error>(())
        })?;
        Ok(retention)
    }
}

impl fmt::Write for KeyMatch<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let rest = self.expected.get(self.offset..).ok_or(fmt::Error)?;
        if !rest.starts_with(value) {
            return Err(fmt::Error);
        }
        self.offset += value.len();
        Ok(())
    }
}

/* === Public Functions === */

pub fn object_schema<T: StoredObject>() -> Result<SchemaKey> {
    let (id, version) = T::definition();
    if id.as_str().len() > MAX_IDENTITY_BYTES {
        return Err(invalid("object schema identity exceeds its byte limit"));
    }
    Ok(SchemaKey {
        payload_encoding: crate::model::storage::PayloadEncoding::PostcardV1,
        id: Identifier::new(id.as_str()).map_err(|_| invalid("invalid object schema identity"))?,
        version: NonZeroU32::new(version).ok_or_else(|| invalid("zero object schema version"))?,
    })
}

pub fn decode_admitted<T: StoredObject>(value: &ObjectValue, schema: &SchemaKey) -> Result<T> {
    if &value.schema != schema {
        return Err(invalid("object schema does not match the requested type"));
    }
    let decoded = T::decode(&value.payload).map_err(|error| Error::Corrupt {
        operation: "decode object",
        source: error,
    })?;
    decoded.validate()?;
    let mut key = KeyMatch { expected: value.item.as_str(), offset: 0 };
    fmt::write(&mut key, format_args!("{}", decoded.key())).map_err(|_| invalid("decoded object identity differs from stored key"))?;
    if key.offset != value.item.as_str().len() {
        return Err(invalid("decoded object identity differs from stored key"));
    }
    Ok(decoded)
}

/* === Private Functions === */

fn encode<T: StoredObject>(value: &T, max_payload_bytes: NonZeroUsize) -> Result<ObjectValue> {
    value.validate()?;
    let schema = object_schema::<T>()?;
    let item = object_key(value.key(), max_payload_bytes)?;
    let length = value.encoded_size();
    check_length(length, max_payload_bytes)?;
    let payload = value.encode();
    if payload.len() != length {
        return Err(invalid("object codec reported an inconsistent length"));
    }
    Ok(ObjectValue {
        schema,
        item,
        payload,
        scope: value.scope().cloned(),
    })
}

fn upgrade_of<T: Superseded + StoredObject>() -> Upgrade
where
    T::Next: StoredObject,
{
    Upgrade {
        next: object_schema::<T::Next>,
        apply: upgrade::<T>,
    }
}

fn upgrade<T: Superseded + StoredObject>(value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<ObjectValue>
where
    T::Next: StoredObject,
{
    let next = decode::<T>(value, max_payload_bytes)?.upgrade()?;
    let upgraded = encode::<T::Next>(&next, max_payload_bytes)?;
    if upgraded.item != value.item {
        return Err(invalid("an object upgrade changed its stored key"));
    }
    if upgraded.scope != value.scope {
        return Err(invalid("an object upgrade changed its scope"));
    }
    Ok(upgraded)
}

fn decode<T: StoredObject>(value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<T> {
    check_length(value.payload.len(), max_payload_bytes)?;
    check_length(value.item.as_str().len(), max_payload_bytes)?;
    decode_admitted::<T>(value, &object_schema::<T>()?)
}

fn verify<T: StoredObject>(value: &ObjectValue, max_payload_bytes: NonZeroUsize) -> Result<()> {
    decode::<T>(value, max_payload_bytes).map(|_| ())
}

fn verify_admitted<T: StoredObject>(value: &ObjectValue, payload: NonZeroUsize, allowance: usize) -> Result<()> {
    let overhead = std::mem::size_of::<crate::MessageError>() + MAX_IDENTITY_BYTES * 2;
    let native = allowance.checked_sub(overhead).ok_or_else(verification_limit)?;
    if std::mem::size_of::<T>() > native {
        return Err(verification_limit());
    }
    let required = T::decoding_memory(&value.payload).map_err(|error| Error::Corrupt {
        operation: "preflight object",
        source: error,
    })?;
    if required > native {
        return Err(verification_limit());
    }
    let decoded = decode::<T>(value, payload)?;
    if decoded.memory_size() > required {
        return Err(verification_limit());
    }
    Ok(())
}

fn verification_limit() -> Error {
    Error::ResourceExhausted { resource: "storage object verification" }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(crate::Message, Debug, Default)]
    #[harmos_path(crate)]
    #[derive(Clone, PartialEq)]
    struct Document {
        id: String,
        value: u64,
    }
    #[derive(crate::Message, Clone, Debug, Default)]
    #[harmos_path(crate)]
    struct Other {
        id: String,
    }

    impl crate::Identified for Document {
        const ID: &'static str = "example.document";
    }
    impl crate::Identified for Other {
        const ID: &'static str = "example.other";
    }
    impl StoredObject for Document {
        type Key = str;
        const RETENTION: ObjectRetention = ObjectRetention::All;
        fn key(&self) -> &str {
            &self.id
        }
    }
    impl StoredObject for Other {
        type Key = str;
        const RETENTION: ObjectRetention = ObjectRetention::All;
        fn key(&self) -> &str {
            &self.id
        }
    }
    #[derive(crate::Message, Clone, Debug, Default, PartialEq)]
    #[harmos_path(crate)]
    struct DocumentV1 {
        id: String,
        value: u32,
    }
    impl crate::Identified for DocumentV1 {
        const ID: &'static str = "example.document";
    }
    impl StoredObject for DocumentV1 {
        type Key = str;
        const RETENTION: ObjectRetention = ObjectRetention::All;
        fn key(&self) -> &str {
            &self.id
        }
    }
    impl Superseded for DocumentV1 {
        type Next = Document;
        fn upgrade(self) -> Result<Document> {
            Ok(Document {
                id: self.id,
                value: u64::from(self.value) * 10,
            })
        }
        fn downgrade(next: Document) -> Result<Self> {
            let value = u32::try_from(next.value / 10).map_err(|_| invalid("value exceeds the v1 range"))?;
            Ok(Self { id: next.id, value })
        }
    }

    #[derive(crate::Message, Clone, Debug, Default)]
    #[harmos_path(crate)]
    struct Renamed {
        id: String,
    }
    impl crate::Identified for Renamed {
        const ID: &'static str = "example.document";
    }
    impl StoredObject for Renamed {
        type Key = str;
        const RETENTION: ObjectRetention = ObjectRetention::All;
        fn key(&self) -> &str {
            &self.id
        }
    }
    impl Superseded for Renamed {
        type Next = Other;
        fn upgrade(self) -> Result<Other> {
            Ok(Other { id: self.id })
        }
    }

    fn bytes() -> NonZeroUsize {
        NonZeroUsize::new(4096).unwrap()
    }

    #[test]
    fn superseded_revisions_upgrade_on_read() {
        let catalog = ObjectCatalog::new()
            .entry(ObjectDefinition::of::<Document>())
            .entry(ObjectDefinition::superseded::<DocumentV1>())
            .build()
            .unwrap();
        let stored = encode(&DocumentV1 { id: "one".into(), value: 4 }, bytes()).unwrap();
        assert_ne!(stored.schema, object_schema::<Document>().unwrap());
        catalog.validate_value(&stored, bytes()).unwrap();
        let current: Document = catalog.decode_current(&stored, bytes()).unwrap();
        assert_eq!(current, Document { id: "one".into(), value: 40 });
        assert_eq!(DocumentV1::downgrade(current).unwrap(), DocumentV1 { id: "one".into(), value: 4 });
        assert!(catalog.handle::<DocumentV1>().is_err(), "superseded shapes are read-only");
    }

    #[test]
    fn stored_revisions_without_a_path_are_refused() {
        let catalog = ObjectCatalog::new().entry(ObjectDefinition::of::<Document>()).build().unwrap();
        let stored = encode(&DocumentV1 { id: "one".into(), value: 4 }, bytes()).unwrap();
        assert!(catalog.decode_current::<Document>(&stored, bytes()).is_err());
    }

    #[test]
    fn upgrades_stay_within_one_identity_and_reach_a_registered_definition() {
        let missing = ObjectCatalog::new().entry(ObjectDefinition::superseded::<DocumentV1>()).build();
        assert!(missing.is_err(), "the successor must be registered");
        let renamed = ObjectCatalog::new().entry(ObjectDefinition::of::<Other>()).entry(ObjectDefinition::superseded::<Renamed>()).build();
        assert!(renamed.is_err(), "an upgrade cannot change identity");
    }

    #[test]
    fn typed_handles_require_a_registered_entry() {
        let catalog = ObjectCatalog::new().entry(ObjectDefinition::of::<Document>()).build().unwrap();
        assert!(catalog.handle::<Other>().is_err());
        let handle = catalog.handle::<Document>().unwrap();
        let value = Document { id: "one".into(), value: 7 };
        let encoded = handle.encode(&value, NonZeroUsize::new(4096).unwrap()).unwrap();
        assert_eq!(handle.decode(&encoded, NonZeroUsize::new(4096).unwrap()).unwrap(), value);
        assert!(ObjectCatalog::new().entry(ObjectDefinition::of::<Document>()).entry(ObjectDefinition::of::<Document>()).build().is_err());
    }
}
