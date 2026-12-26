/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A Caller Driving Transforms Directly Gets Query Errors, Never Panics

/* === Imports === */

// Standard Library Imports
use std::sync::Arc;

// Third Party Imports
use arrow_array::{Float64Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};

// Local Imports
use harmos_query::Error;
use harmos_query::transform::FieldPath;
use harmos_query::transform::FieldPathExecution;
use harmos_query::transform::downsample::{Algorithm, Downsample, DownsampleExecution};

/* === Tests === */

#[test]
fn direct_transforms_refuse_requests_outside_their_batch() {
    let schema = Arc::new(Schema::new(vec![Field::new("y", DataType::Float64, false)]));
    let batch = RecordBatch::try_new(schema, vec![Arc::new(Float64Array::from_iter_values((0..10).map(f64::from)))]).unwrap();

    // A Plot Asking LTTB for Fewer Than Three Points Learns the Bound.
    for max_rows in [0, 1, 2] {
        let lttb = Downsample {
            max_rows,
            algorithm: Algorithm::Lttb,
            value: Some(FieldPath::from("y")),
            axis: None,
        };
        assert!(matches!(lttb.apply(&batch, &mut || Ok(())), Err(Error::InvalidInput { .. })));
    }

    // Reading Past the Last Row Is Refused, Also on an Empty Batch.
    let y = FieldPath::from("y");
    assert!(y.value(&batch, 9).is_ok());
    assert!(matches!(y.value(&batch, 10), Err(Error::InvalidInput { .. })));
    assert!(matches!(y.value(&batch.slice(0, 0), 0), Err(Error::InvalidInput { .. })));
}
