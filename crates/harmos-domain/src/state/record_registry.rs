/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Own Native Record Entries and Typed Restoration

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::any::{Any, TypeId};
use std::sync::Arc;

// Third Party Imports
use serde::{Serialize, de::DeserializeOwned};

// Local Imports
use super::{DefinitionId, Kind, PreparationError, Prepared, RecordEntry, Restored};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Project<C> = dyn for<'a> Fn(&'a C) -> Option<&'a dyn Any> + Send + Sync;
type Prepare<C> = dyn Fn(&C) -> Result<Option<Prepared>, PreparationError> + Send + Sync;
type Restore<C> = dyn Fn(u32, &serde_json::Value) -> Result<Option<Restored<C>>, serde_json::Error> + Send + Sync;

/* === Structs === */

/// The Records an Application Emits; Registration Validates Them Together.
pub struct RecordRegistry<C> {
    pub entries: Vec<RegistryEntry<C>>,
}

/// One Record of a Registry, Current or Superseded.
pub struct RegistryEntry<C>(Arc<Declaration<C>>);

struct Declaration<C> {
    id: DefinitionId,
    version: u32,
    type_id: TypeId,
    /// The Successor Revision of a Superseded Shape.
    next: Option<u32>,
    project: Arc<Project<C>>,
    prepare: Arc<Prepare<C>>,
    restore: Arc<Restore<C>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<C> Clone for RecordRegistry<C> {
    fn clone(&self) -> Self {
        Self { entries: self.entries.clone() }
    }
}

impl<C> Clone for RegistryEntry<C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<C> Default for RecordRegistry<C> {
    fn default() -> Self {
        Self { entries: Vec::new() }
    }
}

impl<C: 'static> RegistryEntry<C> {
    /// `wrap` and `project` Convert Between the Record and the Application's Union.
    pub fn of<T>(entry: RecordEntry<T>, wrap: fn(T) -> C, project: for<'a> fn(&'a C) -> Option<&'a T>) -> Self
    where
        T: crate::schema::Described + Serialize + DeserializeOwned + 'static,
    {
        let (id, version) = entry.definition();
        Self(Arc::new(Declaration {
            id,
            version,
            type_id: TypeId::of::<T>(),
            next: None,
            project: Arc::new(move |value| project(value).map(|value| value as &dyn Any)),
            prepare: Arc::new(move |value| project(value).map(|value| entry.prepare(value)).transpose()),
            restore: Arc::new(move |version, payload| entry.restore(version, payload).map(|value| value.map(wrap).map(Restored::Value))),
        }))
    }

    /// A Released Shape of a Record, So Stored Records Upgrade on Replay and Read.
    /// It Shares Its Identity With the Current Record and Is Never Written.
    pub fn superseded<T>(entry: RecordEntry<T>) -> Self
    where
        T: crate::Superseded + crate::schema::Described + DeserializeOwned + 'static,
        T::Next: crate::schema::Described + Serialize,
    {
        let (id, version) = entry.definition();
        let next = RecordEntry::<T::Next>::new(entry.id()).definition().1;
        Self(Arc::new(Declaration {
            id,
            version,
            type_id: TypeId::of::<T>(),
            next: Some(next),
            project: Arc::new(|_| None),
            prepare: Arc::new(|_| Ok(None)),
            restore: Arc::new(move |_, payload| {
                super::upgrade_payload::<T>(payload).map(|payload| Some(Restored::Upgraded { version: next, payload }))
            }),
        }))
    }
}

