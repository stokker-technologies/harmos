/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Two Independent Byte-Range Reads Of One Opened Local File.
//
// Each Read Batch Runs On The Blocking Pool, So How Often The Caller Wakes Depends On Thread
// Timing; The Case Is Timed Here Rather Than Gated On Exact Instruction Counts.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs::{File, OpenOptions};
use std::hint::black_box;
use std::io::Write;
use std::time::Instant;

// Third Party Imports

// Local Imports
use harmos_storage::bench_support::report;
use harmos_storage::*;

/* === Constants === */

const REPETITIONS: usize = 50;

const SOURCE_BYTES: usize = 256_000;

const RANGE_BYTES: u64 = 100_000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Time Two Concurrent 100 kB Range Reads Of A 256 kB File, Written Before The Measured Reads.
pub fn run(runtime: &tokio::runtime::Runtime) {
    runtime.block_on(async {
        let storage = super::start(StorageBackends::in_memory(ObjectCatalog::default(), execution::Execution::default()).unwrap()).await;
        let owner = tempfile::tempdir().unwrap();
        let mut source = OpenOptions::new().read(true).write(true).create_new(true).open(owner.path().join("source")).unwrap();
        let bytes = (0..SOURCE_BYTES).map(|index| (index % 251) as u8).collect::<Vec<_>>();
        source.write_all(&bytes).unwrap();
        let mut samples = Vec::with_capacity(REPETITIONS);
        for _ in 0..REPETITIONS {
            let started = Instant::now();
            read_ranges(&storage, &source).await;
            samples.push(started.elapsed().as_secs_f64() * 1e3);
        }
        report::samples("files.opened.two_100000_byte_ranges", "time", "ms", &samples);
        storage.close().await.unwrap();
    });
}

/* === Private Functions === */

async fn read_ranges(storage: &StorageManager, source: &File) {
    let mut left = storage.read_opened_file(source.try_clone().unwrap(), ByteRange { offset: 0, limit: Some(RANGE_BYTES) }).await.unwrap();
    let mut right = storage
        .read_opened_file(
            source.try_clone().unwrap(),
            ByteRange {
                offset: 128_000,
                limit: Some(RANGE_BYTES),
            },
        )
        .await
        .unwrap();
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

/* === Tests === */
