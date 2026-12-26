/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Own Transaction Identity, Restoration and Inverse Routing

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::any::{Any, TypeId};
use std::sync::Arc;

// Third Party Imports
use serde::{Serialize, de::DeserializeOwned};

// Local Imports
use super::{CatalogCodec, DecodeError, DefinitionId, Invertible, Kind, PreparationError, Prepared, RecordEntry, Restored, Transaction};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type StateInverse<S, C> = Arc<dyn Fn(&C, &S) -> Option<C> + Send + Sync>;
pub type StateDecoder<C> = Arc<dyn Fn(&DefinitionId, u32, &[u8]) -> Result<Option<C>, DecodeError> + Send + Sync>;

type Erased = Box<dyn Any + Send + Sync>;
type Prepare<C> = dyn Fn(&C) -> Result<Option<Prepared>, PreparationError> + Send + Sync;
type Restore<C> = dyn Fn(&serde_json::Value) -> Result<Restored<C>, serde_json::Error> + Send + Sync;
type Wrap<C> = dyn Fn(Erased) -> Option<C> + Send + Sync;
type Reverse<S, C> = dyn Fn(&C, &S) -> Option<Erased> + Send + Sync;

/* === Structs === */

pub struct TransactionEntry<S, T> {
    pub id: &'static str,
    pub undo: Undo<S, T>,
}

/// The Transactions an Application Declares; Registration Validates Them Together.
pub struct StateCatalog<S, C> {
    pub entries: Vec<StateEntry<S, C>>,
}

/// One Transaction of a Catalog, Current or Superseded.
pub struct StateEntry<S, C>(Arc<Declaration<S, C>>);

struct Declaration<S, C> {
    id: DefinitionId,
    version: u32,
    type_id: TypeId,
    declared: bool,
    /// The Successor Revision of a Superseded Shape.
    next: Option<u32>,
    inverse: Option<Inverse<S, C>>,
    prepare: Arc<Prepare<C>>,
    restore: Arc<Restore<C>>,
    wrap: Arc<Wrap<C>>,
}

struct Inverse<S, C> {
    type_id: TypeId,
    name: &'static str,
    callback: Arc<Reverse<S, C>>,
}

pub struct UndoInverse<S, T> {
    type_id: fn() -> TypeId,
    name: fn() -> &'static str,
    inverse: fn(&T, &S) -> Erased,
}

struct EntryValue<'a, S, T> {
    entry: TransactionEntry<S, T>,
    value: &'a T,
}

/* === Enums === */

/// How History Reverses a Transaction; a Catalog Refuses One Left `Undeclared`.
pub enum Undo<S, T> {
    Undeclared,
    Barrier,
    Inverse(UndoInverse<S, T>),
}

/* === Traits === */

/* === Implementations === */

impl<S, T> Copy for UndoInverse<S, T> {}
impl<S, T> Clone for UndoInverse<S, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S, T> Copy for Undo<S, T> {}
impl<S, T> Clone for Undo<S, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S, T> Copy for TransactionEntry<S, T> {}
impl<S, T> Clone for TransactionEntry<S, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, T> Undo<S, T> {
    /// Reverse the Transaction With `I`, Whose Own Entry Names This One Back.
    pub const fn inverse<I>() -> Self
    where
        T: Invertible<S, Inverse = I>,
        I: Transaction<S> + Send + Sync + 'static,
    {
        Self::Inverse(UndoInverse {
            type_id: TypeId::of::<I>,
            name: std::any::type_name::<I>,
            inverse: reverse::<S, T>,
        })
    }
}

impl<S, T> TransactionEntry<S, T> {
    pub const fn new(id: &'static str) -> Self {
        Self { id, undo: Undo::Undeclared }
    }
}

impl<S, T: crate::schema::Described> TransactionEntry<S, T> {
    pub fn definition(self) -> (DefinitionId, u32) {
        RecordEntry::<T>::new(self.id).definition()
    }

    pub fn prepare(self, value: &T) -> Result<Prepared, PreparationError>
    where
        T: Serialize,
    {
        Prepared::encode(&EntryValue { entry: self, value })
    }

    pub fn restore<'de, D: serde::Deserializer<'de>>(self, revision: u32, payload: D) -> Result<Option<T>, D::Error>
    where
        T: serde::Deserialize<'de>,
    {
        RecordEntry::<T>::new(self.id).restore(revision, payload)
    }
}

impl<S, T: crate::schema::Described + Serialize> CatalogCodec for EntryValue<'_, S, T> {
    fn identify(&self) -> (DefinitionId, u32) {
        self.entry.definition()
    }
    fn encode<D: serde::Serializer>(&self, serializer: D) -> Result<D::Ok, D::Error> {
        self.value.serialize(serializer)
    }
}

