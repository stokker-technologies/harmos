/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Host, FTP and SSH Sources Select Files, Read Ranges and Follow Appends, Truncation and Replacement.

/* === Modules === */

#[cfg(feature = "ftp")]
mod ftp_server;
#[cfg(feature = "ssh")]
mod ssh_server;
#[path = "../support/sources.rs"]
mod story;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::sync::Arc;

// Third Party Imports

// Local Imports
use super::manager::fixture::{Fixture, config};
use harmos_storage::StorageFuture;
use harmos_storage::sources::{Credential, Credentials, FilesListRequest, PluginFiles, Source, SourceFile, Sources, Trust};
use story::story;

/* === Constants === */

const PLUGIN: &str = "reader";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Secrets;

struct NoPlugins;

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Credentials for Secrets {
    fn resolve<'a>(&'a self, plugin: &'a str, secret: &'a str) -> StorageFuture<'a, Credential> {
        Box::pin(async move {
            assert_eq!((plugin, secret), (PLUGIN, "lab"));
            Ok(Credential::Password("secret".into()))
        })
    }
}

impl PluginFiles for NoPlugins {
    fn list<'a>(&'a self, _: &'a str, _: FilesListRequest) -> StorageFuture<'a, Vec<SourceFile>> {
        unreachable!("transport stories never reach a plugin")
    }

    fn read<'a>(&'a self, _: &'a str, _: &'a str, _: u64, _: u64) -> StorageFuture<'a, Vec<u8>> {
        unreachable!("transport stories never reach a plugin")
    }
}

/* === Public Functions === */

/* === Private Functions === */

async fn sources(trust: Trust) -> (Fixture, Sources) {
    let fixture = Fixture::new(config()).await;
    let sources = Sources::new(fixture.storage.clone(), Arc::new(Secrets), Arc::new(NoPlugins), trust);
    (fixture, sources)
}

/* === Tests === */

#[tokio::test]
async fn host_sources_select_read_and_follow_local_files() {
    let directory = tempfile::tempdir().unwrap();
    let (_fixture, sources) = sources(Trust::default()).await;
    story(&sources, PLUGIN, Source::host(directory.path().to_str().unwrap()), directory.path()).await;
}

#[cfg(feature = "ftp")]
#[tokio::test]
async fn ftp_sources_select_read_and_follow_served_files() {
    let directory = tempfile::tempdir().unwrap();
    let logs = directory.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let (address, connections) = ftp_server::start_counted(directory.path()).await;
    let (_fixture, sources) = sources(Trust::default()).await;
    story(
        &sources,
        PLUGIN,
        Source {
            secret: "lab".into(),
            ..Source::ftp(format!("ftp://reader@{address}/logs"))
        },
        &logs,
    )
    .await;
    // Every Call, Partial Reads Included, Shares One Logged-In Session With the Small Device Server.
    assert_eq!(connections.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[cfg(feature = "ftp")]
#[tokio::test]
async fn ftp_sources_list_servers_without_mlsd() {
    let directory = tempfile::tempdir().unwrap();
    let logs = directory.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let address = ftp_server::start_without_machine_listings(directory.path()).await;
    let (_fixture, sources) = sources(Trust::default()).await;
    story(
        &sources,
        PLUGIN,
        Source {
            secret: "lab".into(),
            ..Source::ftp(format!("ftp://reader@{address}/logs"))
        },
        &logs,
    )
    .await;
}

#[cfg(feature = "ssh")]
#[tokio::test]
async fn ssh_sources_select_read_and_follow_served_files() {
    let directory = tempfile::tempdir().unwrap();
    let logs = directory.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let server = ssh_server::start(directory.path()).await;
    let (_fixture, sources) = sources(Trust {
        known_hosts: Some(server.known_hosts.clone()),
        ..Trust::default()
    })
    .await;
    story(
        &sources,
        PLUGIN,
        Source {
            secret: "lab".into(),
            ..Source::ssh(format!("reader@{}", server.address), "/logs")
        },
        &logs,
    )
    .await;

    // An Unrecorded Host Key Is Refused With the Action That Trusts It
    let (_fixture, untrusted) = self::sources(Trust {
        known_hosts: Some(directory.path().join("absent_known_hosts")),
        ..Trust::default()
    })
    .await;
    let error = untrusted
        .list(
            PLUGIN,
            &Source {
                include: vec!["*.log".into()],
                ..Source::ssh(format!("reader@{}", server.address), "/logs")
            },
        )
        .await
        .unwrap_err();
    assert!(format!("{error:?}").contains("ssh-keyscan"), "{error:?}");
}

#[cfg(not(feature = "ssh"))]
#[tokio::test]
async fn ssh_sources_need_a_host_built_with_ssh() {
    let (_fixture, sources) = sources(Trust::default()).await;
    let error = sources
        .list(
            PLUGIN,
            &Source {
                include: vec!["*.log".into()],
                ..Source::ssh("reader@lab", "/logs")
            },
        )
        .await
        .unwrap_err();
    assert!(format!("{error:?}").contains("Build the Host With the `ssh` Feature"), "{error:?}");
}
