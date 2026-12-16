/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Released Storage Formats Must Not Change Without a Declared Migration.
//!
//! A crate that owns a backend layout or stored object definitions commits one `storage.lock`
//! recording what it has released, and calls [`check`] from one test. The check fails when a
//! layout changes without a version bump, when a fresh and an upgraded root disagree, when a
//! released entry is edited, or when a released object revision loses its path to the current
//! definition, or when an upgraded fixture's history (saved position, schemas, object revisions and
//! mutation receipts) differs from what its releasing build recorded. Set `HARMOS_UPDATE_LOCK=1` to
//! append new entries; existing entries never change.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;

// Third Party Imports

// Local Imports
use crate::query::{ObjectSelection, ObjectVersions, SchemaSelection};
use crate::{Error, LayoutFingerprint, ObjectCatalog, OpenOutcome, ReadLimits, Result, ScanPage, StorageBackend, StorageLayout};

/* === Constants === */

const UPDATE: &str = "HARMOS_UPDATE_LOCK";
const SCAN_ROWS: NonZeroUsize = NonZeroUsize::new(1024).unwrap();
const SCAN_BYTES: NonZeroUsize = NonZeroUsize::new(16 << 20).unwrap();
const HEADER: &str = "# Stored formats released by this crate. Entries are append-only.\n\
# Checked by harmos_storage::conformance::formats::check; set HARMOS_UPDATE_LOCK=1 to append.\n";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What One Crate Owns: Zero or More Backend Layouts and Optionally an Object Catalog.
pub struct StorageConformance<'a> {
    pub lock: PathBuf,
    pub layouts: Vec<LayoutConformance>,
    pub histories: Vec<HistoryFixture>,
    pub objects: Option<&'a ObjectCatalog>,
}

/// A Committed Root Opened by This Build. The Build That Released It Records Its History Digest;
/// Every Later Build Must Reproduce It After Upgrading.
pub struct HistoryFixture {
    pub name: String,
    pub backend: Arc<dyn StorageBackend>,
}

/// One Backend Format: a Freshly Created Root and Roots Opened From Committed Older Fixtures.
pub struct LayoutConformance {
    pub fresh: Arc<dyn StorageLayout>,
    pub upgraded: Vec<Arc<dyn StorageLayout>>,
}

#[derive(Debug, Default)]
pub struct StorageReport {
    pub appended: Vec<String>,
    pub violations: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Lock {
    layouts: BTreeMap<String, BTreeMap<u32, String>>,
    types: BTreeMap<String, Vec<u32>>,
    histories: BTreeMap<String, String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl StorageReport {
    pub fn is_clean(&self) -> bool {
        self.violations.is_empty()
    }
}

impl fmt::Display for StorageReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.violations.iter().try_for_each(|violation| writeln!(formatter, "storage.lock: {violation}"))?;
        self.appended.iter().try_for_each(|entry| writeln!(formatter, "storage.lock: appended {entry}"))
    }
}

impl Lock {
    fn parse(text: &str) -> std::result::Result<Self, String> {
        let mut lock = Self::default();
        let mut section: Option<Option<String>> = None;
        for (number, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fail = |reason: &str| format!("line {}: {reason}: `{line}`", number + 1);
            if line == "[types]" {
                section = Some(None);
                continue;
            }
            if line == "[history]" {
                section = Some(Some(String::new()));
                continue;
            }
            if let Some(format) = line.strip_prefix("[layout.").and_then(|rest| rest.strip_suffix(']')) {
                let format = unquote(format).ok_or_else(|| fail("expected a quoted format"))?;
                lock.layouts.entry(format.clone()).or_default();
                section = Some(Some(format));
                continue;
            }
            let (key, value) = line.split_once('=').ok_or_else(|| fail("expected `key = value`"))?;
            let (key, value) = (key.trim(), value.trim());
            match &section {
                Some(Some(format)) if format.is_empty() => {
                    let name = unquote(key).ok_or_else(|| fail("expected a quoted fixture name"))?;
                    let digest = unquote(value).ok_or_else(|| fail("expected a quoted digest"))?;
                    LayoutFingerprint::parse(&digest).ok_or_else(|| fail("expected a sha256 digest"))?;
                    lock.histories.insert(name, digest);
                }
                Some(Some(format)) => {
                    let version = key.parse::<u32>().map_err(|_| fail("expected a layout version"))?;
                    let fingerprint = unquote(value).ok_or_else(|| fail("expected a quoted fingerprint"))?;
                    LayoutFingerprint::parse(&fingerprint).ok_or_else(|| fail("expected a sha256 fingerprint"))?;
                    lock.layouts.entry(format.clone()).or_default().insert(version, fingerprint);
                }
                Some(None) => {
                    let id = unquote(key).ok_or_else(|| fail("expected a quoted identity"))?;
                    let list = value.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')).ok_or_else(|| fail("expected a list"))?;
                    let revisions = list
                        .split(',')
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(|item| item.parse::<u32>().map_err(|_| fail("expected revisions")))
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    lock.types.insert(id, revisions);
                }
                None => return Err(fail("entry outside a section")),
            }
        }
        Ok(lock)
    }