impl<S, C> Clone for StateCatalog<S, C> {
    fn clone(&self) -> Self {
        Self { entries: self.entries.clone() }
    }
}
impl<S, C> Clone for StateEntry<S, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<S, C> Default for StateCatalog<S, C> {
    fn default() -> Self {
        Self { entries: Vec::new() }
    }
}

impl<S: 'static, C: 'static> StateEntry<S, C> {
    /// `wrap` and `project` Convert Between the Transaction and the Application's Union.
    pub fn of<T>(entry: TransactionEntry<S, T>, wrap: fn(T) -> C, project: for<'a> fn(&'a C) -> Option<&'a T>) -> Self
    where
        T: Transaction<S> + crate::schema::Described + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        let (id, version) = entry.definition();
        let inverse = match entry.undo {
            Undo::Inverse(UndoInverse { type_id, name, inverse }) => {
                let callback: Arc<Reverse<S, C>> = Arc::new(move |change, before| project(change).map(|change| inverse(change, before)));
                Some(Inverse {
                    type_id: type_id(),
                    name: name(),
                    callback,
                })
            }
            _ => None,
        };
        Self(Arc::new(Declaration {
            id,
            version,
            type_id: TypeId::of::<T>(),
            declared: !matches!(entry.undo, Undo::Undeclared),
            next: None,
            inverse,
            prepare: Arc::new(move |value| project(value).map(|value| entry.prepare(value)).transpose()),
            restore: Arc::new(move |value| serde::Deserialize::deserialize(value).map(wrap).map(Restored::Value)),
            wrap: Arc::new(move |value| value.downcast::<T>().ok().map(|value| wrap(*value))),
        }))
    }

    /// A Released Shape of a Transaction, So Its Journal Entries Upgrade on Replay.
    /// It Shares Its Identity With the Current Transaction and Is Never Written.
    pub fn superseded<T>(entry: TransactionEntry<S, T>) -> Self
    where
        T: crate::Superseded + crate::schema::Described + DeserializeOwned + Send + Sync + 'static,
        T::Next: crate::schema::Described + Serialize,
    {
        let (id, version) = entry.definition();
        let next = RecordEntry::<T::Next>::new(entry.id).definition().1;
        Self(Arc::new(Declaration {
            id,
            version,
            type_id: TypeId::of::<T>(),
            declared: true,
            next: Some(next),
            inverse: None,
            prepare: Arc::new(|_| Ok(None)),
            restore: Arc::new(move |value| super::upgrade_payload::<T>(value).map(|payload| Restored::Upgraded { version: next, payload })),
            wrap: Arc::new(|_| None),
        }))
    }
}

impl<S: 'static, C: 'static> StateCatalog<S, C> {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn declarations(&self) -> impl Iterator<Item = &Declaration<S, C>> {
        self.entries.iter().map(|entry| entry.0.as_ref())
    }

    pub fn validate(&self) -> crate::Result<()> {
        let mut identities = std::collections::BTreeSet::new();
        let mut types = std::collections::HashSet::new();
        for entry in self.declarations() {
            if !identities.insert((entry.id.clone(), entry.version)) || !types.insert(entry.type_id) {
                return Err(crate::MessageError::new(format!("transaction `{}` is registered twice", entry.id)).into());
            }
            if !entry.declared {
                return Err(
                    crate::MessageError::new(format!("transaction `{}` must declare a reversible inverse or a barrier", entry.id)).into()
                );
            }
            if let Some(inverse) = &entry.inverse {
                let partner = self.declarations().find(|partner| partner.type_id == inverse.type_id).ok_or_else(|| {
                    crate::MessageError::new(format!("transaction `{}` inverse `{}` is not registered", entry.id, inverse.name))
                })?;
                if partner.inverse.as_ref().map(|inverse| inverse.type_id) != Some(entry.type_id) {
                    return Err(crate::MessageError::new(format!(
                        "transaction `{}` inverse `{}` does not name it back",
                        entry.id, partner.id
                    ))
                    .into());
                }
            }
            self.validate_upgrades(entry)?;
        }
        Ok(())
    }

    /// A Superseded Transaction's Successors Reach a Current Revision of Its Identity.
    fn validate_upgrades(&self, entry: &Declaration<S, C>) -> crate::Result<()> {
        let mut cursor = entry;
        for _ in 0..=self.entries.len() {
            let Some(next) = cursor.next else { return Ok(()) };
            cursor = self
                .declarations()
                .find(|candidate| candidate.id == entry.id && candidate.version == next)
                .ok_or_else(|| crate::MessageError::new(format!("transaction `{}` upgrades to unregistered revision {next}", entry.id)))?;
        }
        Err(crate::MessageError::new(format!("transaction `{}` upgrades form a cycle", entry.id)).into())
    }