impl<C: 'static> RecordRegistry<C> {
    fn declarations(&self) -> impl Iterator<Item = &Declaration<C>> {
        self.entries.iter().map(|entry| entry.0.as_ref())
    }

    pub fn validate(&self) -> crate::Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for entry in self.declarations() {
            if !seen.insert((entry.id.clone(), entry.version)) {
                return Err(
                    crate::MessageError::new(format!("record `{}` revision {} is registered twice", entry.id, entry.version)).into()
                );
            }
            let mut cursor = entry;
            let mut steps = 0usize;
            while let Some(next) = cursor.next {
                cursor = self
                    .declarations()
                    .find(|candidate| candidate.id == entry.id && candidate.version == next)
                    .ok_or_else(|| crate::MessageError::new(format!("record `{}` upgrades to unregistered revision {next}", entry.id)))?;
                steps += 1;
                if steps > self.entries.len() {
                    return Err(crate::MessageError::new(format!("record `{}` upgrades form a cycle", entry.id)).into());
                }
            }
        }
        Ok(())
    }

    pub fn definitions(&self) -> Vec<(Kind, DefinitionId, u32)> {
        self.declarations().map(|entry| (Kind::Record, entry.id.clone(), entry.version)).collect()
    }

    pub fn definition<T: 'static>(&self) -> Option<(DefinitionId, u32)> {
        let mut entries = self.declarations().filter(|entry| entry.type_id == TypeId::of::<T>());
        let entry = entries.next()?;
        entries.next().is_none().then(|| (entry.id.clone(), entry.version))
    }

    pub fn project<'a, T: 'static>(&self, value: &'a C) -> Option<&'a T> {
        self.declarations().filter(|entry| entry.type_id == TypeId::of::<T>()).find_map(|entry| (entry.project)(value)?.downcast_ref())
    }

    pub fn prepare(&self, value: &C) -> Result<Option<Prepared>, PreparationError> {
        let mut prepared = None;
        for entry in self.declarations() {
            if let Some(value) = (entry.prepare)(value)? {
                if prepared.is_some() {
                    return Err(PreparationError::Membership);
                }
                prepared = Some(value);
            }
        }
        Ok(prepared)
    }

    pub fn restore<'de, D: serde::Deserializer<'de>>(&self, id: &DefinitionId, version: u32, payload: D) -> Result<Option<C>, D::Error> {
        let mut payload = <serde_json::Value as serde::Deserialize>::deserialize(payload)?;
        let mut version = version;
        for _ in 0..=self.entries.len() {
            let Some(entry) = self.declarations().find(|entry| &entry.id == id && entry.version == version) else { return Ok(None) };
            match (entry.restore)(version, &payload).map_err(serde::de::Error::custom)? {
                None => return Ok(None),
                Some(Restored::Value(record)) => return Ok(Some(record)),
                Some(Restored::Upgraded { version: next, payload: upgraded }) => (version, payload) = (next, upgraded),
            }
        }
        Err(serde::de::Error::custom("record upgrades form a cycle"))
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
#[cfg(test)]
mod tests {
    use super::*;

    #[derive(crate::Described, Serialize, serde::Deserialize, PartialEq, Debug)]
    #[harmos_path(crate)]
    struct Noted {
        value: u64,
    }

    enum Event {
        Noted(Noted),
        Other,
    }

    fn registry() -> RecordRegistry<Event> {
        RecordRegistry {
            entries: vec![RegistryEntry::of(RecordEntry::new("ledger.noted"), Event::Noted, |value| match value {
                Event::Noted(value) => Some(value),
                Event::Other => None,
            })],
        }
    }

    #[test]
    fn registry_prepares_projects_and_restores() {
        let mut registry = registry();
        registry.validate().unwrap();
        let value = Event::Noted(Noted { value: 37 });
        let prepared = registry.prepare(&value).unwrap().unwrap();
        let restored = registry.restore(&prepared.id, prepared.version, &prepared.payload).unwrap().unwrap();
        assert_eq!(registry.project::<Noted>(&restored), Some(&Noted { value: 37 }));
        assert!(registry.prepare(&Event::Other).unwrap().is_none());
        assert!(registry.restore(&prepared.id, prepared.version.wrapping_add(1), &prepared.payload).unwrap().is_none());
        assert!(RecordRegistry::<Event>::default().project::<Noted>(&value).is_none());
        registry.entries.extend(registry.entries.clone());
        assert!(registry.validate().is_err());
    }
}
