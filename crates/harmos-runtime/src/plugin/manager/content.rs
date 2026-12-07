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
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;
// Third Party Imports
use sha2::{Digest, Sha256};
use tempfile::TempDir;
// Local Imports
use super::{
    Error, PluginManagerSettings,
    persistence::{Registry, SavedEntry, problem},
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

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Installation {
    directory: TempDir,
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
    pub async fn prepare(storage: &StorageManager, managed: &host::PluginManaged, settings: &PluginManagerSettings) -> Result<Self, Error> {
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
        let bundle = Bundle::inspect(&bytes, settings.bundle).map_err(|error| problem("Verify Plugin Bundle", error))?;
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
        fs::create_dir_all(&settings.directory).map_err(|error| problem("Create Plugin Directory", error))?;
        let directory = bundle.extract(&settings.directory).map_err(|error| problem("Install Verified Plugin Bundle", error))?;
        if let Some(launch) = &bundle.manifest().launch {
            Managed::launch(launch, directory.path()).map_err(|error| {
                Error::new("launch_program", error.to_string(), &format!("install {} at its declared location and retry", launch[0]))
            })?;
        }
        let parent = directory.path().file_name().and_then(|name| name.to_str()).expect("installation directory has a UTF-8 name");
        let executable = format!("{parent}/{executable}");
        Ok(Self { directory, executable, digest })
    }
    pub fn executable(&self) -> &str {
        &self.executable
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn commit(self) {
        let _ = self.directory.keep();
    }
}

impl Retired {
    pub fn restore(self) -> Result<(), Error> {
        fs::rename(&self.aside, &self.directory).map_err(|error| problem("Restore Plugin Installation", error))
    }

    /// Remove the Moved Installation; a Leftover Is Swept When the Manager Opens Again.
    pub fn purge(self) {
        if let Err(error) = fs::remove_dir_all(&self.aside) {
            tracing::warn!(
                target: "harmos::plugin",
                path = %self.aside.display(),
                %error,
                "plugin installation leftover stays until the manager opens again"
            );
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
    fs::rename(&directory, &aside).map_err(|error| {
        Error::new(
            "installation_in_use",
            format!("Remove Plugin `{name}` Installation {}: {error}", path.display()),
            "close every program using that folder, then retry; the plugin keeps its installation until then",
        )
    })?;
    Ok(Some(Retired { directory, aside }))
}

pub(super) fn remove(name: &str, executable: &str, settings: &PluginManagerSettings) -> Result<(), Error> {
    if let Some(retired) = retire(name, executable, settings)? {
        retired.purge();
    }
    Ok(())
}

/// Remove Installation Folders No Entry References: Ones Moved Aside and Ones an Interrupted Change Left.
pub(super) fn sweep(registry: &Registry, settings: &PluginManagerSettings) {
    let Ok(folders) = fs::read_dir(&settings.directory) else {
        return;
    };
    let referenced = registry.entries.values().filter_map(|saved| saved.executable.as_deref()?.split('/').next()).collect::<BTreeSet<_>>();
    for folder in folders.flatten() {
        let name = folder.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(bundle::STAGING_PREFIX) || referenced.contains(name.as_ref()) {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(folder.path()) {
            tracing::warn!(
                target: "harmos::plugin",
                path = %folder.path().display(),
                %error,
                "unreferenced plugin installation stays until the manager opens again"
            );
        }
    }
}

/* === Private Functions === */

/* === Tests === */