    pub fn definitions(&self) -> Vec<(Kind, DefinitionId, u32)> {
        self.declarations().map(|entry| (Kind::Transaction, entry.id.clone(), entry.version)).collect()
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
        let mut value = <serde_json::Value as serde::Deserialize>::deserialize(payload)?;
        let mut version = version;
        for _ in 0..=self.entries.len() {
            let Some(entry) = self.declarations().find(|entry| &entry.id == id && entry.version == version) else { return Ok(None) };
            match (entry.restore)(&value).map_err(serde::de::Error::custom)? {
                Restored::Value(change) => return Ok(Some(change)),
                Restored::Upgraded { version: next, payload } => (version, value) = (next, payload),
            }
        }
        Err(serde::de::Error::custom("transaction upgrades form a cycle"))
    }

    pub fn decode(&self, id: &DefinitionId, version: u32, bytes: &[u8]) -> Result<Option<C>, DecodeError> {
        let malformed = || DecodeError::Malformed { id: id.clone(), version };
        let payload: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| malformed())?;
        self.restore(id, version, &payload).map_err(|_| malformed())
    }

    pub fn inverse(&self, change: &C, before: &S) -> Option<C> {
        for entry in self.declarations() {
            let Some(inverse) = &entry.inverse else { continue };
            if let Some(value) = (inverse.callback)(change, before) {
                return self.declarations().find(|entry| entry.type_id == inverse.type_id).and_then(|entry| (entry.wrap)(value));
            }
        }
        None
    }

    pub fn replay(&self, prepared: &Prepared, state: &mut S) -> Result<(), DecodeError>
    where
        C: Transaction<S>,
    {
        let malformed = || DecodeError::Malformed {
            id: prepared.id.clone(),
            version: prepared.version,
        };
        let change = self.restore(&prepared.id, prepared.version, &prepared.payload).map_err(|_| malformed())?.ok_or_else(malformed)?;
        change.apply(state);
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn reverse<S, T: Invertible<S>>(value: &T, before: &S) -> Erased
where
    T::Inverse: Send + Sync + 'static,
{
    Box::new(value.inverse(before))
}

/* === Tests === */
#[cfg(test)]
mod tests {
    use super::*;

    #[derive(crate::Described, Serialize, serde::Deserialize, Debug, PartialEq)]
    #[harmos_path(crate)]
    struct Replace {
        value: i64,
    }

    impl Transaction<i64> for Replace {
        type Error = std::convert::Infallible;
        fn check(&self, _: &i64) -> Result<(), Self::Error> {
            Ok(())
        }
        fn apply(&self, state: &mut i64) {
            *state = self.value;
        }
    }

    impl Invertible<i64> for Replace {
        type Inverse = Self;
        fn inverse(&self, before: &i64) -> Self {
            Self { value: *before }
        }
    }

    /// The Released Shape Moved a Value by a Delta; the Current Shape Replaces It.
    #[derive(crate::Described, Serialize, serde::Deserialize, Debug, PartialEq)]
    #[harmos_path(crate)]
    struct ReplaceV1 {
        value: i32,
    }

    impl crate::Superseded for ReplaceV1 {
        type Next = Replace;
        fn upgrade(self) -> crate::Result<Replace> {
            Ok(Replace { value: i64::from(self.value) })
        }
    }

    #[test]
    fn superseded_transactions_replay_as_their_successor() {
        let current = TransactionEntry::<i64, Replace> {
            undo: Undo::inverse::<Replace>(),
            ..TransactionEntry::<i64, Replace>::new("sheet.replace")
        };
        let released = TransactionEntry::<i64, ReplaceV1>::new("sheet.replace");
        let catalog = StateCatalog {
            entries: vec![StateEntry::of(current, std::convert::identity, |value| Some(value)), StateEntry::superseded(released)],
        };
        assert_ne!(released.definition().1, current.definition().1);
        assert_eq!(catalog.definitions().len(), 2, "both revisions are declared for recovery");

        let (id, version) = released.definition();
        let payload = serde_json::to_vec(&ReplaceV1 { value: 5 }).unwrap();
        assert_eq!(catalog.decode(&id, version, &payload).unwrap(), Some(Replace { value: 5 }));

        let prepared = Prepared {
            id,
            version,
            payload: serde_json::to_value(ReplaceV1 { value: 6 }).unwrap(),
        };
        let mut state = 0;
        catalog.replay(&prepared, &mut state).unwrap();
        assert_eq!(state, 6);
        assert!(
            catalog.prepare(&Replace { value: 1 }).unwrap().unwrap().version == current.definition().1,
            "writes use the current revision"
        );
    }

    #[test]
    fn superseded_transactions_need_a_registered_successor() {
        let released = TransactionEntry::<i64, ReplaceV1>::new("sheet.replace");
        assert!(
            StateCatalog::<i64, Replace> {
                entries: vec![StateEntry::superseded(released)]
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn accepted_payload_replays_and_inverse_restores() {
        let entry = TransactionEntry::<i64, Replace> {
            undo: Undo::inverse::<Replace>(),
            ..TransactionEntry::<i64, Replace>::new("sheet.replace")
        };
        let mut catalog = StateCatalog {
            entries: vec![StateEntry::of(entry, std::convert::identity, |value| Some(value))],
        };
        let mut change = Replace { value: 7 };
        let prepared = catalog.prepare(&change).unwrap().unwrap();
        let stored = serde_json::to_vec(&prepared).unwrap();
        let restored: Prepared = serde_json::from_slice(&stored).unwrap();
        change.value = 99;
        let mut state = 2;
        change.apply(&mut state);
        assert_eq!(state, 99);
        catalog.replay(&restored, &mut state).unwrap();
        assert_eq!(state, 7);
        let original = catalog.restore(&restored.id, restored.version, &restored.payload).unwrap().unwrap();
        let inverse = catalog.inverse(&original, &2).unwrap();
        inverse.apply(&mut state);
        assert_eq!(state, 2);
        catalog.entries.extend(catalog.entries.clone());
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn barrier_must_be_explicit() {
        let entry = TransactionEntry::<i64, Replace>::new("sheet.replace");
        assert!(
            StateCatalog {
                entries: vec![StateEntry::of(entry, std::convert::identity, |value| Some(value))]
            }
            .validate()
            .is_err()
        );
        let entry = TransactionEntry { undo: Undo::Barrier, ..entry };
        let catalog = StateCatalog {
            entries: vec![StateEntry::of(entry, std::convert::identity, |value| Some(value))],
        };
        let change = Replace { value: 8 };
        assert!(catalog.inverse(&change, &2).is_none());
        let prepared = catalog.prepare(&change).unwrap().unwrap();
        let mut state = 2;
        catalog.replay(&prepared, &mut state).unwrap();
        assert_eq!(state, 8);
    }

    #[derive(crate::Described, Serialize, serde::Deserialize)]
    #[harmos_path(crate)]
    struct Forward {
        value: i64,
    }
    #[derive(crate::Described, Serialize, serde::Deserialize)]
    #[harmos_path(crate)]
    struct Backward {
        value: i64,
    }
    enum Change {
        Forward(Forward),
        Backward(Backward),
    }
    impl Transaction<i64> for Forward {
        type Error = std::convert::Infallible;
        fn check(&self, _: &i64) -> Result<(), Self::Error> {
            Ok(())
        }
        fn apply(&self, state: &mut i64) {
            *state += self.value;
        }
    }
    impl Transaction<i64> for Backward {
        type Error = std::convert::Infallible;
        fn check(&self, _: &i64) -> Result<(), Self::Error> {
            Ok(())
        }
        fn apply(&self, state: &mut i64) {
            *state -= self.value;
        }
    }
    impl Invertible<i64> for Forward {
        type Inverse = Backward;
        fn inverse(&self, _: &i64) -> Backward {
            Backward { value: self.value }
        }
    }
    impl Invertible<i64> for Backward {
        type Inverse = Forward;
        fn inverse(&self, _: &i64) -> Forward {
            Forward { value: self.value }
        }
    }
    #[test]
    fn inverse_membership_and_mutual_pairing_are_checked() {
        let forward = TransactionEntry::<i64, Forward> {
            undo: Undo::inverse::<Backward>(),
            ..TransactionEntry::<i64, Forward>::new("sheet.forward")
        };
        let backward = TransactionEntry::<i64, Backward>::new("sheet.backward");
        let catalog = StateCatalog {
            entries: vec![StateEntry::of(forward, Change::Forward, |value| match value {
                Change::Forward(value) => Some(value),
                _ => None,
            })],
        };
        assert!(catalog.validate().is_err());
        for (undo, accepted) in [(Undo::Barrier, false), (Undo::inverse::<Forward>(), true)] {
            let mut catalog = catalog.clone();
            catalog.entries.push(StateEntry::of(TransactionEntry { undo, ..backward }, Change::Backward, |value| match value {
                Change::Backward(value) => Some(value),
                _ => None,
            }));
            assert_eq!(catalog.validate().is_ok(), accepted);
        }
    }
}
