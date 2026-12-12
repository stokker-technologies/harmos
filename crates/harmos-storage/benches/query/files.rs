/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

// Standard Library Imports
use std::fs::{File, OpenOptions};
use std::hint::black_box;
use std::io::Write;

// Third Party Imports
use gungraun::{library_benchmark, library_benchmark_group};
use tempfile::TempDir;
use tokio::runtime::{Builder, Runtime};

// Local Imports
use super::fixture::{self, Fixture};
use harmos_storage::{ByteRange, StorageManager};

/* === Public Functions === */

library_benchmark_group!(name = opened_files, benchmarks = [independent_100000_byte_ranges]);

/* === Private Functions === */

/// A Started Store And A 256 kB Source File, Written Outside The Measured Reads.
fn source() -> (Runtime, Fixture, TempDir, File) {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let fixture = runtime.block_on(Fixture::new(fixture::config()));
    let owner = tempfile::tempdir().unwrap();
    let mut source = OpenOptions::new().read(true).write(true).create_new(true).open(owner.path().join("source")).unwrap();
    let bytes = (0..256_000).map(|index| (index % 251) as u8).collect::<Vec<_>>();
    source.write_all(&bytes).unwrap();
    (runtime, fixture, owner, source)
}

#[library_benchmark]
#[bench::two_reads(setup = source, teardown = close)]
fn independent_100000_byte_ranges((runtime, fixture, owner, source): (Runtime, Fixture, TempDir, File)) -> (Runtime, Fixture, TempDir) {
    runtime.block_on(read_offsets(&fixture.storage, &source));
    (runtime, fixture, owner)
}

fn close((runtime, fixture, _owner): (Runtime, Fixture, TempDir)) {
    runtime.block_on(fixture.finish());
}

async fn read_offsets(storage: &StorageManager, source: &File) {
    let mut left = storage.read_opened_file(source.try_clone().unwrap(), ByteRange { offset: 0, limit: Some(100_000) }).await.unwrap();
    let mut right =
        storage.read_opened_file(source.try_clone().unwrap(), ByteRange { offset: 128_000, limit: Some(100_000) }).await.unwrap();
    loop {
        let (left, right) = tokio::join!(left.next(), right.next());
        let (left, right) = (left.unwrap(), right.unwrap());
        if left.is_none() && right.is_none() {
            break;
        }
        black_box((left, right));
    }
    black_box((left.completion().unwrap(), right.completion().unwrap()));
}