    fn render(&self) -> String {
        let mut text = String::from(HEADER);
        for (format, versions) in &self.layouts {
            text.push_str(&format!("\n[layout.\"{format}\"]\n"));
            versions.iter().for_each(|(version, fingerprint)| text.push_str(&format!("{version} = \"{fingerprint}\"\n")));
        }
        if !self.histories.is_empty() {
            text.push_str("\n[history]\n");
            self.histories.iter().for_each(|(name, digest)| text.push_str(&format!("\"{name}\" = \"{digest}\"\n")));
        }
        if !self.types.is_empty() {
            text.push_str("\n[types]\n");
            for (id, revisions) in &self.types {
                let list = revisions.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
                text.push_str(&format!("\"{id}\" = [{list}]\n"));
            }
        }
        text
    }
}

/* === Public Functions === */

/// Compare What the Crate Writes Now With What It Has Released.
pub async fn check(conformance: StorageConformance<'_>) -> Result<StorageReport> {
    let update = std::env::var(UPDATE).is_ok_and(|value| value == "1");
    let existing = match std::fs::read_to_string(&conformance.lock) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(Error::backend("read storage.lock", crate::BackendFailure::Permanent, error)),
    };
    let mut lock = match &existing {
        Some(text) => {
            Lock::parse(text).map_err(|reason| Error::backend("parse storage.lock", crate::BackendFailure::Permanent, Message(reason)))?
        }
        None => Lock::default(),
    };
    let mut report = StorageReport::default();
    for layout in &conformance.layouts {
        check_layout(layout, &mut lock, update, &mut report).await?;
    }
    for fixture in &conformance.histories {
        let digest = history_digest(fixture.backend.as_ref()).await?.to_string();
        match lock.histories.get(&fixture.name) {
            Some(locked) if *locked != digest => report.violations.push(format!(
                "history `{}` changed across the upgrade (locked {locked}, now {digest}); positions, schemas, objects or receipts moved",
                fixture.name
            )),
            Some(_) => {}
            None => {
                report.appended.push(format!("history `{}`", fixture.name));
                if update {
                    lock.histories.insert(fixture.name.clone(), digest);
                }
            }
        }
    }
    if let Some(catalog) = conformance.objects {
        check_objects(catalog, &mut lock, update, &mut report)?;
    }
    if !report.appended.is_empty() {
        if update {
            std::fs::write(&conformance.lock, lock.render())
                .map_err(|error| Error::backend("write storage.lock", crate::BackendFailure::Permanent, error))?;
        } else {
            report.violations.extend(
                std::mem::take(&mut report.appended).into_iter().map(|entry| format!("{entry} is not released yet; run with {UPDATE}=1")),
            );
        }
    }
    Ok(report)
}

/// Digest of What a Root Promises to Keep: Its Saved Position, Registered Schemas, Every Retained
/// Object Revision and Every Mutation Receipt, Each in Commit Order.
pub async fn history_digest(backend: &dyn StorageBackend) -> Result<LayoutFingerprint> {
    let saved = backend.get_saved_position().await?;
    let snapshot = backend.create_snapshot(&saved).await?;
    let mut digest = Vec::new();
    add(&mut digest, "saved", &(&saved.history, saved.sequence))?;
    let page = |after| ScanPage {
        after,
        rows: SCAN_ROWS,
        bytes: SCAN_BYTES,
    };
    let mut after = 0;
    loop {
        let schemas = backend.list_schemas(&snapshot, &SchemaSelection { schema: None }, page(after)).await?;
        let Some(last) = schemas.last().map(|schema| schema.position.sequence) else { break };
        for schema in &schemas {
            add(&mut digest, "schema", &(schema.position.sequence, &schema.key))?;
        }
        after = last;
    }
    let objects = ObjectSelection {
        schema: None,
        key: None,
        versions: ObjectVersions::Revisions,
        any_revision: false,
    };
    let mut after = 0;
    loop {
        // Pruned Revisions Are Not History the Root Keeps; Record Where Retention Resumes.
        let entries = match backend.list_object_revisions(&snapshot, &objects, page(after)).await {
            Err(Error::Gap { available, .. }) if available > after + 1 => {
                add(&mut digest, "gap", &available)?;
                after = available - 1;
                continue;
            }
            entries => entries?,
        };
        let Some(last) = entries.last().map(|entry| entry.position.sequence) else { break };
        for entry in &entries {
            add(&mut digest, "object", entry)?;
        }
        after = last;
    }
    let mut receipts = backend.list_mutation_receipts(ReadLimits { rows: SCAN_ROWS, bytes: SCAN_BYTES }).await?;
    receipts.sort_by(|left, right| (&left.mutation.window, &left.mutation.key).cmp(&(&right.mutation.window, &right.mutation.key)));
    for receipt in &receipts {
        add(&mut digest, "receipt", receipt)?;
    }
    backend.delete_snapshot(&snapshot).await?;
    Ok(LayoutFingerprint::of(&digest))
}

