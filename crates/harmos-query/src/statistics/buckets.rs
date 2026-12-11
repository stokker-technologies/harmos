/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Mergeable Ordered Points and Bounded Adaptive Envelopes

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::mem;

// Third Party Imports
use arrow_array::types::{Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, UInt8Type, UInt16Type, UInt32Type};
use arrow_array::{
    Array, ArrayRef, ArrowPrimitiveType, Int64Array, PrimitiveArray, RecordBatch, StructArray, TimestampNanosecondArray, UInt64Array,
};
use arrow_buffer::NullBuffer;

// Local Imports
use super::{Grid, Number, Summary, Totals};
use crate::Result;
use crate::transform::{FieldPathExecution, invalid};
use harmos_domain::MemorySize;
use harmos_domain::model::storage::StorageCursor;
use harmos_domain::model::storage::query::transform::FieldPath;
use harmos_domain::model::storage::query::transform::statistics::BucketSummary;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Point {
    pub time_ns: i64,
    pub position: u64,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OrderedSummary {
    pub(crate) moments: Summary,
    pub first: Point,
    pub last: Point,
    pub min: Point,
    pub max: Point,
}

/// A Field's Adaptive Time Buckets, Its Typed Totals and, When Planned, Its Value Histogram, at One Source Cut.
///
/// The `BucketSummary` Continuation Encodes It, So a Reader Extends a Saved Envelope With Only the Rows After Its Cut.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Buckets {
    plan: BucketSummary,
    pub(crate) width_ns: u128,
    pub(crate) buckets: BTreeMap<u64, OrderedSummary>,
    totals: Totals,
    grid: Option<Grid>,
    previous_cut: Option<StorageCursor>,
    last_position: Option<u64>,
}

