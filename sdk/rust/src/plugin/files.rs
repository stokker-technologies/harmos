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
use harmos_protocol::source::{FILES_LIST, FILES_READ, Selection, identity, types};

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
    let files = blocking(move || select(&request)).await?;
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

/// The Files the Source Selection Chooses, Matched Before Any Is Opened; Links Are Never Followed and a Missing Root Selects Nothing.
fn select(request: &FilesListRequest) -> io::Result<Vec<SourceFile>> {
    let root = Path::new(&request.root);
    let selection = Selection::new(&request.include, &request.exclude, request.newest);
    let Some(selection) = selection.map_err(|error| io::Error::new(ErrorKind::InvalidInput, error))? else {
        return Ok(file(root, String::new())?.into_iter().collect());
    };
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
            if kind.is_dir() && selection.recursive() {
                directories.push(path);
            } else if kind.is_file()
                && selection.selects(&path)
                && let Some(file) = file(&root.join(&path), path)?
            {
                files.push(file);
            }
        }
    }
    Ok(selection.choose(files))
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
    use std::time::{Duration, SystemTime};

    #[test]
    fn listing_applies_excludes_and_newest_per_include_without_following_links() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("nested/deeper")).unwrap();
        for (path, year) in [("a.log", 2021), ("notes.txt", 2020), ("old.txt", 2019), ("nested/b.log", 2022), ("nested/deeper/c.log", 2023)]
        {
            fs::write(root.path().join(path), path).unwrap();
            let modified = SystemTime::UNIX_EPOCH + Duration::from_secs((year - 1970) * 365 * 86_400);
            File::options().write(true).open(root.path().join(path)).unwrap().set_modified(modified).unwrap();
        }
        let list = |root: &Path, include: &[&str], exclude: &[&str], newest: bool| {
            let globs = |globs: &[&str]| globs.iter().map(|glob| glob.to_string()).collect();
            let request = FilesListRequest {
                root: root.to_str().unwrap().into(),
                include: globs(include),
                exclude: globs(exclude),
                newest,
            };
            select(&request)
        };
        let paths = |include: &[&str], exclude: &[&str], newest: bool| {
            list(root.path(), include, exclude, newest).unwrap().into_iter().map(|file| file.path).collect::<Vec<_>>()
        };
        assert_eq!(paths(&["*.log"], &[], false), ["a.log"]);
        assert_eq!(paths(&["**/*.log"], &[], false), ["a.log", "nested/b.log", "nested/deeper/c.log"]);
        assert_eq!(paths(&["nested/*.log", "notes.txt"], &[], false), ["nested/b.log", "notes.txt"]);
        assert_eq!(paths(&["*.{log,txt}"], &[], false), ["a.log", "notes.txt", "old.txt"]);
        assert!(paths(&["A.log"], &[], false).is_empty());

        // Excludes Win Over Includes, and Newest Keeps the Newest Non-Excluded File of Each Include
        assert_eq!(paths(&["**/*.log"], &["nested/deeper/**"], false), ["a.log", "nested/b.log"]);
        assert_eq!(paths(&["**/*.log", "*.txt"], &["nested/deeper/**"], true), ["nested/b.log", "notes.txt"]);
        let refused = list(root.path(), &[], &["*.log"], false).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::InvalidInput);

        // Without Includes the Root Is One File
        let file = list(&root.path().join("a.log"), &[], &[], false).unwrap().remove(0);
        assert_eq!((file.path.as_str(), file.size, file.identity.len()), ("", 5, 16));
        assert!(list(&root.path().join("missing"), &["*.log"], &[], false).unwrap().is_empty());
    }
}
