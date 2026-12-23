/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Released Storage Formats Change Only Through Declared Migrations

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;

// Third Party Imports

// Local Imports
use crate::manager::backend::{Backend, RecoveryBackend, history};
use harmos_domain::Identified;
use harmos_storage::conformance::formats::{HistoryFixture, LayoutConformance, StorageConformance, check, history_digest};
use harmos_storage::{
    Identifier, LayoutFingerprint, ObjectCatalog, ObjectDefinition, ObjectRetention, OpenOutcome, StorageFormat, StorageFuture,
    StorageLayout, StoredObject, Superseded,
};

/* === Structs === */

/// A Backend Layout Stand-In: a Format Version, the Outcome of Its Open, and Its Schema Text.
struct Layout {
    version: u32,
    outcome: OpenOutcome,
    schema: &'static str,
}

#[derive(harmos_domain::Message, Clone, Debug, Default)]
struct NoteV1 {
    id: String,
    text: String,
}

#[derive(harmos_domain::Message, Clone, Debug, Default)]
struct Note {
    id: String,
    text: String,
    pinned: bool,
}

/* === Implementations === */

impl StorageLayout for Layout {
    fn format(&self) -> StorageFormat {
        StorageFormat {
            id: Identifier::new("acme.sqlite").unwrap(),
            version: NonZeroU32::new(self.version).unwrap(),
            minimum: NonZeroU32::MIN,
        }
    }
    fn open_outcome(&self) -> OpenOutcome {
        self.outcome.clone()
    }
    fn layout_fingerprint(&self) -> StorageFuture<'_, LayoutFingerprint> {
        Box::pin(async move { Ok(LayoutFingerprint::of(self.schema.as_bytes())) })
    }
}

impl Identified for NoteV1 {
    const ID: &'static str = "app.note";
}
impl StoredObject for NoteV1 {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::Latest;
    fn key(&self) -> &String {
        &self.id
    }
}
impl Superseded for NoteV1 {
    type Next = Note;
    fn upgrade(self) -> harmos_domain::Result<Note> {
        Ok(Note {
            id: self.id,
            text: self.text,
            pinned: false,
        })
    }
}
impl Identified for Note {
    const ID: &'static str = "app.note";
}
impl StoredObject for Note {
    type Key = String;
    const RETENTION: ObjectRetention = ObjectRetention::Latest;
    fn key(&self) -> &String {
        &self.id
    }
}

/* === Private Functions === */

fn layout(version: u32, outcome: OpenOutcome, schema: &'static str) -> Arc<dyn StorageLayout> {
    Arc::new(Layout { version, outcome, schema })
}

fn upgraded(from: u32, to: u32) -> OpenOutcome {
    OpenOutcome::Upgraded {
        from: NonZeroU32::new(from).unwrap(),
        to: NonZeroU32::new(to).unwrap(),
    }
}

fn lock_with(text: &str) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("storage.lock");
    std::fs::write(&path, text).unwrap();
    (directory, path)
}

fn released(schema: &str, revision: Option<u32>) -> String {
    let mut text = format!("[layout.\"acme.sqlite\"]\n1 = \"{}\"\n", LayoutFingerprint::of(schema.as_bytes()));
    if let Some(revision) = revision {
        text.push_str(&format!("\n[types]\n\"app.note\" = [{revision}]\n"));
    }
    text
}

fn revision<T: StoredObject>() -> u32 {
    harmos_domain::model::storage::catalog::object_schema::<T>().unwrap().version.get()
}

/* === Tests === */

/// Harmos' Own Memory Backends Are Locked Like Any Product Backend.
#[tokio::test]
async fn memory_backend_formats_are_locked() {
    let lock = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/storage.lock");
    let report = check(StorageConformance {
        lock,
        histories: vec![],
        layouts: vec![
            LayoutConformance {
                fresh: Arc::new(Backend::with_catalog(ObjectCatalog::default(), history())),
                upgraded: vec![],
            },
            LayoutConformance {
                fresh: Arc::new(RecoveryBackend::new(history())),
                upgraded: vec![],
            },
        ],
        objects: None,
    })
    .await
    .unwrap();
    assert!(report.is_clean(), "{report}");
}

