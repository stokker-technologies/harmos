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
mod error;
mod guest;
mod manifest;
mod metadata;

/* === Re-Exports === */

pub use archive::validate_path;
pub use error::Error;
pub use guest::{GUEST_METADATA_SECTION, guest_registration};
pub(crate) use manifest::relative_program;
pub use manifest::{Executable, Facility, File, Identity, Limits, Manifest, PackageMetadata, validate_launch};

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::Path;
// Third Party Imports
use sha2::{Digest, Sha256};

// Local Imports
use harmos_protocol::plugin::GuestRegistration;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct Bundle {
    manifest: Manifest,
    bytes: Vec<u8>,
    contents: BTreeMap<String, Range<usize>>,
    declarations: BTreeMap<String, GuestRegistration>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Bundle {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn inspect(bytes: &[u8], limits: Limits) -> Result<Self, Error> {
        let (manifest, contents) = archive::decode(bytes, limits)?;
        let mut declarations = BTreeMap::new();
        let mut owners = BTreeSet::new();
        for file in &manifest.files {
            let content = &bytes[contents[&file.path].clone()];
            if let Some(executable) = &file.executable {
                if executable.facility == Facility::Sidecar {
                    if !executable.registrations.is_empty() {
                        return Err(invalid("native catalogs are obtained through Plugin.Get"));
                    }
                    if !owners.insert((executable.facility, manifest.identity.name.clone(), &executable.target)) {
                        return Err(invalid("duplicate executable facility, owner, and target"));
                    }
                    continue;
                }
                let declaration = guest_registration(content)?;
                if !owners.insert((executable.facility, declaration.id.clone(), &executable.target)) {
                    return Err(invalid("duplicate executable facility, owner, and target"));
                }
                declarations.insert(file.path.clone(), declaration);
            }
        }
        Ok(Self {
            manifest,
            bytes: bytes.to_vec(),
            contents,
            declarations,
        })
    }

    /// Read and Inspect the Bundle at `path`, Refusing an Archive Over the Limit Before Reading It.
    pub fn open(path: &Path, limits: Limits) -> Result<Self, Error> {
        let archive = fs::File::open(path)?;
        let bytes = bounded(&archive, archive.metadata()?.len(), limits.archive_bytes, |size| Error::ArchiveBytes {
            size,
            limit: limits.archive_bytes,
        })?;
        Self::inspect(&bytes, limits)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn declaration(&self, path: &str) -> Option<&GuestRegistration> {
        self.declarations.get(path)
    }

    pub fn file(&self, path: &str) -> Option<&[u8]> {
        self.contents.get(path).map(|range| &self.bytes[range.clone()])
    }

    pub fn extract(&self, parent: &Path) -> Result<tempfile::TempDir, Error> {
        let directory = archive::staging(parent)?;
        self.write(directory.path())?;
        Ok(directory)
    }

    /// Write Every File Into an Empty Directory, the Manifest Last.
    pub(crate) fn write(&self, directory: &Path) -> Result<(), Error> {
        for file in &self.manifest.files {
            let path = directory.join(&file.path);
            std::fs::create_dir_all(path.parent().expect("a file has a staging parent"))?;
            let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
            output.write_all(self.file(&file.path).expect("verified file exists"))?;
            archive::permissions(&output, self.manifest.is_executable(file))?;
        }
        let path = directory.join("manifest.json");
        let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        serde_json::to_writer(&mut output, &self.manifest)?;
        archive::permissions(&output, false)?;
        Ok(())
    }
}

/* === Public Functions === */

pub fn digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let hash = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(hash.len() * 2);
    for byte in hash {
        let high = char::from(HEX[usize::from(byte >> 4)]);
        let low = char::from(HEX[usize::from(byte & 0x0f)]);
        encoded.push(high);
        encoded.push(low);
    }
    encoded
}

/// Read One Bundle Source File, Refusing a File Over the Limit Before Reading It.
pub fn read(path: &Path, limits: Limits) -> Result<Vec<u8>, Error> {
    let file = fs::File::open(path)?;
    bounded(&file, file.metadata()?.len(), limits.file_bytes, |size| Error::FileBytes {
        path: path.display().to_string(),
        size,
        limit: limits.file_bytes,
    })
}

/* === Private Functions === */

/// Read at Most `limit` Bytes; a Larger Declared Length Reads Nothing and Growth Past It Stops One Byte Beyond.
fn bounded(input: impl Read, length: u64, limit: usize, refuse: impl Fn(usize) -> Error) -> Result<Vec<u8>, Error> {
    let length = usize::try_from(length).unwrap_or(usize::MAX);
    if length > limit {
        return Err(refuse(length));
    }
    let mut bytes = Vec::with_capacity(length);
    input.take((limit as u64).saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(refuse(bytes.len()));
    }
    Ok(bytes)
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/// Validate a Manifest Whose File and Registration Counts `metadata::preflight` Already Bounded.
fn validate(manifest: &Manifest) -> Result<(), Error> {
    if let Some(launch) = &manifest.launch {
        validate_launch(launch)?;
    }
    if manifest.schema != 1 {
        return Err(invalid("unsupported schema"));
    }
    let name = &manifest.identity.name;
    let native = manifest.launch.is_some()
        || manifest.files.iter().any(|file| file.executable.as_ref().is_some_and(|executable| executable.facility == Facility::Sidecar));
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || (native && byte == b'.'))
    {
        return Err(invalid("invalid plugin identity"));
    }
    let mut paths = BTreeSet::new();
    let mut previous = None;
    for file in &manifest.files {
        archive::validate_path(&file.path)?;
        if previous.is_some_and(|value: &str| value >= file.path.as_str()) {
            return Err(invalid("files are not in unique path order"));
        }
        previous = Some(&file.path);
        if !paths.insert(file.path.to_ascii_lowercase()) {
            return Err(invalid("case-insensitive file collision"));
        }
        if let Some(executable) = &file.executable {
            if executable.target.is_empty()
                || executable.target.len() > 128
                || !executable.target.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            {
                return Err(invalid("invalid executable target"));
            }
            let mut previous = None;
            for registration in &executable.registrations {
                if !harmos_domain::artifact_subset(&registration.namespace)
                    || registration.schema == 0
                    || previous.is_some_and(|value: &str| value >= registration.namespace.as_str())
                {
                    return Err(invalid("invalid, duplicate, or unordered registration"));
                }
                previous = Some(&registration.namespace);
                serde_json::from_slice::<&serde_json::value::RawValue>(&registration.payload)?;
            }
        }
    }
    for path in &paths {
        for (offset, _) in path.match_indices('/') {
            if paths.contains(&path[..offset]) {
                return Err(invalid("file path is another file's parent"));
            }
        }
    }
    Ok(())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    /// Count the Bytes a Bounded Read Pulls From Its Input.
    struct Counting<'a>(&'a [u8], usize);

    impl Read for Counting<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let read = self.0.read(buffer)?;
            self.1 += read;
            Ok(read)
        }
    }

    #[test]
    fn an_over_limit_file_is_refused_before_it_is_read() {
        // A Declared Length Over the Limit Reads Nothing; Growth Past It Stops One Byte Beyond the Limit.
        let refuse = |size| Error::TotalBytes { size, limit: 4 };
        for (length, read) in [(10, 0), (2, 5)] {
            let mut input = Counting(b"0123456789", 0);
            assert!(matches!(bounded(&mut input, length, 4, refuse), Err(Error::TotalBytes { limit: 4, .. })));
            assert_eq!(input.1, read);
        }

        // Paths Keep Their Typed Limit Errors.
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("plugin.bundle");
        fs::write(&path, b"0123456789").unwrap();
        let limits = Limits {
            archive_bytes: 4,
            file_bytes: 4,
            ..Limits::default()
        };
        assert!(matches!(read(&path, limits), Err(Error::FileBytes { size: 10, limit: 4, .. })));
        assert!(matches!(Bundle::open(&path, limits), Err(Error::ArchiveBytes { size: 10, limit: 4 })));
    }
}
