/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Count The Instructions Of The Storage Transform Kernels.

/* === Modules === */

#[allow(dead_code, reason = "Only the waveform generator is used by the transform kernels.")]
#[path = "../../../harmos-storage/tests/support/waveforms.rs"]
mod waveforms;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::sync::Arc;

// Third Party Imports
use arrow_array::{ArrayRef, Float64Array, RecordBatch, UInt32Array, UInt64Array};
use arrow_schema::{DataType, Field, Schema};
use gungraun::{library_benchmark, library_benchmark_group, main};
use harmos_query::transform::aggregate::{Aggregate, Measure};
use harmos_query::transform::downsample::{Algorithm, Downsample};
use harmos_query::transform::histogram::Histogram;
use harmos_query::transform::project::Projection;
use harmos_query::transform::{Transform, TransformExecution};

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/// The Waveform Input And One Transform, Checked Independently Outside The Measured Kernel.
fn setup(name: &str, periods: usize) -> (RecordBatch, Transform) {
    let samples = waveforms::samples(periods);
    let schema = Arc::new(Schema::new(vec![Field::new("phase", DataType::UInt32, false), Field::new("value", DataType::Float64, false)]));
    let columns: Vec<ArrayRef> = vec![
        Arc::new(UInt32Array::from(samples.iter().map(|sample| sample.phase).collect::<Vec<_>>())),
        Arc::new(Float64Array::from(samples.iter().map(|sample| sample.value).collect::<Vec<_>>())),
    ];
    let input = RecordBatch::try_new(schema, columns).unwrap();
    let transform = match name {
        "rms" => Transform::Aggregate(Aggregate {
            groups: vec![Projection {
                field: "phase".into(),
                name: "phase".into(),
            }],
            measures: vec![Measure {
                field: "value".into(),
                statistic: harmos_runtime::Aggregate::Rms,
                name: "rms".into(),
            }],
        }),
        "histogram" => Transform::Histogram(Histogram {
            field: "value".into(),
            edges: vec![-12.0, -6.0, 0.0, 6.0, 12.0],
        }),
        _ => Transform::Downsample(Downsample {
            max_rows: 128,
            algorithm: Algorithm::Extrema,
            axis: None,
            value: Some("value".into()),
        }),
    };
    let result = transform.apply(&input, &mut || Ok(())).unwrap();
    match name {
        "rms" => {
            let values = result.column_by_name("rms").unwrap().as_any().downcast_ref::<Float64Array>().unwrap();
            assert_eq!(values.len(), 3);
            for value in values.values() {
                assert!((value - waveforms::AMPLITUDE / 2.0_f64.sqrt()).abs() < 1e-12);
            }
        }
        "histogram" => {
            let counts = result.column_by_name("count").unwrap().as_any().downcast_ref::<UInt64Array>().unwrap();
            assert_eq!(counts.values().iter().sum::<u64>(), samples.len() as u64);
        }
        _ => assert!(result.num_rows() <= 128),
    }
    (input, transform)
}

#[library_benchmark]
#[bench::rms_1_period(setup = setup, args = ("rms", 1))]
#[bench::rms_6_periods(setup = setup, args = ("rms", 6))]
#[bench::histogram_1_period(setup = setup, args = ("histogram", 1))]
#[bench::histogram_6_periods(setup = setup, args = ("histogram", 6))]
#[bench::downsample_1_period(setup = setup, args = ("downsample", 1))]
#[bench::downsample_6_periods(setup = setup, args = ("downsample", 6))]
fn transform((input, transform): (RecordBatch, Transform)) -> RecordBatch {
    black_box(transform.apply(black_box(&input), &mut || Ok(())).unwrap())
}

library_benchmark_group!(name = storage, benchmarks = [transform]);

main!(library_benchmark_groups = storage);

/* === Tests === */
