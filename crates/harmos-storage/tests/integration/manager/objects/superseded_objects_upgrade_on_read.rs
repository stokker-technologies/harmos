/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Stored Revisions of a Superseded Shape Upgrade on Read Without Rewriting History

/* === Imports === */

// Standard Library Imports
use std::sync::Arc;

// Third Party Imports

// Local Imports
use super::super::backend::{Backend, RecoveryBackend, history, storage_settings};
use harmos_domain::Identified;
use harmos_domain::model::storage::catalog::object_schema;
use harmos_domain::model::storage::query::ObjectVersions;
use harmos_query::typed::ObjectRead;
use harmos_storage::{
    ObjectCatalog, ObjectDefinition, ObjectRetention, ObjectVersion, StorageBackends, StorageManager, StoredObject, Superseded,
};

/* === Structs === */

#[derive(harmos_domain::Message, Clone, Debug, Default, PartialEq)]
struct AngleV1 {
    id: String,
    degrees: f32,
}

#[derive(harmos_domain::Message, Clone, Debug, Default, PartialEq)]
struct Angle {
    id: String,
    radians: f64,
}

/* === Implementations === */

impl Identified for AngleV1 {
    const ID: &'static str = "app.angle";
}
impl StoredObject for AngleV1 {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::All;
    fn key(&self) -> &String {
        &self.id
    }
}
impl Superseded for AngleV1 {
    type Next = Angle;
    fn upgrade(self) -> harmos_domain::Result<Angle> {
        Ok(Angle {
            id: self.id,
            radians: f64::from(self.degrees).to_radians(),
        })
    }
}

impl Identified for Angle {
    const ID: &'static str = "app.angle";
}
impl StoredObject for Angle {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::All;
    fn key(&self) -> &String {
        &self.id
    }
}

/* === Private Functions === */

fn released() -> ObjectCatalog {
    ObjectCatalog {
        entries: vec![ObjectDefinition::of::<AngleV1>()],
    }
}

fn current() -> ObjectCatalog {
    ObjectCatalog {
        entries: vec![ObjectDefinition::of::<Angle>(), ObjectDefinition::superseded::<AngleV1>()],
    }
}

fn manager(catalog: ObjectCatalog, primary: &Arc<Backend>, recovery: &Arc<RecoveryBackend>) -> StorageManager {
    StorageManager::with_catalog(
        catalog,
        StorageBackends {
            primary: primary.clone(),
            state: recovery.clone(),
        },
        storage_settings(),
    )
    .unwrap()
}

async fn list(storage: &StorageManager, versions: ObjectVersions) -> Vec<(String, f64)> {
    let read = ObjectRead::<Angle> {
        at: storage.get_saved_position(),
        key: None,
        versions,
    };
    let mut reader = storage.list_object_revisions::<Angle>(read).await.unwrap();
    let mut listed = Vec::new();
    while let Some(page) = reader.next().await.unwrap() {
        listed.extend(page.iter().map(|revision| (revision.value.id.clone(), revision.value.radians)));
    }
    listed
}

/* === Tests === */

#[tokio::test]
async fn superseded_objects_upgrade_on_read() {
    let primary = Arc::new(Backend::with_catalog(current(), history()));
    let recovery = Arc::new(RecoveryBackend::new(history()));

    // Write With the Released Shape.
    let storage = manager(released(), &primary, &recovery);
    super::super::fixture::start(&storage).await;
    let admitted = storage.write_object(&AngleV1 { id: "a".into(), degrees: 180.0 }).await.unwrap();
    storage.flush_until(&admitted.position).await.unwrap();
    storage.close().await.unwrap();

    // Read the Same Revision With the Current Shape.
    let storage = manager(current(), &primary, &recovery);
    super::super::fixture::start(&storage).await;
    let found = storage.get_object::<Angle>(&"a".to_owned(), ObjectVersion::Latest).await.unwrap().unwrap();
    assert_eq!(
        found.value,
        Angle {
            id: "a".into(),
            radians: std::f64::consts::PI
        }
    );
    assert_eq!(found.version, admitted.version, "upgrading on read keeps the stored revision");
    let exact = storage.get_object::<Angle>(&"a".to_owned(), ObjectVersion::Exact(admitted.version.clone())).await.unwrap().unwrap();
    assert_eq!(exact.value, found.value);

    // Listing Reads Every Revision of the Identity, Upgrading the Released Ones.
    let second = storage.write_object(&Angle { id: "b".into(), radians: 2.0 }).await.unwrap();
    storage.flush_until(&second.position).await.unwrap();
    for versions in [ObjectVersions::Latest, ObjectVersions::Revisions] {
        let listed = list(&storage, versions).await;
        assert_eq!(listed, [("a".to_owned(), std::f64::consts::PI), ("b".to_owned(), 2.0)], "{versions:?}");
    }

    // Superseded Shapes Are Read-Only; New Writes Use the Current Revision.
    assert!(storage.write_object(&AngleV1 { id: "b".into(), degrees: 1.0 }).await.is_err());
    let written = storage.write_object(&Angle { id: "a".into(), radians: 1.0 }).await.unwrap();
    storage.flush_until(&written.position).await.unwrap();
    let latest = storage.get_object::<Angle>(&"a".to_owned(), ObjectVersion::Latest).await.unwrap().unwrap();
    assert_eq!(latest.value.radians, 1.0);
    assert_eq!(
        list(&storage, ObjectVersions::Latest).await,
        [("b".to_owned(), 2.0), ("a".to_owned(), 1.0)],
        "latest resolves across revisions"
    );
    let revisions = list(&storage, ObjectVersions::Revisions).await;
    assert_eq!(revisions.len(), 3, "history keeps the released revision: {revisions:?}");
    assert_ne!(object_schema::<Angle>().unwrap(), object_schema::<AngleV1>().unwrap());
    storage.close().await.unwrap();

    // Without the Superseded Definition, a Released Revision Is Refused, Not Converted.
    let storage = manager(released(), &primary, &recovery);
    super::super::fixture::start(&storage).await;
    let admitted = storage.write_object(&AngleV1 { id: "c".into(), degrees: 90.0 }).await.unwrap();
    storage.flush_until(&admitted.position).await.unwrap();
    storage.close().await.unwrap();
    let storage = manager(
        ObjectCatalog {
            entries: vec![ObjectDefinition::of::<Angle>()],
        },
        &primary,
        &recovery,
    );
    super::super::fixture::start(&storage).await;
    assert!(storage.get_object::<Angle>(&"c".to_owned(), ObjectVersion::Latest).await.is_err());
    storage.close().await.unwrap();
}
