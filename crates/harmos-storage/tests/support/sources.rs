/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// One Source Journey Every Transport Passes: Selection, Ranges and Changes.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};

// Third Party Imports
use harmos_storage::sources::{Change, Source, SourceFile, Sources};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// `root` Reaches `directory` Through the Transport Under Test.
pub async fn story(sources: &Sources, plugin: &str, root: Source, directory: &Path) {
    // Lay Out Files With Distinct Modification Times
    fs::create_dir_all(directory.join("nested")).unwrap();
    write(directory, "a.log", b"abcdef", 2020);
    write(directory, "b.log", b"second", 2021);
    write(directory, "nested/c.log", b"third", 2022);
    write(directory, "notes.txt", b"notes", 2023);
    write(directory, "draft.txt", b"draft", 2019);

    // Globs Select Within or Below the Top Level, and Newest Keeps the Newest File of Each Include
    let list = async |source: Source| sources.list(plugin, &source).await.unwrap().into_iter().map(|file| file.path).collect::<Vec<_>>();
    let globs = |globs: &[&str]| globs.iter().map(|glob| glob.to_string()).collect::<Vec<_>>();
    let select = |include: &[&str], exclude: &[&str], newest: bool| Source {
        include: globs(include),
        exclude: globs(exclude),
        newest,
        ..root.clone()
    };
    assert_eq!(list(select(&["*.log"], &[], false)).await, ["a.log", "b.log"]);
    assert_eq!(list(select(&["**/*.log"], &[], false)).await, ["a.log", "b.log", "nested/c.log"]);
    assert_eq!(list(select(&["*.log"], &[], true)).await, ["b.log"]);
    assert_eq!(list(select(&["**/*.log"], &[], true)).await, ["nested/c.log"]);
    assert_eq!(list(select(&["*.log", "*.txt"], &[], true)).await, ["b.log", "notes.txt"]);
    assert!(list(select(&["*.csv"], &[], false)).await.is_empty());

    // Excludes Win Over Includes, Apply Before Newest and Are Never Read; Without an Include They Are Refused
    let logs = select(&["**/*.log"], &["nested/**"], false);
    assert_eq!(list(logs.clone()).await, ["a.log", "b.log"]);
    assert_eq!(list(select(&["**/*.log"], &["nested/**"], true)).await, ["b.log"]);
    let excluded = SourceFile {
        path: "nested/c.log".into(),
        ..Default::default()
    };
    assert!(sources.read(plugin, &logs, &excluded, 0, 1).await.is_err());
    let refused = sources.list(plugin, &select(&[], &["*.log"], false)).await.unwrap_err();
    assert!(format!("{refused:?}").contains("Add an Include Glob"), "{refused:?}");

    // A Range Read Stops at the End of the File
    let source = select(&["a.log"], &[], false);
    let file = sources.list(plugin, &source).await.unwrap().remove(0);
    assert_eq!(file.size, 6);
    assert_eq!(&sources.read(plugin, &source, &file, 1, 3).await.unwrap()[..], b"bcd");
    assert_eq!(&sources.read(plugin, &source, &file, 4, 10).await.unwrap()[..], b"ef");

    // Following Delivers Bounded New Bytes as of Each Poll's Listing, Then Restarts After Truncation and Replacement;
    // a File Gone Since Its Last Listing Reports Vanished
    let path = directory.join("a.log");
    let mut cursor = None;
    let mut follow = async |expected: &[u8], change: Option<Change>| {
        let listed = sources.list(plugin, &source).await.unwrap().pop().unwrap_or_else(|| file.clone());
        let chunk = sources.read_since(plugin, &source, &listed, cursor.as_ref(), 4).await.unwrap();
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

/* === Private Functions === */

fn write(directory: &Path, path: &str, bytes: &[u8], year: u64) {
    let path = directory.join(path);
    fs::write(&path, bytes).unwrap();
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs((year - 1970) * 365 * 86_400);
    fs::File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
}

fn append(path: &Path, bytes: &[u8]) {
    fs::File::options().append(true).open(path).unwrap().write_all(bytes).unwrap();
}

/* === Tests === */
