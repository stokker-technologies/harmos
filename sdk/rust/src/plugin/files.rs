/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Built-In File Service Every Plugin Serves to Its Host.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

// Third Party Imports
use prost_types::FileDescriptorSet;

// Local Imports
use crate::{Context, Error, Message, Result, SourceFile, Visibility, operation::Operation};
use harmos_protocol::plugin::{FilesListRequest, FilesListResponse, FilesReadRequest, FilesReadResponse};
use harmos_protocol::source::{FILES_LIST, FILES_READ, glob, identity, recursive, types};

/* === Constants === */

/* === Macros === */

macro_rules! message {
    ($($kind:ident),+) => {$(
        impl Message for $kind {
            fn name() -> String {
                concat!("harmos.plugin.v1.", stringify!($kind)).into()
            }

            fn types() -> FileDescriptorSet {
                types(&Self::name())
            }
        }
    )+};
}

message!(FilesListRequest, FilesListResponse, FilesReadRequest, FilesReadResponse);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The Protected `<plugin>.files.list` and `<plugin>.files.read` Operations Only the Host Calls.
pub(crate) fn operations(plugin: &str) -> Vec<Operation> {
    vec![
        Operation::new(format!("{plugin}.{FILES_LIST}"), list).visibility(Visibility::Protected),
        Operation::new(format!("{plugin}.{FILES_READ}"), read).visibility(Visibility::Protected),
    ]
}

/* === Private Functions === */

async fn list(_: &Context, request: FilesListRequest) -> Result<FilesListResponse> {
    let files = blocking(move || select(Path::new(&request.root), &request.globs)).await?;
    Ok(FilesListResponse { files })
}

async fn read(_: &Context, request: FilesReadRequest) -> Result<FilesReadResponse> {
    let data = blocking(move || {
        let mut file = File::open(&request.path)?;
        file.seek(SeekFrom::Start(request.offset))?;
        let mut data = Vec::new();
        file.take(request.length).read_to_end(&mut data)?;
        Ok(data)
    })
    .await?;
    Ok(FilesReadResponse { data })
}

/// Globs Match Slash-Relative Paths; Links Are Never Followed and a Missing Root Selects Nothing.
fn select(root: &Path, globs: &[String]) -> io::Result<Vec<SourceFile>> {
    if globs.is_empty() {
        return Ok(file(root, String::new())?.into_iter().collect());
    }
    let matchers = globs
        .iter()
        .map(|pattern| glob(pattern).map_err(|error| io::Error::new(ErrorKind::InvalidInput, error)))
        .collect::<io::Result<Vec<_>>>()?;
    let recursive = recursive(globs);
    let mut files = Vec::new();
    let mut directories = vec![String::new()];
    while let Some(directory) = directories.pop() {
        let entries = match fs::read_dir(root.join(&directory)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let path = if directory.is_empty() {
                name
            } else {
                format!("{directory}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_dir() && recursive {
                directories.push(path);
            } else if kind.is_file()
                && matchers.iter().any(|matcher| matcher.is_match(&path))
                && let Some(file) = file(&root.join(&path), path)?
            {
                files.push(file);
            }
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// One Regular File's Row; Missing Paths, Directories and Links Have None.
fn file(path: &Path, relative: String) -> io::Result<Option<SourceFile>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    Ok(Some(SourceFile {
        path: relative,
        size: metadata.len(),
        modified: metadata.modified().ok().map(Into::into),
        identity: identity(&file)?,
    }))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> io::Result<T> + Send + 'static) -> Result<T> {
    Ok(tokio::task::spawn_blocking(work).await.map_err(|error| Error::Other(Box::new(error)))??)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_matches_slash_relative_paths_without_following_links() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("nested/deeper")).unwrap();
        for path in ["a.log", "notes.txt", "nested/b.log", "nested/deeper/c.log"] {
            fs::write(root.path().join(path), path).unwrap();
        }
        let paths = |globs: &[&str]| {
            let globs = globs.iter().map(|glob| glob.to_string()).collect::<Vec<_>>();
            select(root.path(), &globs).unwrap().into_iter().map(|file| file.path).collect::<Vec<_>>()
        };
        assert_eq!(paths(&["*.log"]), ["a.log"]);
        assert_eq!(paths(&["**/*.log"]), ["a.log", "nested/b.log", "nested/deeper/c.log"]);
        assert_eq!(paths(&["nested/*.log", "*.txt"]), ["nested/b.log", "notes.txt"]);
        assert_eq!(paths(&["*.{log,txt}"]), ["a.log", "notes.txt"]);
        assert!(paths(&["A.log"]).is_empty());
        let file = select(&root.path().join("a.log"), &[]).unwrap().remove(0);
        assert_eq!((file.path.as_str(), file.size, file.identity.len()), ("", 5, 16));
        assert!(select(&root.path().join("missing"), &["*.log".into()]).unwrap().is_empty());
    }
}
