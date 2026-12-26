/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Published benchmark rows. System benches print one `BENCH {json}` line per row, and the
//! repository's bench runner collects them into `benchmarks.json`. Case names are shared by
//! every adapter, so results of the same workload line up across repositories. When
//! `BENCH_OUTPUT` names a file, each row is also appended to it as one JSON line.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io::Write;
use std::sync::OnceLock;

// Third Party Imports

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Name the storage adapter every following row was measured with, once per process.
pub fn adapter(name: &'static str) {
    assert_eq!(*ADAPTER.get_or_init(|| name), name, "a bench process measures one adapter");
}

/// One measured value.
pub fn row(case: &str, metric: &str, unit: &str, value: f64) {
    emit(case, metric, unit, value, None);
}

/// The median of repeated samples, with their range.
pub fn samples(case: &str, metric: &str, unit: &str, values: &[f64]) {
    assert!(!values.is_empty(), "{case} {metric}: no samples");
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    let median = if sorted.len().is_multiple_of(2) { (sorted[middle - 1] + sorted[middle]) / 2.0 } else { sorted[middle] };
    emit(case, metric, unit, median, Some((sorted[0], sorted[sorted.len() - 1], sorted.len())));
}

/* === Private Functions === */

static ADAPTER: OnceLock<&'static str> = OnceLock::new();

fn emit(case: &str, metric: &str, unit: &str, value: f64, spread: Option<(f64, f64, usize)>) {
    assert!(value.is_finite() && value >= 0.0, "{case} {metric}: invalid measurement {value}");
    let mut row = serde_json::json!({
        "adapter": ADAPTER.get().copied().unwrap_or("memory"),
        "case": case,
        "metric": metric,
        "unit": unit,
        "value": value,
    });
    if let Some((low, high, count)) = spread {
        row["low"] = low.into();
        row["high"] = high.into();
        row["samples"] = count.into();
    }
    println!("BENCH {row}");
    if let Some(path) = std::env::var_os("BENCH_OUTPUT") {
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        writeln!(file, "{row}").unwrap();
    }
}

/* === Tests === */
