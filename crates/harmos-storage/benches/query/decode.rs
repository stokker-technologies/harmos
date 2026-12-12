/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Benchmark Columnar and Reference Payload Decoding.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;

// Third Party Imports
use gungraun::{library_benchmark, library_benchmark_group};

// Local Imports
use harmos_query::PayloadDecoder;
use harmos_storage::Message;

/* === Constants === */

const CHUNK_ROWS: usize = 16_384;
const ROWS: u64 = 40_000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos_domain::Message, Clone, Debug, Default)]
struct Sample {
    x: f64,
    y: f64,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

library_benchmark_group!(name = payload_decode, benchmarks = [decode, reference]);

/* === Private Functions === */

/// Encoded Payloads In Read-Sized Chunks, Built Outside The Measured Decode.
fn payloads() -> (PayloadDecoder, Vec<Vec<u8>>) {
    let payloads = (0..ROWS)
        .map(|row| {
            Sample {
                x: row as f64,
                y: (row * 7919 % 65521) as f64,
            }
            .encode()
        })
        .collect();
    (PayloadDecoder::new::<Sample>(), payloads)
}

#[library_benchmark]
#[bench::columnar(setup = payloads)]
fn decode((decoder, payloads): (PayloadDecoder, Vec<Vec<u8>>)) {
    for chunk in payloads.chunks(CHUNK_ROWS) {
        let chunk = chunk.iter().map(Vec::as_slice).collect::<Vec<_>>();
        black_box(decoder.decode(&chunk).unwrap());
    }
}

#[library_benchmark]
#[bench::reference(setup = payloads)]
fn reference((decoder, payloads): (PayloadDecoder, Vec<Vec<u8>>)) {
    for chunk in payloads.chunks(CHUNK_ROWS) {
        let chunk = chunk.iter().map(Vec::as_slice).collect::<Vec<_>>();
        black_box(decoder.reference(&chunk).unwrap());
    }
}

/* === Tests === */
