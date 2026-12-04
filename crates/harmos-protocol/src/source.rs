/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Source Builders and the File Rules Plugins and Hosts Share.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs::File;
use std::io;

// Third Party Imports
use globset::{GlobBuilder, GlobMatcher};
use prost::Message;
use prost_types::FileDescriptorSet;

// Local Imports
use crate::model::{Source, SshLocation, source::Location};

/* === Constants === */

/// Operation Suffix of the Built-In File Listing Every Plugin Serves to Its Host.
pub const FILES_LIST: &str = "files.list";
/// Operation Suffix of the Built-In File Range Read Every Plugin Serves to Its Host.
pub const FILES_READ: &str = "files.read";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Source {
    /// A Root on the Calling Plugin's Machine.
    pub fn plugin(path: impl Into<String>) -> Self {
        Self::at(Location::Plugin(path.into()))
    }

    /// A Root on the Host's Machine.
    pub fn host(path: impl Into<String>) -> Self {
        Self::at(Location::Host(path.into()))
    }

    /// An `ftp://` or `ftps://` URL; the User Name Goes in the URL.
    pub fn ftp(url: impl Into<String>) -> Self {
        Self::at(Location::Ftp(url.into()))
    }

    /// A Root on an SSH Server: `user@host` or `user@host:port`, and an Absolute Path; Read by a Host Built With `ssh`.
    pub fn ssh(host: impl Into<String>, path: impl Into<String>) -> Self {
        Self::at(Location::Ssh(SshLocation { host: host.into(), path: path.into() }))
    }

    /// Include Files Matching a Glob Relative to the Root; Without Globs the Root Is One File.
    pub fn glob(mut self, glob: impl Into<String>) -> Self {
        self.globs.push(glob.into());
        self
    }

    /// Name the Credential the Product Resolves.
    pub fn secret(mut self, secret: impl Into<String>) -> Self {
        self.secret = secret.into();
        self
    }

    /// Keep Only the Newest Selected File, Chosen Again on Every Listing.
    pub fn newest(mut self) -> Self {
        self.newest = true;
        self
    }

    fn at(location: Location) -> Self {
        Self {
            location: Some(location),
            ..Default::default()
        }
    }
}

/* === Public Functions === */

/// Compile One Source Glob: `*` Stays Within a Path Segment and `**` Crosses Them.
pub fn glob(pattern: &str) -> Result<GlobMatcher, globset::Error> {
    Ok(GlobBuilder::new(pattern).literal_separator(true).backslash_escape(false).build()?.compile_matcher())
}

/// The Descriptor Types of One Generated Message, Such as the File Service Requests.
pub fn types(name: &str) -> FileDescriptorSet {
    let descriptors = FileDescriptorSet::decode(include_bytes!("descriptors.bin").as_slice()).expect("generated protocol descriptors");
    crate::schema::message_types(&descriptors, name).expect("generated protocol message")
}

/// Whether Any Glob Can Select a File Below the Root's Top Level.
pub fn recursive(globs: &[String]) -> bool {
    globs.iter().any(|glob| glob.contains('/') || glob.contains("**"))
}

/// The Opaque Identity of an Opened File: Its Volume and File Index, Little-Endian.
pub fn identity(file: &File) -> io::Result<Vec<u8>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        Ok([metadata.dev().to_le_bytes(), metadata.ino().to_le_bytes()].concat())
    }
    #[cfg(windows)]
    {
        let information = winapi_util::file::information(file)?;
        Ok([information.volume_serial_number().to_le_bytes(), information.file_index().to_le_bytes()].concat())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Ok(Vec::new())
    }
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders_fill_the_source_value() {
        let source = Source::ssh("reader@lab:2222", "/var/log").glob("**/*.log").secret("lab").newest();
        assert_eq!(
            source.location,
            Some(Location::Ssh(SshLocation {
                host: "reader@lab:2222".into(),
                path: "/var/log".into(),
            }))
        );
        assert_eq!((source.globs, source.newest, source.secret.as_str()), (vec!["**/*.log".to_owned()], true, "lab"));
        assert_eq!(Source::plugin("/data").location, Some(Location::Plugin("/data".into())));
        let types = types("harmos.plugin.v1.FilesListResponse");
        let files = types.file.iter().map(|file| file.name()).collect::<Vec<_>>();
        assert!(files.contains(&"harmos/model/v1/source.proto") && files.contains(&"google/protobuf/timestamp.proto"));
    }

    #[test]
    fn globs_match_within_segments_unless_doubled() {
        let matches = |pattern: &str, path: &str| glob(pattern).unwrap().is_match(path);
        assert!(matches("*.log", "a.log"));
        assert!(!matches("*.log", "nested/a.log"));
        assert!(matches("**/*.log", "a.log"));
        assert!(matches("**/*.log", "nested/deeper/a.log"));
        assert!(matches("data/**/sample.*", "data/sample.bin"));
        assert!(!matches("data/*.log", "Data/a.log"));
        assert!(!matches("**/a.log", "a.log/extra"));
        assert!(!recursive(&["*.log".into()]) && recursive(&["**/*.log".into()]) && recursive(&["data/*.log".into()]));
    }
}
