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

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

// Third Party Imports

// Local Imports
use super::manager::fixture::{Fixture, config};
use harmos_storage::StorageFuture;
use harmos_storage::sources::{Change, Credential, Credentials, PluginFiles, Source, SourceFile, Sources};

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
    fn list<'a>(&'a self, _: &'a str, _: &'a str, _: &'a [String]) -> StorageFuture<'a, Vec<SourceFile>> {
        unreachable!("transport stories never reach a plugin")
    }

    fn read<'a>(&'a self, _: &'a str, _: &'a str, _: u64, _: u64) -> StorageFuture<'a, Vec<u8>> {
        unreachable!("transport stories never reach a plugin")
    }
}

/* === Public Functions === */

/* === Private Functions === */

async fn sources() -> (Fixture, Sources) {
    let fixture = Fixture::new(config()).await;
    let sources = Sources::new(fixture.storage.clone(), Arc::new(Secrets), Arc::new(NoPlugins));
    (fixture, sources)
}

fn write(directory: &Path, path: &str, bytes: &[u8], year: u64) {
    let path = directory.join(path);
    fs::write(&path, bytes).unwrap();
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs((year - 1970) * 365 * 86_400);
    fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
}

fn append(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    fs::File::options().append(true).open(path).unwrap().write_all(bytes).unwrap();
}

/// One Journey Every Transport Passes; `root` Reaches `directory` Through the Transport.
async fn story(sources: &Sources, root: Source, directory: &Path) {
    // Lay Out Files With Distinct Modification Times
    fs::create_dir_all(directory.join("nested")).unwrap();
    write(directory, "a.log", b"abcdef", 2020);
    write(directory, "b.log", b"second", 2021);
    write(directory, "nested/c.log", b"third", 2022);
    write(directory, "notes.txt", b"notes", 2023);

    // Globs Select Within or Below the Top Level, and Newest Keeps One File
    let list = async |source: Source| sources.list(PLUGIN, &source).await.unwrap().into_iter().map(|file| file.path).collect::<Vec<_>>();
    assert_eq!(list(root.clone().glob("*.log")).await, ["a.log", "b.log"]);
    assert_eq!(list(root.clone().glob("**/*.log")).await, ["a.log", "b.log", "nested/c.log"]);
    assert_eq!(list(root.clone().glob("*.log").newest()).await, ["b.log"]);
    assert_eq!(list(root.clone().glob("**/*.log").newest()).await, ["nested/c.log"]);
    assert!(list(root.clone().glob("*.csv")).await.is_empty());

    // A Range Read Stops at the End of the File
    let source = root.clone().glob("a.log");
    let file = sources.list(PLUGIN, &source).await.unwrap().remove(0);
    assert_eq!(file.size, 6);
    assert_eq!(&sources.read(PLUGIN, &source, &file, 1, 3).await.unwrap()[..], b"bcd");
    assert_eq!(&sources.read(PLUGIN, &source, &file, 4, 10).await.unwrap()[..], b"ef");

    // Following Delivers Bounded New Bytes, Then Restarts After Truncation and Replacement
    let path = directory.join("a.log");
    let mut cursor = None;
    let mut follow = async |expected: &[u8], change: Option<Change>| {
        let chunk = sources.read_since(PLUGIN, &source, &file, cursor.as_ref(), 4).await.unwrap();
        assert_eq!((&chunk.data[..], chunk.change), (expected, change));
        cursor = Some(chunk.cursor);
    };
    follow(b"abcd", None).await;
    follow(b"ef", None).await;
    append(&path, b"gh");
    follow(b"gh", None).await;
    fs::File::options().write(true).open(&path).unwrap().set_len(0).unwrap();
    follow(b"", Some(Change::Truncated)).await;
    append(&path, b"xy");
    follow(b"xy", None).await;
    fs::write(directory.join("a.next"), b"replacement").unwrap();
    fs::rename(directory.join("a.next"), &path).unwrap();
    follow(b"repl", Some(Change::Replaced)).await;
    follow(b"acem", None).await;
    fs::remove_file(&path).unwrap();
    follow(b"", Some(Change::Vanished)).await;
}

/* === Tests === */

#[tokio::test]
async fn host_sources_select_read_and_follow_local_files() {
    let directory = tempfile::tempdir().unwrap();
    let (_fixture, sources) = sources().await;
    story(&sources, Source::host(directory.path().to_str().unwrap()), directory.path()).await;
}

#[cfg(feature = "ftp")]
#[tokio::test]
async fn ftp_sources_select_read_and_follow_served_files() {
    let directory = tempfile::tempdir().unwrap();
    let logs = directory.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let address = ftp_server::start(directory.path()).await;
    let (_fixture, sources) = sources().await;
    story(&sources, Source::ftp(format!("ftp://reader@{address}/logs")).secret("lab"), &logs).await;
}

#[cfg(feature = "ssh")]
#[tokio::test]
async fn ssh_sources_select_read_and_follow_served_files() {
    let directory = tempfile::tempdir().unwrap();
    let logs = directory.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let server = ssh_server::start(directory.path()).await;
    let (_fixture, sources) = sources().await;
    let sources = sources.known_hosts(&server.known_hosts);
    story(&sources, Source::ssh(format!("reader@{}", server.address), "/logs").secret("lab"), &logs).await;

    // An Unrecorded Host Key Is Refused With the Action That Trusts It
    let (_fixture, untrusted) = self::sources().await;
    let untrusted = untrusted.known_hosts(directory.path().join("absent_known_hosts"));
    let error = untrusted.list(PLUGIN, &Source::ssh(format!("reader@{}", server.address), "/logs").glob("*.log")).await.unwrap_err();
    assert!(format!("{error:?}").contains("ssh-keyscan"), "{error:?}");
}