/* === Private Functions === */

async fn check_layout(layout: &LayoutConformance, lock: &mut Lock, update: bool, report: &mut StorageReport) -> Result<()> {
    let format = layout.fresh.format();
    format.validate()?;
    let id = format.id.to_string();
    let version = format.version;
    if layout.fresh.open_outcome() != OpenOutcome::Current {
        report.violations.push(format!("layout `{id}`: a fresh root must open as current"));
    }
    let fingerprint = layout.fresh.layout_fingerprint().await?.to_string();
    let released = lock.layouts.entry(id.clone()).or_default();
    if let Some((&latest, _)) = released.last_key_value()
        && latest > version.get()
    {
        report.violations.push(format!("layout `{id}`: this build writes {version}, older than released {latest}"));
    }
    match released.get(&version.get()) {
        Some(locked) if *locked != fingerprint => report.violations.push(format!(
            "layout `{id}` {version} changed without a version bump (locked {locked}, now {fingerprint}); declare a migration to a new version"
        )),
        Some(_) => {}
        None => {
            report.appended.push(format!("layout `{id}` {version}"));
            if update {
                released.insert(version.get(), fingerprint.clone());
            }
        }
    }
    for upgraded in &layout.upgraded {
        let found = upgraded.format();
        if found.id != format.id {
            report.violations.push(format!("layout `{id}`: an upgrade fixture opened as `{}`", found.id));
            continue;
        }
        match upgraded.open_outcome() {
            OpenOutcome::Upgraded { from, to } if to == version => {
                let upgraded_fingerprint = upgraded.layout_fingerprint().await?.to_string();
                if upgraded_fingerprint != fingerprint {
                    report.violations.push(format!(
                        "layout `{id}`: a root upgraded from {from} differs from a fresh {version} root ({upgraded_fingerprint} vs {fingerprint})"
                    ));
                }
            }
            outcome => {
                report.violations.push(format!("layout `{id}`: an upgrade fixture opened as {outcome:?}, not as an upgrade to {version}"))
            }
        }
    }
    Ok(())
}

fn check_objects(catalog: &ObjectCatalog, lock: &mut Lock, update: bool, report: &mut StorageReport) -> Result<()> {
    catalog.validate()?;
    let mut registered: BTreeMap<String, Vec<(u32, bool)>> = BTreeMap::new();
    for definition in catalog.definitions() {
        let key = definition.schema()?;
        registered.entry(key.id.to_string()).or_default().push((key.version.get(), definition.is_superseded()));
    }
    for (id, revisions) in &lock.types {
        let known = registered.get(id);
        for revision in revisions {
            if !known.is_some_and(|known| known.iter().any(|(version, _)| version == revision)) {
                report.violations.push(format!(
                    "object `{id}` revision {revision} was released but has no definition; register its shape with ObjectDefinition::superseded"
                ));
            }
        }
    }
    for (id, revisions) in &registered {
        for (revision, _) in revisions.iter().filter(|(_, superseded)| !superseded) {
            let released = lock.types.entry(id.clone()).or_default();
            if !released.contains(revision) {
                report.appended.push(format!("object `{id}` revision {revision}"));
                if update {
                    released.push(*revision);
                }
            }
        }
    }
    lock.types.retain(|_, revisions| !revisions.is_empty());
    Ok(())
}

fn add(digest: &mut Vec<u8>, label: &str, value: &impl serde::Serialize) -> Result<()> {
    digest.extend_from_slice(label.as_bytes());
    let encoded =
        serde_json::to_vec(value).map_err(|error| Error::backend("digest storage history", crate::BackendFailure::Permanent, error))?;
    digest.extend_from_slice(&encoded);
    digest.push(b'\n');
    Ok(())
}

fn unquote(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains('"')).then(|| inner.to_owned())
}

#[derive(Debug)]
struct Message(String);

impl fmt::Display for Message {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Message {}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_round_trips() {
        let fingerprint = LayoutFingerprint::of(b"layout").to_string();
        let mut lock = Lock::default();
        lock.layouts.entry("acme.sqlite".into()).or_default().insert(9, fingerprint);
        lock.types.insert("app.angle".into(), vec![7, 11]);
        assert_eq!(Lock::parse(&lock.render()).unwrap(), lock);
    }

    #[test]
    fn malformed_locks_are_refused() {
        assert!(Lock::parse("1 = \"x\"").is_err());
        assert!(Lock::parse("[layout.\"acme.sqlite\"]\n1 = \"md5:00\"").is_err());
        assert!(Lock::parse("[types]\n\"app.angle\" = 7").is_err());
    }
}
