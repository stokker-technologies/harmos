/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

mod archive;
mod metadata;

/* === Re-Exports === */

pub use harmos_runtime::bundle::{Bundle, Error, Executable, Facility, File, Identity, Limits, Manifest, PackageMetadata, read};

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct Source<'a> {
    pub path: &'a str,
    pub bytes: &'a [u8],
    pub executable: Option<Executable>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Pack the Supplied Files; `launch` Replaces Native Executable Selection When Present.
pub fn build(identity: Identity, sources: &[Source<'_>], launch: Option<&[String]>, limits: Limits) -> Result<Bundle, Error> {
    if let Some(launch) = launch {
        harmos_runtime::bundle::validate_launch(launch)?;
    }
    if sources.len() > limits.files {
        return Err(Error::FileCount {
            count: sources.len(),
            limit: limits.files,
        });
    }
    // Refuse Sizes Before Hashing; a Single Oversized File Gets the More Specific Advice.
    if let Some(source) = sources.iter().find(|source| source.bytes.len() > limits.file_bytes) {
        return Err(Error::FileBytes {
            path: source.path.to_owned(),
            size: source.bytes.len(),
            limit: limits.file_bytes,
        });
    }
    let total = sources.iter().fold(0usize, |total, source| total.saturating_add(source.bytes.len()));
    if total > limits.total_file_bytes {
        return Err(Error::TotalBytes {
            size: total,
            limit: limits.total_file_bytes,
        });
    }
    let mut files = Vec::with_capacity(sources.len());
    let mut contents = BTreeMap::new();
    let mut metadata_bytes = metadata::identity_size(&identity, launch, limits.manifest_bytes)?;
    for source in sources {
        harmos_runtime::bundle::validate_path(source.path)?;
        if contents.insert(source.path.to_owned(), source.bytes).is_some() {
            return Err(invalid("duplicate file path"));
        }
        if let Some(executable) = source.executable.as_ref().filter(|value| value.registrations.len() > limits.registrations) {
            return Err(Error::RegistrationCount {
                path: source.path.to_owned(),
                count: executable.registrations.len(),
                limit: limits.registrations,
            });
        }
        let sha256 = crate::digest(source.bytes);
        metadata::file_size(source, &sha256, !files.is_empty(), &mut metadata_bytes, limits.manifest_bytes)?;
        let mut executable = source.executable.clone();
        if let Some(executable) = &mut executable {
            executable.registrations.sort_by(|left, right| left.namespace.cmp(&right.namespace));
        }
        files.push(File {
            path: source.path.to_owned(),
            size: source.bytes.len() as u64,
            sha256,
            executable,
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let manifest = Manifest {
        schema: 1,
        identity,
        files,
        launch: launch.map(<[String]>::to_vec),
    };
    let bytes = archive::encode(&manifest, &contents, limits)?;
    Bundle::inspect(&bytes, limits)
}

/* === Private Functions === */

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/* === Tests === */
