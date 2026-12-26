/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Host Transport: Local Directory Listing and the Local File Reader.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

// Third Party Imports

// Local Imports
use super::SourceFile;
use crate::local::{io_error, validate_local_path};
use crate::{BackendFailure, ByteRange, Error, FileRead, FileSource, Result, StorageManager};
use harmos_domain::model::storage::{DirectoryRule, DirectorySelection};
use harmos_protocol::source::Selection;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub(super) async fn list(storage: &StorageManager, root: &str, include: &[String], selection: &Selection) -> Result<Vec<SourceFile>> {
    // A Missing Root Selects Nothing, as on a Plugin.
    let directory = PathBuf::from(root);
    if !blocking(move || Ok(fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()))).await? {
        return Ok(Vec::new());
    }
    // The Scan Only Narrows to the Includes; the Source Selection Decides Before Any File Is Opened.
    let rules = include.iter().map(|pattern| DirectoryRule { pattern: pattern.clone(), include: true }).collect();
    let directory = DirectorySelection {
        root: root.into(),
        recursive: selection.recursive(),
        rules,
    };
    let mut reader = storage.list_directory(directory).await?;
    let mut files = Vec::new();
    while let Some(entry) = reader.next().await? {
        if entry.directory || !selection.selects(&entry.path) {
            continue;
        }
        if let Some(file) = stat(Path::new(root).join(&entry.path), entry.path.clone()).await? {
            files.push(file);
        }
    }
    Ok(files)
}

pub(super) async fn file(path: &str) -> Result<Option<SourceFile>> {
    stat(PathBuf::from(path), String::new()).await
}

pub(super) async fn read(storage: &StorageManager, path: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
    let request = FileRead {
        source: FileSource::Local(path.into()),
        range: ByteRange { offset, limit: Some(length) },
    };
    let mut reader = storage.read_file(request).await?;
    let mut data = Vec::new();
    while let Some(batch) = reader.next_raw(false).await? {
        data.extend_from_slice(&batch.bytes);
    }
    Ok(data)
}

/* === Private Functions === */

/// One Regular File's Row; Missing Paths, Directories and Links Have None.
async fn stat(path: PathBuf, relative: String) -> Result<Option<SourceFile>> {
    blocking(move || {
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error("inspect source", &path, error)),
        }
        let path = validate_local_path(&path)?;
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error("open source", &path, error)),
        };
        let metadata = file.metadata().map_err(|error| io_error("inspect source", &path, error))?;
        Ok(Some(SourceFile {
            path: relative,
            size: metadata.len(),
            modified: metadata.modified().ok().map(Into::into),
            identity: harmos_protocol::source::identity(&file).map_err(|error| io_error("identify source", &path, error))?,
        }))
    })
    .await
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let context = crate::execution::Context::current();
    tokio::task::spawn_blocking(move || context.blocking(work))
        .await
        .map_err(|error| Error::backend("source task", BackendFailure::Permanent, error))?
}

/* === Tests === */
