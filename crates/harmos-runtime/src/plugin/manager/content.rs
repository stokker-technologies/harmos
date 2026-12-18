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
use std::io::Read;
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
use harmos_protocol::host;
use harmos_storage::{FileReference, StorageManager};

/* === Constants === */

/// An Installation Moved Aside Keeps Its Name With This Suffix Until It Is Removed.
const ASIDE: &str = ".deleted";
/// Retries Span About Two Seconds Before a Locked Installation Counts as In Use.
const RENAME_ATTEMPTS: usize = 8;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Installation {
    /// The Folder This Installation Unpacked, Removed Unless Committed; `None` When It Reuses an Earlier One.
    directory: Option<PathBuf>,
    executable: String,
    digest: [u8; 32],
}

/// An Installation Moved Aside: No Entry Reaches It, and It Can Still Be Restored.
pub(super) struct Retired {
    directory: PathBuf,
    aside: PathBuf,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Installation {
    /// Read an Uploaded Bundle, Verify It Against Its Declared Digest and Unpack It.
    pub async fn upload(
        name: &str, storage: &StorageManager, managed: &host::PluginManaged, settings: &PluginManagerSettings,
    ) -> Result<Self, Error> {
        let reference: FileReference = managed
            .content
            .clone()
            .ok_or_else(|| Error::new("content_required", "Create Managed Plugin", "supply an immutable content reference"))?
            .try_into()
            .map_err(|error| problem("Read Plugin Bundle", error))?;
        if reference.length > settings.bundle.archive_bytes as u64 {
            return Err(Error::new("bundle_capacity", "Read Plugin Bundle", "supply a bundle within the configured archive capacity"));
        }
        let read = storage.open_content(&reference, None, None).await.map_err(|error| problem("Read Plugin Bundle", error))?;
        let mut bytes = Vec::new();
        while (bytes.len() as u64) < reference.length {
            let range = read
                .get_bytes(bytes.len() as u64, storage.settings().response.batch_bytes)
                .await
                .map_err(|error| problem("Read Plugin Bundle", error))?;
            if range.data.is_empty() || range.data.len() > settings.bundle.archive_bytes.saturating_sub(bytes.len()) {
                return Err(Error::new("bundle_capacity", "Read Plugin Bundle", "read bounded nonempty content ranges"));
            }
            bytes.extend_from_slice(&range.data);
        }
        let sha256 = Sha256::digest(&bytes);
        if bytes.len() as u64 != reference.length || sha256.as_slice() != reference.sha256 {
            return Err(Error::new("content_digest", "Read Plugin Bundle", "restore the immutable content and its digest"));
        }
        if sha256.as_slice() != managed.sha256 {
            return Err(Error::new(
                "bundle_digest",
                "Create Managed Plugin: Bundle Digest Differs",
                "upload the original bundle and supply its SHA-256 digest",
            ));
        }
        Self::unpack(name, &bytes, &sha256.into(), settings)
    }

    /// Verify a Bundle and Unpack It Into a Fresh Installation Folder Named by the Archive's SHA-256, Which the Caller Computed.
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
        // One Folder per Entry and Bundle Digest: an Unchanged Bundle Reuses Its Earlier Unpacked Copy.
        let installed = &settings.directory;
        let parent = format!("{name}-{}", sha256[..8].iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        let path = installed.join(&parent);
        let directory = if path.join("manifest.json").is_file() {
            None
        } else {
            fs::create_dir_all(installed).map_err(|error| problem("Create Plugin Directory", error))?;
            let staged = bundle.extract(installed).map_err(|error| problem("Install Verified Plugin Bundle", error))?;
            let _ = fs::remove_dir_all(&path);
            fs::rename(staged.path(), &path).map_err(|error| problem("Install Verified Plugin Bundle", error))?;
            let _ = staged.keep();
            Some(path.clone())
        };
        let installation = Self {
            directory,
            executable: format!("{parent}/{executable}"),
            digest,
        };
        if let Some(launch) = &bundle.manifest().launch {
            Managed::launch(launch, &path).map_err(|error| {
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
    /// Keep the Unpacked Folder; Dropping an Uncommitted Fresh Installation Removes It.
    pub fn commit(mut self) {
        self.directory = None;
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        if let Some(directory) = self.directory.take() {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

impl Retired {
    pub fn restore(self) -> Result<(), Error> {
        fs::rename(&self.aside, &self.directory).map_err(|error| problem("Restore Plugin Installation", error))
    }

    pub fn purge(self) {
        purge(&self.aside);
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

/// Move an Installation Aside in One Step, So It Is Either Whole or Unreachable; a Missing One Is Already Gone.
pub(super) fn retire(name: &str, executable: &str, settings: &PluginManagerSettings) -> Result<Option<Retired>, Error> {
    bundle::validate_path(executable).map_err(|error| problem("Delete Plugin Installation", error))?;
    let parent = executable.split('/').next().expect("installation path has a parent");
    let path = settings.directory.join(parent);
    if !path.try_exists().map_err(|error| problem("Resolve Plugin Installation", error))? {
        return Ok(None);
    }
    let root = settings.directory.canonicalize().map_err(|error| problem("Resolve Plugin Directory", error))?;
    let directory = path.canonicalize().map_err(|error| problem("Resolve Plugin Installation", error))?;
    if directory.parent() != Some(root.as_path()) {
        return Err(Error::new(
            "installation_path",
            "Delete Plugin Installation",
            "restore an installation directly beneath the manager directory",
        ));
    }
    let aside = root.join(format!("{parent}{ASIDE}"));
    rename_settled(&directory, &aside).map_err(|error| {
        Error::new(
            "installation_in_use",
            format!("Remove Plugin `{name}` Installation {}: {error}", path.display()),
            "close every program using that folder, then retry; the plugin keeps its installation until then",
        )
    })?;
    Ok(Some(Retired { directory, aside }))
}

/// Rename a Folder, Waiting Out the Brief Locks Windows Scanners and Indexers Hold on Files a Process Just Released.
fn rename_settled(from: &Path, to: &Path) -> std::io::Result<()> {
    // ERROR_ACCESS_DENIED and ERROR_SHARING_VIOLATION; Elsewhere a Refused Rename Is Final.
    const TRANSIENT: [i32; 2] = [5, 32];
    let mut delay = std::time::Duration::from_millis(25);
    for _ in 0..RENAME_ATTEMPTS {
        match fs::rename(from, to) {
            Err(error) if cfg!(windows) && error.raw_os_error().is_some_and(|code| TRANSIENT.contains(&code)) => {
                std::thread::sleep(delay);
                delay = (delay * 2).min(std::time::Duration::from_millis(400));
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}

pub(super) fn remove(name: &str, executable: &str, settings: &PluginManagerSettings) -> Result<(), Error> {
    if let Some(retired) = retire(name, executable, settings)? {
        retired.purge();
    }
    Ok(())
}

/// Remove the Installations Earlier Deletes Moved Aside but Could Not Remove.
pub(super) fn sweep(settings: &PluginManagerSettings) {
    let Ok(folders) = fs::read_dir(&settings.directory) else {
        return;
    };
    for folder in folders.flatten().filter(|folder| folder.file_name().to_string_lossy().ends_with(ASIDE)) {
        purge(&folder.path());
    }
}

/* === Private Functions === */

/// Remove a Moved Installation; a Leftover Is Swept When the Manager Opens Again.
fn purge(aside: &Path) {
    if let Err(error) = fs::remove_dir_all(aside) {
        tracing::warn!(target: "harmos::plugin", path = %aside.display(), %error, "plugin installation leftover stays until the manager opens again");
    }
}

/* === Tests === */
