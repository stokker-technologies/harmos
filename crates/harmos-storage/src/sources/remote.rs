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
use super::{SourceFile, join};
use crate::Result;
use harmos_protocol::source::Selection;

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

/// The Files Under `root` the Selection Picks; Symbolic Links and Special Files Are Never Selected.
pub(super) async fn select(remote: &mut impl Remote, root: &str, selection: &Selection) -> Result<Vec<SourceFile>> {
    let mut files = Vec::new();
    let mut directories = vec![String::new()];
    while let Some(directory) = directories.pop() {
        let Some(entries) = remote.entries(&join(root, &directory)).await? else { continue };
        for entry in entries {
            let path = if directory.is_empty() { entry.name.clone() } else { format!("{directory}/{}", entry.name) };
            match entry.kind {
                Kind::Directory if selection.recursive() => directories.push(path),
                Kind::File if selection.selects(&path) => files.push(entry.file(path)),
                _ => {}
            }
        }
    }
    Ok(files)
}

/// One Regular File's Row, or None When It Is Missing or Not a File.
pub(super) async fn file(remote: &mut impl Remote, path: &str) -> Result<Option<SourceFile>> {
    Ok(remote.stat(path).await?.filter(|entry| entry.kind == Kind::File).map(|entry| entry.file(String::new())))
}

/* === Private Functions === */

/* === Tests === */
