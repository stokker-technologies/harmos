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
use crate::model::{Source, SourceFile, SshLocation, source::Location};

/* === Constants === */

/// Operation Suffix of the Built-In File Listing Every Plugin Serves to Its Host.
pub const FILES_LIST: &str = "files.list";
/// Operation Suffix of the Built-In File Range Read Every Plugin Serves to Its Host.
pub const FILES_READ: &str = "files.read";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The Files a Source Selects Under Its Root, Shared by Every Transport: Any Include Selects and Any Exclude Wins.
#[derive(Clone, Debug)]
pub struct Selection {
    include: Vec<GlobMatcher>,
    exclude: Vec<GlobMatcher>,
    recursive: bool,
    newest: bool,
}

/* === Enums === */

/// Why a Source's Globs Select No Files, Phrased as the Action That Fixes It.
#[derive(Debug, thiserror::Error)]
pub enum SelectionError {
    #[error("Correct Source Glob `{glob}`: {source}")]
    Glob { glob: String, source: globset::Error },
    #[error("Exclude Source Files: Add an Include Glob for the Excludes to Narrow")]
    ExcludeWithoutInclude,
}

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

    /// Select Files Matching a Glob Relative to the Root; Without Includes the Root Is One File.
    pub fn include(mut self, glob: impl Into<String>) -> Self {
        self.include.push(glob.into());
        self
    }

    /// Never List or Read Files Matching a Glob Relative to the Root, Even When Included.
    pub fn exclude(mut self, glob: impl Into<String>) -> Self {
        self.exclude.push(glob.into());
        self
    }

    /// Name the Credential the Product Resolves.
    pub fn secret(mut self, secret: impl Into<String>) -> Self {
        self.secret = secret.into();
        self
    }

    /// Keep Only the Newest Selected File of Each Include, Chosen After Excludes on Every Listing.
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

impl Selection {
    /// Compile a Source's Globs; None When the Root Is One File, and Excludes Need an Include.
    pub fn new(include: &[String], exclude: &[String], newest: bool) -> Result<Option<Self>, SelectionError> {
        if include.is_empty() {
            return if exclude.is_empty() { Ok(None) } else { Err(SelectionError::ExcludeWithoutInclude) };
        }
        let compile = |globs: &[String]| {
            globs
                .iter()
                .map(|pattern| glob(pattern).map_err(|source| SelectionError::Glob { glob: pattern.clone(), source }))
                .collect::<Result<Vec<_>, _>>()
        };
        Ok(Some(Self {
            include: compile(include)?,
            exclude: compile(exclude)?,
            recursive: include.iter().any(|glob| glob.contains('/') || glob.contains("**")),
            newest,
        }))
    }

    /// Whether Any Include Can Select a File Below the Root's Top Level.
    pub fn recursive(&self) -> bool {
        self.recursive
    }

    /// Whether a Slash-Relative File Path Is Selected: an Include Matches It and No Exclude Does.
    pub fn selects(&self, path: &str) -> bool {
        let matches = |globs: &[GlobMatcher]| globs.iter().any(|glob| glob.is_match(path));
        matches(&self.include) && !matches(&self.exclude)
    }

    /// The Selected Files in Path Order; With Newest, the Newest File of Each Include by Modification Time Then Path.
    pub fn choose(&self, mut files: Vec<SourceFile>) -> Vec<SourceFile> {
        files.retain(|file| self.selects(&file.path));
        if self.newest {
            let modified = |file: &SourceFile| file.modified.map(|time| (time.seconds, time.nanos));
            let newest = |glob: &GlobMatcher| {
                let candidates = files.iter().filter(|file| glob.is_match(&file.path));
                candidates
                    .max_by(|left, right| (modified(left), &left.path).cmp(&(modified(right), &right.path)))
                    .map(|file| file.path.clone())
            };
            let kept = self.include.iter().filter_map(newest).collect::<Vec<_>>();
            files.retain(|file| kept.contains(&file.path));
        }
        files.sort_by(|left, right| left.path.cmp(&right.path));
        files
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
        let source = Source::ssh("reader@lab:2222", "/var/log").include("**/*.log").exclude("archive/**").secret("lab").newest();
        assert_eq!(
            source.location,
            Some(Location::Ssh(SshLocation {
                host: "reader@lab:2222".into(),
                path: "/var/log".into(),
            }))
        );
        assert_eq!((&source.include[..], &source.exclude[..]), (&["**/*.log".to_owned()][..], &["archive/**".to_owned()][..]));
        assert_eq!((source.newest, source.secret.as_str()), (true, "lab"));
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
    }

    #[test]
    fn excludes_win_over_includes_and_need_one() {
        let selection = |include: &[&str], exclude: &[&str]| Selection::new(&globs(include), &globs(exclude), false);
        let logs = selection(&["**/*.log"], &["archive/**", "*.tmp.log"]).unwrap().unwrap();
        assert!(logs.selects("a.log") && logs.selects("nested/b.log"));
        assert!(!logs.selects("archive/a.log") && !logs.selects("a.tmp.log") && !logs.selects("notes.txt"));
        assert!(logs.recursive() && !selection(&["*.log"], &["**/*.tmp"]).unwrap().unwrap().recursive());
        assert!(selection(&[], &[]).unwrap().is_none());
        let refused = selection(&[], &["*.tmp"]).unwrap_err().to_string();
        assert_eq!(refused, "Exclude Source Files: Add an Include Glob for the Excludes to Narrow");
        assert!(selection(&["*.log"], &["["]).unwrap_err().to_string().starts_with("Correct Source Glob `[`"));
    }

    #[test]
    fn newest_keeps_the_newest_file_of_each_include_after_excludes() {
        let files =
            [("alpha-1", 1), ("alpha-2", 2), ("alpha-3.tmp", 9), ("beta-1", 3), ("beta-2", 4), ("gamma", 8)].map(|(path, seconds)| {
                SourceFile {
                    path: path.into(),
                    modified: Some(prost_types::Timestamp { seconds, nanos: 0 }),
                    ..Default::default()
                }
            });
        let choose = |include: &[&str], newest: bool| {
            let selection = Selection::new(&globs(include), &globs(&["*.tmp"]), newest).unwrap().unwrap();
            selection.choose(files.to_vec()).into_iter().map(|file| file.path).collect::<Vec<_>>()
        };
        assert_eq!(choose(&["alpha*", "beta*"], false), ["alpha-1", "alpha-2", "beta-1", "beta-2"]);
        assert_eq!(choose(&["alpha*", "beta*"], true), ["alpha-2", "beta-2"]);
        // A File Under Several Includes Counts Once for Each and Is Kept When It Is the Newest of Any
        assert_eq!(choose(&["alpha*", "*-2"], true), ["alpha-2", "beta-2"]);
        assert_eq!(choose(&["alpha*", "*-1"], true), ["alpha-2", "beta-1"]);
    }

    fn globs(globs: &[&str]) -> Vec<String> {
        globs.iter().map(|glob| glob.to_string()).collect()
    }
}
