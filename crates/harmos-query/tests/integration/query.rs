/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reproduce Small Capture Order Statistics

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use harmos_domain::Aggregate;
use harmos_domain::model::storage::query::scalar::Agg;
use harmos_domain::model::storage::query::scalar::ScalarValue;
use harmos_query::Accumulator;
use harmos_query::{Error, config::QueryAccumulatorSettings};

/* === Tests === */

#[test]
fn capture_statistics() {
    let settings = QueryAccumulatorSettings { memory_bytes: 4_000 };
    for n in [2, 3, 4, 11, 13, 45, 100, 101] {
        for (statistic, rank) in [(Aggregate::Median, 50), (Aggregate::Percentile(95), 95), (Aggregate::Percentile(99), 99)] {
            let mut memory = Accumulator::new(Agg::Of(statistic));
            let mut bounded = Accumulator::with_settings(Agg::Of(statistic), settings);
            for (capture, value) in (0..n).rev().enumerate() {
                let value = ScalarValue::Float(value as f64);
                memory.push(capture as u64, &value).unwrap();
                bounded.push(capture as u64, &value).unwrap();
            }
            let answer = memory.finish(&mut || Ok(())).unwrap();
            assert_eq!(bounded.finish(&mut || Ok(())).unwrap(), answer);
            let numerator = (n - 1) * rank;
            let interpolated = (numerator / 100) as f64 + (numerator % 100) as f64 / 100.0;
            assert_eq!(answer, ScalarValue::Float(interpolated));
            if n == 100 {
                let expected = match statistic {
                    Aggregate::Median => 49.5,
                    Aggregate::Percentile(95) => 94.05,
                    _ => 98.01,
                };
                assert_eq!(answer, ScalarValue::Float(expected));
            }
        }
    }
}

#[test]
fn cancellation_and_finiteness() {
    for memory_bytes in [0, 4_000] {
        for statistic in [Aggregate::Median, Aggregate::Percentile(95), Aggregate::Percentile(99)] {
            let filled = || {
                let mut accumulator = Accumulator::with_settings(Agg::Of(statistic), QueryAccumulatorSettings { memory_bytes });
                for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                    accumulator.push(0, &ScalarValue::Float(value)).unwrap();
                }
                for (capture, value) in
                    [ScalarValue::Null, ScalarValue::Missing, ScalarValue::Float(-f64::MAX), ScalarValue::Float(f64::MAX)]
                        .iter()
                        .enumerate()
                {
                    accumulator.push(capture as u64, value).unwrap();
                }
                accumulator
            };
            let (accumulator, branch) = (filled(), filled());
            let mut calls = 0;
            let result = accumulator.finish(&mut || {
                calls += 1;
                if calls == 2 { Err(Error::Closing { domain: "cancel order statistics" }) } else { Ok(()) }
            });
            assert!(matches!(result, Err(Error::Closing { domain: "cancel order statistics" })));
            let ScalarValue::Float(value) = branch.finish(&mut || Ok(())).unwrap() else { panic!("expected float") };
            assert!(value.is_finite());
            if statistic == Aggregate::Median {
                assert_eq!(value, 0.0);
            }
        }
    }
}