#[tokio::test]
async fn layout_changes_need_a_version_bump_and_matching_upgrades() {
    let (_directory, lock) = lock_with(&released("v1", None));

    // Unchanged Released Layout.
    let clean = check(StorageConformance {
        lock: lock.clone(),
        histories: vec![],
        layouts: vec![LayoutConformance {
            fresh: layout(1, OpenOutcome::Current, "v1"),
            upgraded: vec![],
        }],
        objects: None,
    })
    .await
    .unwrap();
    assert!(clean.is_clean(), "{clean}");

    // Edited Schema at the Released Version.
    let edited = check(StorageConformance {
        lock: lock.clone(),
        histories: vec![],
        layouts: vec![LayoutConformance {
            fresh: layout(1, OpenOutcome::Current, "v1 + column"),
            upgraded: vec![],
        }],
        objects: None,
    })
    .await
    .unwrap();
    assert!(edited.violations.iter().any(|violation| violation.contains("without a version bump")), "{edited}");

    // A New Version Whose Upgrade Path Produces a Different Layout Than a Fresh Root.
    let drifted = check(StorageConformance {
        lock: lock.clone(),
        histories: vec![],
        layouts: vec![LayoutConformance {
            fresh: layout(2, OpenOutcome::Current, "v2"),
            upgraded: vec![layout(2, upgraded(1, 2), "v2 drifted")],
        }],
        objects: None,
    })
    .await
    .unwrap();
    assert!(drifted.violations.iter().any(|violation| violation.contains("differs from a fresh")), "{drifted}");
    assert!(drifted.violations.iter().any(|violation| violation.contains("not released yet")), "{drifted}");

    // A Fixture That Did Not Upgrade.
    let stale = check(StorageConformance {
        lock: lock.clone(),
        histories: vec![],
        layouts: vec![LayoutConformance {
            fresh: layout(1, OpenOutcome::Current, "v1"),
            upgraded: vec![layout(1, OpenOutcome::Current, "v1")],
        }],
        objects: None,
    })
    .await
    .unwrap();
    assert!(stale.violations.iter().any(|violation| violation.contains("not as an upgrade")), "{stale}");
}

#[tokio::test]
async fn released_object_revisions_keep_a_path_to_the_current_shape() {
    let (_directory, lock) = lock_with(&released("v1", Some(revision::<NoteV1>())));
    let layouts = || {
        vec![LayoutConformance {
            fresh: layout(1, OpenOutcome::Current, "v1"),
            upgraded: vec![],
        }]
    };

    // The Shape Changed and the Released Revision Was Dropped.
    let dropped = ObjectCatalog {
        entries: vec![ObjectDefinition::of::<Note>()],
    };
    let report = check(StorageConformance {
        lock: lock.clone(),
        histories: vec![],
        layouts: layouts(),
        objects: Some(&dropped),
    })
    .await
    .unwrap();
    assert!(report.violations.iter().any(|violation| violation.contains("has no definition")), "{report}");

    // The Released Revision Is Kept as a Superseded Shape; Only the New Revision Awaits Release.
    let migrated = ObjectCatalog {
        entries: vec![ObjectDefinition::of::<Note>(), ObjectDefinition::superseded::<NoteV1>()],
    };
    let report = check(StorageConformance {
        lock: lock.clone(),
        histories: vec![],
        layouts: layouts(),
        objects: Some(&migrated),
    })
    .await
    .unwrap();
    assert_eq!(report.violations.len(), 1, "{report}");
    assert!(report.violations[0].contains(&format!("revision {} is not released yet", revision::<Note>())), "{report}");
}

#[tokio::test]
async fn upgraded_fixtures_keep_their_recorded_history() {
    let catalog = || ObjectCatalog {
        entries: vec![ObjectDefinition::of::<Note>()],
    };
    let primary = Arc::new(Backend::with_catalog(catalog(), history()));
    let storage = harmos_storage::StorageManager::with_catalog(
        catalog(),
        harmos_storage::StorageBackends {
            primary: primary.clone(),
            state: Arc::new(RecoveryBackend::new(history())),
        },
        crate::manager::backend::storage_settings(),
    )
    .unwrap();
    crate::manager::fixture::start(&storage).await;
    let written = storage
        .write_object(&Note {
            id: "a".into(),
            text: "first".into(),
            pinned: false,
        })
        .await
        .unwrap();
    storage.flush_until(&written.position).await.unwrap();

    // The Releasing Build Records the Fixture's History.
    let recorded = history_digest(primary.as_ref()).await.unwrap();
    assert_eq!(history_digest(primary.as_ref()).await.unwrap(), recorded, "the digest is stable");
    let (_directory, lock) = lock_with(&format!("[history]\n\"v1\" = \"{recorded}\"\n"));
    let fixture = || {
        vec![HistoryFixture {
            name: "v1".into(),
            backend: primary.clone(),
        }]
    };
    let kept = check(StorageConformance {
        lock: lock.clone(),
        layouts: vec![],
        histories: fixture(),
        objects: None,
    })
    .await
    .unwrap();
    assert!(kept.is_clean(), "{kept}");

    // An Upgrade That Moved or Rewrote History Is Caught.
    let rewritten = storage
        .write_object(&Note {
            id: "a".into(),
            text: "rewritten".into(),
            pinned: false,
        })
        .await
        .unwrap();
    storage.flush_until(&rewritten.position).await.unwrap();
    let moved = check(StorageConformance {
        lock,
        layouts: vec![],
        histories: fixture(),
        objects: None,
    })
    .await
    .unwrap();
    assert!(moved.violations.iter().any(|violation| violation.contains("changed across the upgrade")), "{moved}");
    storage.close().await.unwrap();
}