/// One Batch's Numeric Value Column in Its Kind.
enum Column<'a> {
    Signed(std::borrow::Cow<'a, [i64]>),
    Unsigned(std::borrow::Cow<'a, [u64]>),
    Float(std::borrow::Cow<'a, [f64]>),
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl OrderedSummary {
    pub fn new(point: Point) -> Self {
        let mut moments = Summary::new();
        moments.push(point.value);
        Self {
            moments,
            first: point,
            last: point,
            min: point,
            max: point,
        }
    }

    pub fn count(&self) -> u64 {
        self.moments.count()
    }
    pub fn sum(&self) -> f64 {
        self.moments.sum()
    }
    pub fn mean(&self) -> Option<f64> {
        self.moments.mean()
    }
    pub fn std(&self) -> Option<f64> {
        self.moments.std()
    }
    pub fn rms(&self) -> Option<f64> {
        self.moments.rms()
    }

    /// Add One Point Without Building a Summary for It.
    pub fn push(&mut self, point: Point) {
        self.moments.push(point.value);
        let order = |point: &Point| (point.time_ns, point.position);
        if order(&point) < order(&self.first) {
            self.first = point;
        }
        if order(&point) > order(&self.last) {
            self.last = point;
        }
        if point.value.total_cmp(&self.min.value).then(order(&point).cmp(&order(&self.min))).is_lt() {
            self.min = point;
        }
        if point.value.total_cmp(&self.max.value).reverse().then(order(&point).cmp(&order(&self.max))).is_lt() {
            self.max = point;
        }
    }

    pub fn merge(&mut self, other: &Self) {
        self.moments.merge(&other.moments);
        if (other.first.time_ns, other.first.position) < (self.first.time_ns, self.first.position) {
            self.first = other.first;
        }
        if (other.last.time_ns, other.last.position) > (self.last.time_ns, self.last.position) {
            self.last = other.last;
        }
        let lower = other
            .min
            .value
            .total_cmp(&self.min.value)
            .then((other.min.time_ns, other.min.position).cmp(&(self.min.time_ns, self.min.position)));
        let higher = other
            .max
            .value
            .total_cmp(&self.max.value)
            .reverse()
            .then((other.max.time_ns, other.max.position).cmp(&(self.max.time_ns, self.max.position)));
        if lower.is_lt() {
            self.min = other.min;
        }
        if higher.is_lt() {
            self.max = other.max;
        }
    }
}

impl Buckets {
    pub fn new(plan: &BucketSummary, check: &mut impl FnMut() -> Result<()>) -> Result<Self> {
        check()?;
        let owned = BucketSummary {
            time: plan.time.clone(),
            position: plan.position.clone(),
            value: plan.value.clone(),
            width_ns: plan.width_ns,
            max_buckets: plan.max_buckets,
            histogram: plan.histogram,
            source_cut: plan.source_cut.clone(),
            prior: None,
        };
        let Some(prior) = &plan.prior else {
            return Ok(Self {
                width_ns: u128::from(plan.width_ns.get()),
                grid: plan.histogram.map(|resolution| Grid::new(resolution.get())),
                plan: owned,
                buckets: BTreeMap::new(),
                totals: Totals::default(),
                previous_cut: None,
                last_position: None,
            });
        };
        let maximum = plan
            .max_buckets
            .get()
            .saturating_add(plan.histogram.map_or(0, |resolution| resolution.get() / 64))
            .checked_mul(1024)
            .and_then(|size| size.checked_add(owned.memory_size()))
            .ok_or_else(|| invalid("reduce the bucket bound"))?;
        if prior.len() > maximum {
            return Err(invalid("supply a continuation within the bucket bound"));
        }
        let mut state: Self = postcard::from_bytes(prior).map_err(|_| invalid("supply an intact bucket continuation"))?;
        let compatible = state.plan.time == plan.time
            && state.plan.position == plan.position
            && state.plan.value == plan.value
            && state.plan.width_ns == plan.width_ns
            && state.plan.max_buckets >= plan.max_buckets
            && state.plan.histogram == plan.histogram
            && state.plan.source_cut.history == plan.source_cut.history
            && state.plan.source_cut.sequence <= plan.source_cut.sequence;
        let base = u128::from(plan.width_ns.get());
        let ratio = state.width_ns.checked_div(base).unwrap_or(0);
        let width_valid =
            state.width_ns >= base && state.width_ns.is_multiple_of(base) && ratio.is_power_of_two() && state.width_ns < (1_u128 << 65);
        if !compatible || !width_valid || state.buckets.len() > state.plan.max_buckets.get() {
            return Err(invalid("continue with the same fields, width, bucket bound, histogram and source history at a nondecreasing cut"));
        }
        let mut count = 0_u64;
        for (ordinal, summary) in &state.buckets {
            check()?;
            count = count.checked_add(summary.moments.count()).ok_or_else(|| invalid("supply an intact bucket continuation count"))?;
            if !summary.moments.is_valid()
                || count > state.plan.source_cut.sequence
                || summary.moments.min() != Some(summary.min.value)
                || summary.moments.max() != Some(summary.max.value)
                || (summary.first.time_ns, summary.first.position) > (summary.last.time_ns, summary.last.position)
                || [summary.first, summary.last, summary.min, summary.max].iter().any(|point| {
                    !point.value.is_finite()
                        || point.position == 0
                        || point.position > state.plan.source_cut.sequence
                        || ordinal_of(point.time_ns, state.width_ns) != *ordinal
                })
            {
                return Err(invalid("supply an intact bucket continuation with valid source points"));
            }
        }
        let grid_valid = match (&state.grid, plan.histogram) {
            (Some(grid), Some(resolution)) => grid.resolution() == resolution.get().max(2) && grid.count() == count && grid.is_valid(),
            (None, None) => true,
            _ => false,
        };
        if !grid_valid || state.totals.count() != count || !state.totals.is_valid() {
            return Err(invalid("supply an intact bucket continuation with matching totals and histogram"));
        }
        state.previous_cut = Some(mem::replace(&mut state.plan, owned).source_cut);
        state.last_position = None;
        state.compact(check)?;
        Ok(state)
    }

    /// Decode a Continuation Without Extending It, for Reading the Envelope It Holds.
    pub fn decode(continuation: &[u8]) -> Result<Self> {
        let state: Self = postcard::from_bytes(continuation).map_err(|_| invalid("supply an intact bucket continuation"))?;
        let mut plan = state.plan.clone();
        plan.prior = Some(continuation.to_vec());
        Self::new(&plan, &mut || Ok(()))
    }

    /// The Source Cut a Continuation Covers.
    pub fn source_cut(&self) -> &StorageCursor {
        &self.plan.source_cut
    }
    pub fn width_ns(&self) -> u128 {
        self.width_ns
    }
    pub fn buckets(&self) -> impl ExactSizeIterator<Item = &OrderedSummary> {
        self.buckets.values()
    }
    pub fn totals(&self) -> &Totals {
        &self.totals
    }
    pub fn grid(&self) -> Option<&Grid> {
        self.grid.as_ref()
    }

    /// Double the Bucket Width Until at Most `maximum` Buckets Remain.
    pub fn fit(&mut self, maximum: usize, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        while self.buckets.len() > maximum.max(1) {
            self.double(check)?;
        }
        Ok(())
    }

    pub fn push(&mut self, point: Point, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        self.push_value(point.time_ns, point.position, Number::Float(point.value), check)
    }

    /// Add One Row; Its Source Position Must Follow Every Earlier Row's and the Prior Cut.
    pub fn push_value(&mut self, time_ns: i64, position: u64, value: Number, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        check()?;
        self.order(position)?;
        self.add(time_ns, position, value, check)
    }

    /// Add a Batch's Rows Through the Plan's Time, Position and Value Fields; Null Values Are Missing Measurements.
    pub fn extend(&mut self, batch: &RecordBatch, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        check()?;
        let time = self.plan.time.array(batch)?;
        let times = if let Some(times) = time.as_any().downcast_ref::<Int64Array>() {
            times.values().as_ref()
        } else if let Some(times) = time.as_any().downcast_ref::<TimestampNanosecondArray>() {
            times.values().as_ref()
        } else {
            return Err(invalid("select Int64 or nanosecond timestamp time"));
        };
        let positions = self.plan.position.array(batch)?;
        let positions = positions.as_any().downcast_ref::<UInt64Array>().ok_or_else(|| invalid("select UInt64 source positions"))?;
        if time.null_count() > 0 || positions.null_count() > 0 {
            return Err(invalid("supply non-null sample times and source positions"));
        }
        let positions = positions.values().as_ref();
        let (array, nulls) = folded(&self.plan.value, batch)?;
        let valid = |row: usize| nulls.as_ref().is_none_or(|nulls| nulls.is_valid(row));
        let column = Column::of(array.as_ref())?;
        for row in 0..batch.num_rows() {
            if row % 1024 == 0 {
                check()?;
            }
            self.order(positions[row])?;
            if !valid(row) {
                continue;
            }
            let value = match &column {
                Column::Signed(values) => Number::Signed(values[row]),
                Column::Unsigned(values) => Number::Unsigned(values[row]),
                Column::Float(values) => Number::Float(values[row]),
            };
            self.add(times[row], positions[row], value, check)?;
        }
        Ok(())
    }

    pub fn merge(&mut self, other: Self, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        check()?;
        if self.plan.time != other.plan.time
            || self.plan.value != other.plan.value
            || self.plan.position != other.plan.position
            || self.plan.width_ns != other.plan.width_ns
            || self.plan.max_buckets != other.plan.max_buckets
            || self.plan.histogram != other.plan.histogram
            || self.plan.source_cut.history != other.plan.source_cut.history
        {
            return Err(invalid("merge only summaries with the same fields, width, bound, histogram and history"));
        }
        let width = self.width_ns.max(other.width_ns);
        while self.width_ns < width {
            self.double(check)?;
        }
        let ratio = width / other.width_ns;
        for (ordinal, summary) in other.buckets {
            check()?;
            let ordinal = (u128::from(ordinal) / ratio) as u64;
            self.buckets.entry(ordinal).and_modify(|bucket| bucket.merge(&summary)).or_insert(summary);
        }
        self.totals.merge(&other.totals);
        if let (Some(grid), Some(other)) = (&mut self.grid, &other.grid) {
            grid.merge(other);
        }
        self.plan.source_cut.sequence = self.plan.source_cut.sequence.max(other.plan.source_cut.sequence);
        self.last_position = self.last_position.max(other.last_position);
        self.compact(check)
    }

    /// Raise the Source Cut New Rows May Reach; a Continuation Taken Afterwards Covers Through It.
    pub fn advance(&mut self, sequence: u64) -> Result<()> {
        if sequence < self.plan.source_cut.sequence {
            return Err(invalid("advance the bucket source cut monotonically"));
        }
        self.plan.source_cut.sequence = sequence;
        Ok(())
    }

    pub fn continuation(&self) -> Result<Vec<u8>> {
        postcard::to_allocvec(self).map_err(|_| invalid("reduce the bucket bound to encode the continuation"))
    }

    fn order(&mut self, position: u64) -> Result<()> {
        if position == 0
            || position > self.plan.source_cut.sequence
            || self.previous_cut.as_ref().is_some_and(|cut| position <= cut.sequence)
            || self.last_position.is_some_and(|last| position <= last)
        {
            return Err(invalid(
                "supply new rows in strictly increasing source position order after the prior cut and at or before the source cut",
            ));
        }
        self.last_position = Some(position);
        Ok(())
    }

    fn add(&mut self, time_ns: i64, position: u64, value: Number, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        let number = value.float();
        if !number.is_finite() {
            return Ok(());
        }
        self.totals.push(position, value);
        if let Some(grid) = &mut self.grid {
            grid.push(number);
        }
        let point = Point { time_ns, position, value: number };
        let ordinal = ordinal_of(time_ns, self.width_ns);
        match self.buckets.get_mut(&ordinal) {
            Some(bucket) => bucket.push(point),
            None => {
                self.buckets.insert(ordinal, OrderedSummary::new(point));
                self.compact(check)?;
            }
        }
        Ok(())
    }

    fn compact(&mut self, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        while self.buckets.len() > self.plan.max_buckets.get() {
            self.double(check)?;
        }
        Ok(())
    }

    fn double(&mut self, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        check()?;
        self.width_ns *= 2;
        let mut merged: BTreeMap<u64, OrderedSummary> = BTreeMap::new();
        for (ordinal, summary) in mem::take(&mut self.buckets) {
            check()?;
            merged.entry(ordinal / 2).and_modify(|bucket| bucket.merge(&summary)).or_insert(summary);
        }
        self.buckets = merged;
        Ok(())
    }
}

impl<'a> Column<'a> {
    fn of(array: &'a dyn Array) -> Result<Self> {
        fn widened<T: ArrowPrimitiveType, U>(array: &dyn Array, map: impl Fn(T::Native) -> U) -> Option<Vec<U>> {
            array.as_any().downcast_ref::<PrimitiveArray<T>>().map(|array| array.values().iter().map(|value| map(*value)).collect())
        }
        let any = array.as_any();
        if let Some(array) = any.downcast_ref::<Int64Array>() {
            return Ok(Self::Signed(array.values().as_ref().into()));
        }
        if let Some(array) = any.downcast_ref::<UInt64Array>() {
            return Ok(Self::Unsigned(array.values().as_ref().into()));
        }
        if let Some(array) = any.downcast_ref::<PrimitiveArray<Float64Type>>() {
            return Ok(Self::Float(array.values().as_ref().into()));
        }
        let signed = widened::<Int8Type, _>(array, i64::from)
            .or_else(|| widened::<Int16Type, _>(array, i64::from))
            .or_else(|| widened::<Int32Type, _>(array, i64::from));
        if let Some(values) = signed {
            return Ok(Self::Signed(values.into()));
        }
        let unsigned = widened::<UInt8Type, _>(array, u64::from)
            .or_else(|| widened::<UInt16Type, _>(array, u64::from))
            .or_else(|| widened::<UInt32Type, _>(array, u64::from));
        if let Some(values) = unsigned {
            return Ok(Self::Unsigned(values.into()));
        }
        widened::<Float32Type, _>(array, f64::from)
            .map(|values| Self::Float(values.into()))
            .ok_or_else(|| invalid("select a numeric value field"))
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// A Field's Array With the Validity of Every Enclosing Structure Folded In.
fn folded<'a>(field: &FieldPath, batch: &'a RecordBatch) -> Result<(&'a ArrayRef, Option<NullBuffer>)> {
    let mut names = field.fields.iter();
    let first = names.next().ok_or_else(|| invalid("supply a nonempty query field path"))?;
    let mut array = batch.column_by_name(first).ok_or_else(|| invalid("select a field present in the query schema"))?;
    let mut nulls = array.logical_nulls();
    for name in names {
        let structure =
            array.as_any().downcast_ref::<StructArray>().ok_or_else(|| invalid("traverse only struct fields in a query path"))?;
        array = structure.column_by_name(name).ok_or_else(|| invalid("select a child present in the query schema"))?;
        nulls = NullBuffer::union(nulls.as_ref(), array.logical_nulls().as_ref());
    }
    Ok((array, nulls))
}

fn ordinal_of(time_ns: i64, width_ns: u128) -> u64 {
    ((i128::from(time_ns) - i128::from(i64::MIN)) as u128 / width_ns) as u64
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Buckets, Number, OrderedSummary, Point};
    use harmos_domain::Identifier;
    use harmos_domain::model::storage::query::transform::statistics::BucketSummary;
    use harmos_domain::model::storage::{StorageCursor, StoreHistory};
    use std::num::{NonZeroU64, NonZeroUsize};

    fn plan(bound: usize) -> BucketSummary {
        BucketSummary {
            time: "t".into(),
            position: "p".into(),
            value: "v".into(),
            width_ns: NonZeroU64::new(1).unwrap(),
            max_buckets: NonZeroUsize::new(bound).unwrap(),
            histogram: Some(NonZeroUsize::new(16).unwrap()),
            source_cut: StorageCursor {
                history: StoreHistory {
                    store: Identifier::new("statistics").unwrap(),
                    epoch: Identifier::new("merge").unwrap(),
                },
                sequence: 60,
            },
            prior: None,
        }
    }

    fn compare(left: &Buckets, right: &Buckets) {
        assert_eq!(left.width_ns, right.width_ns);
        let (a, b) = (left.totals(), right.totals());
        assert_eq!(
            (a.count(), a.min(), a.max(), a.first(), a.last(), a.sum()),
            (b.count(), b.min(), b.max(), b.first(), b.last(), b.sum())
        );
        assert_eq!(left.grid().unwrap().count(), a.count());
        assert_eq!(left.grid().unwrap().bins(5), right.grid().unwrap().bins(5));
        assert_eq!(left.buckets.keys().collect::<Vec<_>>(), right.buckets.keys().collect::<Vec<_>>());
        for (left, right) in left.buckets.values().zip(right.buckets.values()) {
            assert_eq!((left.first, left.last, left.min, left.max), (right.first, right.last, right.min, right.max));
            assert_eq!(left.moments.count(), right.moments.count());
            assert_eq!(left.moments.sum(), right.moments.sum());
            assert_eq!(left.moments.squares(), right.moments.squares());
            for (left, right) in [
                (left.moments.mean(), right.moments.mean()),
                (left.moments.rms(), right.moments.rms()),
                (left.moments.std(), right.moments.std()),
            ] {
                assert!((left.unwrap() - right.unwrap()).abs() < 1e-11);
            }
        }
    }

    #[test]
    fn bounded_summaries_merge_associatively_with_ordered_points() {
        for bound in [1, 2, 7, 100] {
            let plan = plan(bound);
            let mut whole = Buckets::new(&plan, &mut || Ok(())).unwrap();
            let mut parts = (0..3).map(|_| Buckets::new(&plan, &mut || Ok(())).unwrap()).collect::<Vec<_>>();
            for index in 0..60 {
                let point = Point {
                    time_ns: (index * 37) % 101 - 50,
                    position: index as u64 + 1,
                    value: ((index * 7) % 19) as f64 - 9.0,
                };
                whole.push(point, &mut || Ok(())).unwrap();
                parts[index as usize / 20].push(point, &mut || Ok(())).unwrap();
                assert!(whole.buckets.len() <= bound);
            }
            let mut left = parts[0].clone();
            left.merge(parts[1].clone(), &mut || Ok(())).unwrap();
            left.merge(parts[2].clone(), &mut || Ok(())).unwrap();
            let mut right = parts[1].clone();
            right.merge(parts[2].clone(), &mut || Ok(())).unwrap();
            let mut grouped = parts[0].clone();
            grouped.merge(right, &mut || Ok(())).unwrap();
            compare(&left, &whole);
            compare(&grouped, &whole);
            let mut reverse = parts[2].clone();
            reverse.merge(parts[0].clone(), &mut || Ok(())).unwrap();
            reverse.merge(parts[1].clone(), &mut || Ok(())).unwrap();
            compare(&reverse, &whole);
        }
    }

    #[test]
    fn bucket_width_covers_both_timestamp_extremes_at_a_single_bucket_bound() {
        let mut summary = Buckets::new(&plan(1), &mut || Ok(())).unwrap();
        for (position, time_ns) in [i64::MIN, i64::MAX].into_iter().enumerate() {
            summary
                .push(
                    Point {
                        time_ns,
                        position: position as u64 + 1,
                        value: position as f64,
                    },
                    &mut || Ok(()),
                )
                .unwrap();
        }
        assert_eq!(summary.buckets.len(), 1);
        let bucket = summary.buckets.values().next().unwrap();
        assert_eq!(bucket.first.time_ns, i64::MIN);
        assert_eq!(bucket.last.time_ns, i64::MAX);
        assert_eq!(bucket.moments.count(), 2);
    }

    #[test]
    fn ordered_summary_preserves_points_moments_and_extrema_ties() {
        let points = [(9, 1, 5.0), (3, 2, -2.0), (6, 3, 8.0), (9, 4, 5.0), (1, 5, -2.0)].map(|(time_ns, position, value)| Point {
            time_ns,
            position,
            value,
        });
        let mut summary = OrderedSummary::new(points[0]);
        for point in &points[1..] {
            summary.merge(&OrderedSummary::new(*point));
        }
        assert_eq!(summary.first, points[4]);
        assert_eq!(summary.last, points[3]);
        assert_eq!(summary.min, points[4]);
        assert_eq!(summary.max, points[2]);
        assert_eq!(summary.moments.count(), 5);
        assert_eq!(summary.moments.sum(), 14.0);
        assert_eq!(summary.moments.squares(), 122.0);
        for (actual, expected) in
            [(summary.moments.mean(), 2.8), (summary.moments.rms(), 24.4_f64.sqrt()), (summary.moments.std(), 16.56_f64.sqrt())]
        {
            assert!((actual.unwrap() - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn continuation_refuses_changed_contracts_and_invalid_positions() {
        let mut original = Buckets::new(&plan(2), &mut || Ok(())).unwrap();
        original.push(Point { time_ns: 0, position: 10, value: 2.0 }, &mut || Ok(())).unwrap();
        let bytes = original.continuation().unwrap();
        let mut continuation = plan(2);
        continuation.prior = Some(bytes.clone());
        assert!(Buckets::new(&continuation, &mut || Ok(())).is_ok());
        let mut smaller = continuation.clone();
        smaller.max_buckets = NonZeroUsize::new(1).unwrap();
        assert!(Buckets::new(&smaller, &mut || Ok(())).is_ok());
        for change in 0..4 {
            let mut changed = continuation.clone();
            match change {
                0 => changed.max_buckets = NonZeroUsize::new(3).unwrap(),
                1 => changed.width_ns = NonZeroU64::new(2).unwrap(),
                2 => changed.source_cut.sequence -= 1,
                _ => changed.source_cut.history.epoch = Identifier::new("other").unwrap(),
            }
            assert!(Buckets::new(&changed, &mut || Ok(())).is_err());
        }
        continuation.prior = Some(bytes[..bytes.len() / 2].to_vec());
        assert!(Buckets::new(&continuation, &mut || Ok(())).is_err());
        assert!(original.push(Point { time_ns: 0, position: 10, value: 3.0 }, &mut || Ok(())).is_err());
        assert!(original.push(Point { time_ns: 0, position: 61, value: 3.0 }, &mut || Ok(())).is_err());
    }

    #[test]
    fn continuation_coarsens_and_round_trips_with_further_points() {
        for (large, small) in [(4, 2), (8, 1)] {
            let points = (1..=60)
                .map(|position| Point {
                    time_ns: position as i64 / 2,
                    position,
                    value: (position % 5) as f64 - 2.0,
                })
                .collect::<Vec<_>>();
            let mut larger = plan(large);
            larger.source_cut.sequence = 30;
            let mut smaller = plan(small);
            smaller.source_cut.sequence = 30;
            let mut original = Buckets::new(&larger, &mut || Ok(())).unwrap();
            let mut direct = Buckets::new(&smaller, &mut || Ok(())).unwrap();
            for point in &points[..30] {
                original.push(*point, &mut || Ok(())).unwrap();
                direct.push(*point, &mut || Ok(())).unwrap();
            }
            smaller.prior = Some(original.continuation().unwrap());
            let coarsened = Buckets::new(&smaller, &mut || Ok(())).unwrap();
            compare(&coarsened, &direct);
            smaller.prior = Some(coarsened.continuation().unwrap());
            let round_trip = Buckets::new(&smaller, &mut || Ok(())).unwrap();
            compare(&round_trip, &direct);
            smaller.source_cut.sequence = 60;
            smaller.prior = Some(round_trip.continuation().unwrap());
            let mut resumed = Buckets::new(&smaller, &mut || Ok(())).unwrap();
            direct.plan.source_cut.sequence = 60;
            for point in &points[30..] {
                resumed.push(*point, &mut || Ok(())).unwrap();
                direct.push(*point, &mut || Ok(())).unwrap();
            }
            compare(&resumed, &direct);
        }
    }

    #[test]
    fn batches_extend_like_rows_skipping_values_under_null_structures() {
        use arrow_array::{ArrayRef, Int32Array, Int64Array, RecordBatch, StructArray, UInt64Array};
        use arrow_buffer::NullBuffer;
        use arrow_schema::{DataType, Field};
        use std::sync::Arc;
        let values = Int32Array::from(vec![Some(4), None, Some(-9), Some(7), Some(2)]);
        let structure = StructArray::new(
            vec![Field::new("x", DataType::Int32, true)].into(),
            vec![Arc::new(values) as ArrayRef],
            Some(NullBuffer::from(vec![true, true, true, false, true])),
        );
        let batch = RecordBatch::try_from_iter(vec![
            ("t", Arc::new(Int64Array::from(vec![5, 1, 3, 2, 9])) as ArrayRef),
            ("p", Arc::new(UInt64Array::from(vec![11, 12, 13, 14, 15])) as ArrayRef),
            ("v", Arc::new(structure) as ArrayRef),
        ])
        .unwrap();
        let mut plan = plan(4);
        plan.value = "v.x".into();
        let mut batched = Buckets::new(&plan, &mut || Ok(())).unwrap();
        batched.extend(&batch, &mut || Ok(())).unwrap();
        let mut rows = Buckets::new(&plan, &mut || Ok(())).unwrap();
        for (time_ns, position, value) in [(5, 11, 4), (3, 13, -9), (9, 15, 2)] {
            rows.push_value(time_ns, position, Number::Signed(value), &mut || Ok(())).unwrap();
        }
        compare(&batched, &rows);
        assert_eq!(batched.totals().sum(), Some(crate::scalar::ScalarValue::Signed(-3)));
        assert!(batched.extend(&batch, &mut || Ok(())).is_err(), "Rows Must Follow the Last Position");
        let mut advanced = Buckets::new(&plan, &mut || Ok(())).unwrap();
        advanced.advance(70).unwrap();
        assert!(advanced.advance(69).is_err());
        let bytes = batched.continuation().unwrap();
        assert_eq!(Buckets::decode(&bytes).unwrap().totals().count(), 3);
    }
}
