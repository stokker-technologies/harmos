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
use std::future::Future;
use std::hint::black_box;
use std::io::Write;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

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
    runtime.block_on(idle_blocking_threads(2));
    (runtime, fixture, owner, source)
}

#[library_benchmark]
#[bench::two_reads(setup = source, teardown = close)]
fn independent_100000_byte_ranges((runtime, fixture, owner, source): (Runtime, Fixture, TempDir, File)) -> (Runtime, Fixture, TempDir) {
    let entered = runtime.enter();
    settle(read_offsets(&fixture.storage, &source));
    drop(entered);
    (runtime, fixture, owner)
}

/// Leaves Blocking Threads Idle Before The Measured Reads. A Read Finding No Idle Thread Spawns One On The Measured
/// Thread, And Whether The Previous Read's Thread Was Idle Again Yet Was A Race.
async fn idle_blocking_threads(count: usize) {
    let started = Arc::new(Barrier::new(count));
    let threads = (0..count)
        .map(|_| {
            let started = Arc::clone(&started);
            tokio::task::spawn_blocking(move || {
                started.wait();
            })
        })
        .collect::<Vec<_>>();
    for thread in threads {
        thread.await.unwrap();
    }
}

fn close((runtime, fixture, _owner): (Runtime, Fixture, TempDir)) {
    runtime.block_on(fixture.finish());
}

async fn read_offsets(storage: &StorageManager, source: &File) {
    let mut left = storage.read_opened_file(source.try_clone().unwrap(), ByteRange { offset: 0, limit: Some(100_000) }).await.unwrap();
    let mut right =
        storage.read_opened_file(source.try_clone().unwrap(), ByteRange { offset: 128_000, limit: Some(100_000) }).await.unwrap();
    // Alternate Pages One At A Time, So Each Wait Covers One Blocking Read.
    loop {
        let left = left.next().await.unwrap();
        let right = right.next().await.unwrap();
        if left.is_none() && right.is_none() {
            break;
        }
        black_box((left, right));
    }
    black_box((left.completion().unwrap(), right.completion().unwrap()));
}

/// Runs A Future On The Measured Thread, Parking It Until A Blocking Read Wakes It.
///
/// Each Page Is Read On Tokio's Blocking Pool. Under `block_on` The Measured Thread Either Found The Read Done Before
/// It Parked In The Runtime's Driver Or Parked And Was Woken, And The Two Paths Split Counts Into Modes About 2.5%
/// Apart. A Thread Park Costs The Same Either Way.
fn settle<F: Future>(future: F) -> F::Output {
    let signal = Arc::new(Signal {
        woken: AtomicBool::new(false),
        thread: thread::current(),
    });
    let waker = Waker::from(Arc::clone(&signal));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        while !signal.woken.swap(false, Ordering::Acquire) {
            thread::park();
        }
    }
}

struct Signal {
    woken: AtomicBool,
    thread: Thread,
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        self.thread.unpark();
    }
}
