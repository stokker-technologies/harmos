/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Select Files Under a Remote Root the Way Plugins and Hosts Do.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::time::SystemTime;

// Third Party Imports

// Local Imports
use super::{SourceFile, join, refuse};
use crate::Result;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One Directory Entry of a Remote Transport.
pub(super) struct Entry {
    pub(super) name: String,
    pub(super) kind: Kind,
    pub(super) size: u64,
    pub(super) modified: Option<SystemTime>,
}

/* === Enums === */

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Directory,
    Other,
}

/* === Traits === */

/// A Remote Transport Without Server-Side Globs.
pub(super) trait Remote {
    /// The Entries of a Directory, or None When It Is Missing.
    async fn entries(&mut self, directory: &str) -> Result<Option<Vec<Entry>>>;
    /// One Path's Entry, or None When It Is Missing.
    async fn stat(&mut self, path: &str) -> Result<Option<Entry>>;
}

/* === Implementations === */

impl Entry {
    fn file(self, path: String) -> SourceFile {
        SourceFile {
            path,
            size: self.size,
            modified: self.modified.map(Into::into),
            identity: Vec::new(),
        }
    }
}

/* === Public Functions === */

/// Globs Match Slash-Relative Paths; Symbolic Links and Special Files Are Never Selected.
pub(super) async fn select(remote: &mut impl Remote, root: &str, globs: &[String]) -> Result<Vec<SourceFile>> {
    if globs.is_empty() {
        let entry = remote.stat(root).await?.filter(|entry| entry.kind == Kind::File);
        return Ok(entry.map(|entry| entry.file(String::new())).into_iter().collect());
    }
    let matchers = globs
        .iter()
        .map(|glob| harmos_protocol::source::glob(glob).map_err(|error| refuse(format!("Correct Source Glob `{glob}`: {error}"))))
        .collect::<Result<Vec<_>>>()?;
    let recursive = harmos_protocol::source::recursive(globs);
    let mut files = Vec::new();
    let mut directories = vec![String::new()];
    while let Some(directory) = directories.pop() {
        let Some(entries) = remote.entries(&join(root, &directory)).await? else { continue };
        for entry in entries {
            let path = if directory.is_empty() { entry.name.clone() } else { format!("{directory}/{}", entry.name) };
            match entry.kind {
                Kind::Directory if recursive => directories.push(path),
                Kind::File if matchers.iter().any(|matcher| matcher.is_match(&path)) => files.push(entry.file(path)),
                _ => {}
            }
        }
    }
    Ok(files)
}

/* === Private Functions === */

/* === Tests === */
