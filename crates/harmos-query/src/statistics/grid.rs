/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Mergeable Adaptive Value Histograms on Power-of-Two Bins

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::VecDeque;

// Third Party Imports

// Local Imports

/* === Constants === */

/// The Widest Bin Index a Histogram Keeps; Narrower Bins Would Not Be Representable.
const KEY_BITS: i32 = 100;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Exact Counts of Finite Values on Bins of Width 2^exponent, at Most `resolution` Bins From the Lowest to the Highest.
///
/// Bins Only Widen, by Powers of Two, as the Extremes Spread, So Pushing Values in Any Order or Merging Grids Keeps
/// Every Count Within One Fine Bin of Where the Value Lies.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Grid {
    resolution: usize,
    count: u64,
    low: f64,
    high: f64,
    exponent: i32,
    /// The Bin Index of `counts[0]`.
    origin: i128,
    /// Empty While Every Value Equals `low`; Grows at Either End as the Extremes Widen.
    counts: VecDeque<u64>,
}

/// One Histogram Bin's Bounds and Count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridBin {
    pub lower: f64,
    pub upper: f64,
    pub count: u64,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Grid {
    pub fn new(resolution: usize) -> Self {
        Self {
            // Bins Align to Zero, So Values of Both Signs Need Two.
            resolution: resolution.max(2),
            count: 0,
            low: 0.0,
            high: 0.0,
            exponent: 0,
            origin: 0,
            counts: VecDeque::new(),
        }
    }

    pub fn resolution(&self) -> usize {
        self.resolution
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    /// The Width of One Fine Bin, Which Bounds the Error of Every Bin Edge and Percentile.
    pub fn fine_width(&self) -> f64 {
        2f64.powi(self.exponent)
    }

    /// Count One Finite Value; Nonfinite Values Are Missing Measurements.
    pub fn push(&mut self, value: f64) {
        self.push_count(value, 1);
    }

    /// Count `count` Copies of One Finite Value.
    pub fn push_count(&mut self, value: f64, count: u64) {
        if !value.is_finite() || count == 0 {
            return;
        }
        if self.count == 0 {
            (self.count, self.low, self.high) = (count, value, value);
            return;
        }
        if self.counts.is_empty() {
            if value == self.low {
                self.count += count;
                return;
            }
            self.spread(value);
        } else {
            self.widen(value);
        }
        self.counts[(key(value, self.exponent) - self.origin) as usize] += count;
        self.count += count;
    }

    /// Add Every Count of Another Grid of the Same Resolution.
    pub fn merge(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            let resolution = self.resolution;
            *self = other.clone();
            self.resolution = resolution;
            self.fit();
            return;
        }
        if other.counts.is_empty() {
            self.push_count(other.low, other.count);
            return;
        }
        if self.counts.is_empty() {
            let (low, count) = (self.low, self.count);
            let resolution = self.resolution;
            *self = other.clone();
            self.resolution = resolution;
            self.fit();
            self.push_count(low, count);
            return;
        }
        self.widen(other.low);
        self.widen(other.high);
        if other.exponent > self.exponent {
            self.coarsen(other.exponent);
        }
        let shift = (self.exponent - other.exponent) as u32;
        for (offset, count) in other.counts.iter().enumerate().filter(|(_, count)| **count > 0) {
            let index = rekey(other.origin + offset as i128, shift) - self.origin;
            self.counts[index as usize] += count;
        }
        self.count += other.count;
    }

    /// A Percentile Located Exactly to One Fine Bin and Interpolated Within It, So Its Error Stays Below One Bin's
    /// Width However Many Values the Grid Holds.
    pub fn percentile(&self, percentile: u8) -> Option<f64> {
        if self.count == 0 {
            return None;
        }
        if self.counts.is_empty() {
            return Some(self.low);
        }
        let rank = f64::from(percentile.min(100)) / 100.0 * (self.count - 1) as f64;
        let fine = self.fine_width();
        let mut before = 0u64;
        for (offset, count) in self.counts.iter().enumerate().filter(|(_, count)| **count > 0) {
            if (before + count) as f64 > rank {
                let start = (self.origin + offset as i128) as f64 * fine;
                let (lower, upper) = (start.max(self.low), (start + fine).min(self.high));
                let within = ((rank - before as f64 + 0.5) / *count as f64).clamp(0.0, 1.0);
                return Some(lower + (upper - lower) * within);
            }
            before += count;
        }
        Some(self.high)
    }

    /// Counts in `bins` Equal Bins From the Lowest to the Highest Value. A Value Lands in Its Own Bin, or the One Below
    /// When It Lies Within One Fine Width Above an Edge, So Integers Spanning at Most the Resolution Land Exactly.
    pub fn bins(&self, bins: usize) -> Vec<GridBin> {
        if self.count == 0 || bins == 0 {
            return Vec::new();
        }
        let width = if self.counts.is_empty() { 1.0 } else { (self.high - self.low) / bins as f64 };
        let mut output = (0..bins)
            .map(|index| GridBin {
                lower: self.low + index as f64 * width,
                upper: if index + 1 == bins && !self.counts.is_empty() { self.high } else { self.low + (index + 1) as f64 * width },
                count: 0,
            })
            .collect::<Vec<_>>();
        if self.counts.is_empty() {
            output[0].count = self.count;
            return output;
        }
        let fine = self.fine_width();
        for (offset, count) in self.counts.iter().enumerate().filter(|(_, count)| **count > 0) {
            let lower = ((self.origin + offset as i128) as f64 * fine).max(self.low);
            output[(((lower - self.low) / width) as usize).min(bins - 1)].count += count;
        }
        output
    }

    /// Whether a Decoded Grid Keeps Its Invariants.
    pub(crate) fn is_valid(&self) -> bool {
        let finite = self.low.is_finite() && self.high.is_finite() && self.low <= self.high;
        if self.count == 0 {
            return self.counts.is_empty();
        }
        if self.counts.is_empty() {
            return finite && self.low == self.high;
        }
        finite
            && self.resolution >= 2
            && self.counts.len() <= self.resolution
            && (-1074..=1024).contains(&self.exponent)
            && self.origin == key(self.low, self.exponent)
            && self.origin + self.counts.len() as i128 - 1 == key(self.high, self.exponent)
            && self.counts.iter().try_fold(0u64, |total, count| total.checked_add(*count)) == Some(self.count)
    }

    /// Give Bins to a Grid Whose Values All Equal the Lowest Once a Distinct Value Arrives.
    fn spread(&mut self, value: f64) {
        let low = self.low;
        (self.low, self.high) = (low.min(value), low.max(value));
        self.exponent = narrowest(self.low, self.high, self.resolution);
        self.origin = key(self.low, self.exponent);
        self.counts = VecDeque::from(vec![0; (key(self.high, self.exponent) - self.origin + 1) as usize]);
        self.counts[(key(low, self.exponent) - self.origin) as usize] = self.count;
    }

    /// Widen Binned Extremes to Include a Value, Coarsening the Bins Once They No Longer Fit the Resolution.
    fn widen(&mut self, value: f64) {
        if value >= self.low && value <= self.high {
            return;
        }
        // Only Wider Extremes Can Need Wider Bins; While They Still Fit, the Counts Only Grow at an End.
        (self.low, self.high) = (self.low.min(value), self.high.max(value));
        let (lower, upper) = (key(self.low, self.exponent), key(self.high, self.exponent));
        if upper - lower >= self.resolution as i128 || lower.abs().max(upper.abs()) >= 1 << KEY_BITS {
            self.coarsen(narrowest(self.low, self.high, self.resolution).max(self.exponent));
        } else {
            while self.origin > lower {
                self.counts.push_front(0);
                self.origin -= 1;
            }
            self.counts.resize((upper - self.origin + 1) as usize, 0);
        }
    }

    fn coarsen(&mut self, exponent: i32) {
        let shift = (exponent - self.exponent) as u32;
        // Floor Division by a Power of Two Composes, So Old Bins Rekey Inside the New Span.
        let origin = key(self.low, exponent);
        let mut counts = VecDeque::from(vec![0; (key(self.high, exponent) - origin + 1) as usize]);
        for (offset, count) in self.counts.iter().enumerate().filter(|(_, count)| **count > 0) {
            counts[(rekey(self.origin + offset as i128, shift) - origin) as usize] += count;
        }
        (self.exponent, self.origin, self.counts) = (exponent, origin, counts);
    }

    /// Coarsen a Grid Taken From Another of a Different Resolution Until It Fits This One's.
    fn fit(&mut self) {
        if !self.counts.is_empty() && self.counts.len() > self.resolution {
            self.coarsen(narrowest(self.low, self.high, self.resolution).max(self.exponent));
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn rekey(index: i128, shift: u32) -> i128 {
    index.checked_shr(shift).unwrap_or(if index < 0 { -1 } else { 0 })
}

/// The Index of a Value's Bin of Width 2^exponent; Scaling by a Power of Two Is Exact.
fn key(value: f64, exponent: i32) -> i128 {
    (value * 2f64.powi(-exponent)).floor() as i128
}

/// The Narrowest Power-of-Two Width Whose Bins From `low` to `high` Number at Most `resolution` and Have Representable Indices.
fn narrowest(low: f64, high: f64, resolution: usize) -> i32 {
    let span = |exponent: i32| {
        let scale = 2f64.powi(-exponent);
        let (lower, upper) = ((low * scale).floor(), (high * scale).floor());
        let limit = 2f64.powi(KEY_BITS);
        (lower.abs() < limit && upper.abs() < limit).then_some(upper - lower + 1.0)
    };
    let magnitude = low.abs().max(high.abs());
    let representable = if magnitude > 0.0 { (magnitude.log2().ceil() as i32).saturating_sub(KEY_BITS) } else { -1074 };
    let fitted = if high > low { (((high - low) / resolution as f64).log2().floor() as i32).saturating_sub(1) } else { 0 };
    let mut exponent = fitted.max(representable).max(-1074);
    while span(exponent).is_none_or(|bins| bins > resolution as f64) {
        exponent += 1;
    }
    exponent
}

#[cfg(test)]
mod tests {
    use super::Grid;

    fn values() -> Vec<f64> {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        (0..5000)
            .map(|index| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                match index % 17 {
                    0 => f64::NAN,
                    1 => f64::NEG_INFINITY,
                    2 => 3.0,
                    _ => (state >> 11) as f64 / (1u64 << 53) as f64 * 200.0 - 50.0,
                }
            })
            .collect()
    }

    fn grid(resolution: usize, values: &mut dyn Iterator<Item = f64>) -> Grid {
        let mut grid = Grid::new(resolution);
        values.for_each(|value| grid.push(value));
        grid
    }

    #[test]
    fn histograms_span_the_data_in_the_requested_bins_within_one_fine_width_in_any_order() {
        let values = values();
        let finite = values.iter().copied().filter(|value| value.is_finite()).collect::<Vec<_>>();
        let (low, high) = (finite.iter().copied().fold(f64::INFINITY, f64::min), finite.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        let forward = grid(1024, &mut values.iter().copied());
        let fine = forward.fine_width();
        assert!((high - low) / fine > 500.0, "Use About Half the Resolution or More");
        for bins in [1, 7, 24, 500] {
            let histogram = forward.bins(bins);
            assert_eq!(histogram, grid(1024, &mut values.iter().rev().copied()).bins(bins));
            assert_eq!(histogram.len(), bins);
            assert_eq!((histogram[0].lower, histogram[bins - 1].upper), (low, high));
            assert_eq!(histogram.iter().map(|bin| bin.count).sum::<u64>(), finite.len() as u64);
            // Cumulative Counts Differ Only by Values Within One Fine Width Above an Edge.
            let mut below = 0;
            for bin in &histogram[..bins - 1] {
                below += bin.count;
                let exact = finite.iter().filter(|value| **value < bin.upper).count() as u64;
                let near = finite.iter().filter(|value| (bin.upper..bin.upper + fine).contains(*value)).count() as u64;
                assert!(exact <= below && below <= exact + near, "{below} Outside [{exact}, {}]", exact + near);
            }
        }
    }

    #[test]
    fn integer_histograms_within_the_resolution_are_exact() {
        let values = (0..3000).map(|index| ((index * 37) % 701) as f64 - 200.0).collect::<Vec<_>>();
        let histogram = grid(1024, &mut values.iter().copied()).bins(13);
        for bin in &histogram {
            let last = std::ptr::eq(bin, histogram.last().unwrap());
            let exact = values.iter().filter(|value| **value >= bin.lower && (**value < bin.upper || last)).count() as u64;
            assert_eq!(bin.count, exact);
        }
        assert_eq!(grid(8, &mut [5.0, 5.0, 5.0].into_iter()).bins(4)[0].count, 3);
        // A Ramp Widens Its Extremes With Every Value Yet Matches the Same Values Reversed.
        let ramp = (0..20_000).map(|index| index as f64 * 0.37).collect::<Vec<_>>();
        assert_eq!(grid(4096, &mut ramp.iter().copied()), grid(4096, &mut ramp.iter().rev().copied()));
    }

    #[test]
    fn percentiles_fall_within_one_fine_width_of_the_exact_rank() {
        let mut finite = values().into_iter().filter(|value| value.is_finite()).collect::<Vec<_>>();
        let grid = grid(1024, &mut finite.iter().copied());
        finite.sort_by(f64::total_cmp);
        let fine = grid.fine_width();
        for percentile in [0, 5, 50, 95, 99, 100] {
            let exact = finite[(f64::from(percentile) / 100.0 * (finite.len() - 1) as f64).round() as usize];
            let estimate = grid.percentile(percentile).unwrap();
            assert!((estimate - exact).abs() <= fine, "P{percentile}: {estimate} vs {exact}");
        }
        assert_eq!(Grid::new(8).percentile(50), None);
    }

    #[test]
    fn merged_parts_count_every_value_within_one_fine_width_of_one_pass() {
        let values = values();
        let finite = values.iter().copied().filter(|value| value.is_finite()).count() as u64;
        let whole = grid(256, &mut values.iter().copied());
        for split in [0, 1, 17, 2500, 4999, 5000] {
            let (left, right) = values.split_at(split);
            let mut merged = grid(256, &mut left.iter().copied());
            merged.merge(&grid(256, &mut right.iter().copied()));
            assert!(merged.is_valid());
            assert_eq!(merged.count(), finite);
            assert_eq!(merged.fine_width(), whole.fine_width());
            assert_eq!(merged.bins(24), whole.bins(24));
            let mut reverse = grid(256, &mut right.iter().copied());
            reverse.merge(&grid(256, &mut left.iter().copied()));
            assert_eq!(reverse.bins(24), whole.bins(24));
        }
        let mut constant = grid(8, &mut [2.0, 2.0].into_iter());
        constant.merge(&grid(8, &mut [2.0, 9.0].into_iter()));
        assert_eq!(constant.bins(1)[0].count, 4);
        assert!(constant.is_valid());
    }
}
