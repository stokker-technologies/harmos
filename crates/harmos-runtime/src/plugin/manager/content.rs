/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Verified Published Plugin Content

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
// Third Party Imports
use sha2::{Digest, Sha256};
// Local Imports
use super::{
    Error, PluginManagerSettings,
    persistence::{SavedEntry, problem},
};
use crate::{
    bundle::{self, Bundle, Facility, Manifest},
    plugin::grpc::Managed,
};

/* === Constants === */

/// The Folder of an Installation Is Unusable While a File With Its Name and This Suffix Exists Beside It.
///
/// The marker is written before a folder is unpacked or removed. It needs no access to the folder itself, so a program
/// that still holds one of its files cannot prevent it.
const MARKER: &str = ".deleted";
/// How Many Folders One Bundle May Occupy While Earlier Copies Wait for Their Removal.
const COPIES: u32 = 64;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Installation {
    folder: PathBuf,
    /// Whether This Installation Unpacked Its Folder and Removes It Unless Committed.
    fresh: bool,
    executable: String,
    digest: [u8; 32],
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Installation {
    /// Verify a Bundle and Unpack It Into an Installation Folder Named by the Archive's SHA-256, Which the Caller Computed.
    pub fn unpack(name: &str, bytes: &[u8], sha256: &[u8; 32], settings: &PluginManagerSettings) -> Result<Self, Error> {
        let bundle = Bundle::inspect(bytes, settings.bundle).map_err(|error| problem("Verify Plugin Bundle", error))?;
        let (executable, digest) = if bundle.manifest().launch.is_some() {
            // The Reserved Manifest Is the Verified Entry Point for Command Bundles.
            let manifest = serde_json::to_vec(bundle.manifest()).map_err(|error| problem("Encode Installed Manifest", error))?;
            ("manifest.json".to_owned(), Sha256::digest(manifest).into())
        } else {
            let mut executables = bundle.manifest().files.iter().filter(|file| {
                file.executable
                    .as_ref()
                    .is_some_and(|executable| executable.facility == Facility::Sidecar && executable.target == settings.target)
            });
            let executable = executables
                .next()
                .ok_or_else(|| {
                    Error::new(
                        "executable_missing",
                        "Create Managed Plugin: Native Executable Is Missing",
                        "include one executable for the configured native target",
                    )
                })?
                .path
                .clone();
            if executables.next().is_some() || bundle.file(&executable).is_none_or(|bytes| bytes.is_empty()) {
                return Err(Error::new(
                    "executable_invalid",
                    "Create Managed Plugin: Native Executable Is Invalid",
                    "include exactly one nonempty executable for the native target",
                ));
            }
            let digest = Sha256::digest(bundle.file(&executable).expect("verified executable exists")).into();
            (executable, digest)
        };
        // An Unchanged Bundle Reuses Its Earlier Unpacked Copy.
        let installed = &settings.directory;
        let base = format!("{name}-{}", sha256[..8].iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        let (parent, fresh) = match existing(installed, &base) {
            Some(parent) => (parent, false),
            None => (place(&bundle, installed, &base)?, true),
        };
        let installation = Self {
            folder: installed.join(&parent),
            fresh,
            executable: format!("{parent}/{executable}"),
            digest,
        };
        if let Some(launch) = &bundle.manifest().launch {
            Managed::launch(launch, &installation.folder).map_err(|error| {
                Error::new("launch_program", error.to_string(), &format!("install {} at its declared location and retry", launch[0]))
            })?;
        }
        Ok(installation)
    }
    pub fn executable(&self) -> &str {
        &self.executable
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    /// Whether the Folder Can Still Be Used; a Delete May Have Removed It Since.
    pub fn is_complete(&self) -> bool {
        complete(&self.folder)
    }
    /// Keep the Unpacked Folder; Dropping an Uncommitted Fresh Installation Removes It.
    pub fn commit(mut self) {
        self.fresh = false;
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        if self.fresh
            && let Err(error) = discard(&self.folder)
        {
            tracing::warn!(target: "harmos::plugin", path = %self.folder.display(), %error, "unused plugin installation stays until the manager opens again");
        }
    }
}

/* === Public Functions === */

pub(super) fn version(saved: &SavedEntry, settings: &PluginManagerSettings) -> Result<String, Error> {
    let executable = saved
        .executable
        .as_ref()
        .ok_or_else(|| Error::new("executable_missing", "Read Managed Plugin Version", "recreate the entry from a verified bundle"))?;
    bundle::validate_path(executable).map_err(|error| problem("Verify Installed Executable Path", error))?;
    let parent = executable.split('/').next().expect("installation path has a parent");
    let path = settings.directory.join(parent).join("manifest.json");
    let file = File::open(path).map_err(|error| problem("Read Installed Manifest", error))?;
    let mut bytes = Vec::new();
    file.take((settings.bundle.manifest_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| problem("Read Installed Manifest", error))?;
    if bytes.len() > settings.bundle.manifest_bytes {
        return Err(Error::new(
            "manifest_capacity",
            "Read Installed Manifest",
            "reinstall a bundle within the configured manifest capacity",
        ));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|error| problem("Read Installed Manifest", error))?;
    Ok(manifest.identity.version.to_string())
}

/// The Folder of an Installed Executable, Directly Beneath the Manager Directory.
pub(super) fn folder(executable: &str, settings: &PluginManagerSettings) -> Result<PathBuf, Error> {
    bundle::validate_path(executable).map_err(|error| problem("Delete Plugin Installation", error))?;
    let parent = executable.split('/').next().expect("installation path has a parent");
    Ok(settings.directory.join(parent))
}

/// Make a Folder Unusable, Then Remove It; After a Failure It Stays Unusable and `remove` Can Be Repeated.
pub(super) fn discard(folder: &Path) -> io::Result<()> {
    if matches!(folder.try_exists(), Ok(false)) {
        return Ok(());
    }
    // Without Its Marker a Partly Removed Folder Could Be Taken for a Whole One, So It Is Left as It Is.
    if let Err(error) = File::create(marker(folder)) {
        tracing::warn!(target: "harmos::plugin", path = %folder.display(), %error, "plugin installation could not be marked for removal; it stays");
        return Ok(());
    }
    remove(folder)
}

/// Remove an Unusable Folder, Then Its Marker.
pub(super) fn remove(folder: &Path) -> io::Result<()> {
    let absent = |error: io::Error| if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) };
    fs::remove_dir_all(folder).or_else(absent)?;
    fs::remove_file(marker(folder)).or_else(absent)
}

/// Folders an Earlier Manager Did Not Finish Unpacking or Removing.
pub(super) fn leftovers(settings: &PluginManagerSettings) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(&settings.directory) else {
        return vec![];
    };
    let leftover = |entry: fs::DirEntry| {
        let name = entry.file_name().into_string().ok()?;
        let folder = name.strip_suffix(MARKER).filter(|folder| !folder.is_empty())?;
        // Releases up to 0.1.46 Renamed the Folder Itself Instead of Writing a Marker.
        let renamed = entry.file_type().ok()?.is_dir();
        Some(settings.directory.join(if renamed { &name } else { folder }))
    };
    entries.flatten().filter_map(leftover).collect()
}

/* === Private Functions === */

fn marker(folder: &Path) -> PathBuf {
    let mut path = folder.as_os_str().to_owned();
    path.push(MARKER);
    path.into()
}

fn complete(folder: &Path) -> bool {
    folder.join("manifest.json").is_file() && matches!(marker(folder).try_exists(), Ok(false))
}

/// The Name of a Usable Folder That Already Holds This Bundle: `base`, or a Numbered Copy.
fn existing(installed: &Path, base: &str) -> Option<String> {
    let names = fs::read_dir(installed).ok()?.flatten().filter_map(|entry| entry.file_name().into_string().ok());
    let copy = |name: &str| match name.strip_prefix(base) {
        Some("") => true,
        Some(rest) => rest.strip_prefix('.').is_some_and(|number| number.parse::<u32>().is_ok()),
        None => false,
    };
    names.into_iter().find(|name| copy(name) && complete(&installed.join(name)))
}

/// Unpack a Bundle Into the First Free Folder: `base`, or a Numbered Copy While Earlier Ones Wait for Their Removal.
///
/// Files are written in place rather than renamed into it, since Windows refuses to rename a folder while a scanner reads
/// one of its files.
fn place(bundle: &Bundle, installed: &Path, base: &str) -> Result<String, Error> {
    let failed = |error: &dyn std::fmt::Display| problem("Install Verified Plugin Bundle", error);
    // Windows Also Denies Access to a Name Whose Removal Is Still Settling.
    let taken = |error: &io::Error| matches!(error.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied);
    fs::create_dir_all(installed).map_err(|error| problem("Create Plugin Directory", error))?;
    let mut refused = io::Error::from(io::ErrorKind::AlreadyExists);
    for number in 0..COPIES {
        let name = if number == 0 { base.to_owned() } else { format!("{base}.{number}") };
        let folder = installed.join(&name);
        if folder.symlink_metadata().is_ok() {
            continue;
        }
        match File::create_new(marker(&folder)) {
            Ok(_) => {}
            Err(error) if taken(&error) => {
                refused = error;
                continue;
            }
            Err(error) => return Err(failed(&error)),
        }
        if let Err(error) = create(&folder) {
            let _ = fs::remove_file(marker(&folder));
            if taken(&error) {
                refused = error;
                continue;
            }
            return Err(failed(&error));
        }
        let unpacked = bundle.write(&folder).map_err(|error| failed(&error));
        let unpacked = unpacked.and_then(|()| fs::remove_file(marker(&folder)).map_err(|error| failed(&error)));
        if let Err(error) = unpacked {
            // A Folder That Cannot Be Removed Now Keeps Its Marker for the Next Open.
            let _ = remove(&folder);
            return Err(error);
        }
        return Ok(name);
    }
    Err(failed(&refused))
}

/// Create One Folder Only This User Can Read.
fn create(folder: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/* === Tests === */
