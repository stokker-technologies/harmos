/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Mergeable Typed Totals: Count, Extremes, Source-Order Edges, Exact Integer Sum and Scaled Moments

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroU128;

// Third Party Imports

// Local Imports
use super::Summary;
use crate::scalar::{ExactNumber, ScalarValue};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Totals of One Numeric Field's Values; Null and Nonfinite Values Are Missing Measurements.
///
/// Integer Columns Keep an Exact Total, So Their Sum and Mean Stay Exact Until the Total Overflows 128 Bits.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Totals {
    min: Option<Number>,
    max: Option<Number>,
    /// The Value at the Lowest Source Position and That Position.
    first: Option<(u64, Number)>,
    /// The Value at the Highest Source Position and That Position.
    last: Option<(u64, Number)>,
    /// Whether Any Value Was Floating, So Sum and Mean Are Floating Too.
    float: bool,
    /// Exact Integer Total, or None After It Overflowed.
    total: Option<i128>,
    moments: Summary,
}

/* === Enums === */

/// One Numeric Value in Its Column's Kind.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Number {
    Signed(i64),
    Unsigned(u64),
    Float(f64),
}

/* === Traits === */

/* === Implementations === */

impl Number {
    pub fn float(self) -> f64 {
        match self {
            Self::Signed(value) => value as f64,
            Self::Unsigned(value) => value as f64,
            Self::Float(value) => value,
        }
    }

    fn exact(self) -> Option<i128> {
        match self {
            Self::Signed(value) => Some(value.into()),
            Self::Unsigned(value) => Some(value.into()),
            Self::Float(_) => None,
        }
    }

    fn scalar(self) -> ScalarValue {
        match self {
            Self::Signed(value) => ScalarValue::Signed(value),
            Self::Unsigned(value) => ScalarValue::Unsigned(value),
            Self::Float(value) => ScalarValue::Float(value),
        }
    }

    fn below(self, other: Self) -> bool {
        match (self.exact(), other.exact()) {
            (Some(left), Some(right)) => left < right,
            _ => self.float() < other.float(),
        }
    }
}

impl Totals {
    /// Count One Value at a Source Position; Positions Need Not Arrive in Order.
    pub fn push(&mut self, position: u64, value: Number) {
        if let Number::Float(value) = value
            && !value.is_finite()
        {
            return;
        }
        let first = self.moments.count() == 0;
        if self.min.is_none_or(|min| value.below(min)) {
            self.min = Some(value);
        }
        if self.max.is_none_or(|max| max.below(value)) {
            self.max = Some(value);
        }
        if self.first.is_none_or(|(at, _)| position < at) {
            self.first = Some((position, value));
        }
        if self.last.is_none_or(|(at, _)| position > at) {
            self.last = Some((position, value));
        }
        self.float |= matches!(value, Number::Float(_));
        let exact = value.exact().unwrap_or_default();
        self.total = if first { Some(exact) } else { self.total.and_then(|total| total.checked_add(exact)) };
        self.moments.push(value.float());
    }

    pub fn merge(&mut self, other: &Self) {
        if other.count() == 0 {
            return;
        }
        if self.count() == 0 {
            *self = other.clone();
            return;
        }
        if let Some(min) = other.min
            && self.min.is_none_or(|current| min.below(current))
        {
            self.min = Some(min);
        }
        if let Some(max) = other.max
            && self.max.is_none_or(|current| current.below(max))
        {
            self.max = Some(max);
        }
        if let Some(first) = other.first
            && self.first.is_none_or(|(at, _)| first.0 < at)
        {
            self.first = Some(first);
        }
        if let Some(last) = other.last
            && self.last.is_none_or(|(at, _)| last.0 > at)
        {
            self.last = Some(last);
        }
        self.float |= other.float;
        self.total = self.total.zip(other.total).and_then(|(left, right)| left.checked_add(right));
        self.moments.merge(&other.moments);
    }

    pub fn count(&self) -> u64 {
        self.moments.count()
    }
    pub fn min(&self) -> Option<ScalarValue> {
        self.min.map(Number::scalar)
    }
    pub fn max(&self) -> Option<ScalarValue> {
        self.max.map(Number::scalar)
    }
    pub fn first(&self) -> Option<ScalarValue> {
        self.first.map(|(_, value)| value.scalar())
    }
    pub fn last(&self) -> Option<ScalarValue> {
        self.last.map(|(_, value)| value.scalar())
    }
    pub fn std(&self) -> Option<f64> {
        self.moments.std()
    }
    pub fn rms(&self) -> Option<f64> {
        self.moments.rms()
    }

    /// The Sum, Exact and in the Column's Integer Kind While Every Value Is an Integer; None Once That Total Overflows.
    pub fn sum(&self) -> Option<ScalarValue> {
        if self.float || self.count() == 0 {
            return Some(ScalarValue::Float(self.moments.sum()));
        }
        let total = self.total?;
        Some(self.integral(ExactNumber::new(total < 0, total.unsigned_abs(), NonZeroU128::MIN)))
    }

    /// The Mean, Exact While Every Value Is an Integer; None Without Values or Once the Exact Total Overflows.
    pub fn mean(&self) -> Option<ScalarValue> {
        if self.float {
            return self.moments.mean().map(ScalarValue::Float);
        }
        let (total, count) = (self.total?, NonZeroU128::new(u128::from(self.count()))?);
        let mean = ExactNumber::new(total < 0, total.unsigned_abs(), NonZeroU128::MIN).divide(count).ok()?;
        Some(self.integral(mean))
    }

    /// Whether Decoded Totals Keep Their Invariants.
    pub(crate) fn is_valid(&self) -> bool {
        if self.count() == 0 {
            return self.min.is_none() && self.max.is_none() && self.first.is_none() && self.last.is_none();
        }
        self.moments.is_valid() && self.min.is_some() && self.max.is_some() && self.first.is_some() && self.last.is_some()
    }

    /// Integral Exact Results Keep the Column's Integer Kind.
    fn integral(&self, value: ExactNumber) -> ScalarValue {
        if value.denominator.get() == 1 {
            if let Some((_, Number::Signed(_))) = self.first {
                let signed = i128::try_from(value.numerator).ok().and_then(|n| i64::try_from(if value.negative { -n } else { n }).ok());
                if let Some(signed) = signed {
                    return ScalarValue::Signed(signed);
                }
            } else if !value.negative
                && let Ok(unsigned) = u64::try_from(value.numerator)
            {
                return ScalarValue::Unsigned(unsigned);
            }
        }
        ScalarValue::Exact(value)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Number, Totals};
    use crate::scalar::ScalarValue;

    #[test]
    fn integer_totals_stay_exact_and_merge_like_one_pass() {
        let values = [i64::MAX, 3, -7, i64::MAX, 11];
        let mut whole = Totals::default();
        values.iter().enumerate().for_each(|(row, value)| whole.push(row as u64 + 1, Number::Signed(*value)));
        let (mut left, mut right) = (Totals::default(), Totals::default());
        for (row, value) in values.iter().enumerate() {
            let part = if row % 2 == 0 { &mut left } else { &mut right };
            part.push(row as u64 + 1, Number::Signed(*value));
        }
        right.merge(&left);
        assert_eq!(right.count(), whole.count());
        for (merged, single) in [
            (right.min(), whole.min()),
            (right.max(), whole.max()),
            (right.first(), whole.first()),
            (right.last(), whole.last()),
            (right.sum(), whole.sum()),
            (right.mean(), whole.mean()),
        ] {
            assert_eq!(merged, single);
        }
        assert_eq!(whole.first(), Some(ScalarValue::Signed(i64::MAX)));
        assert_eq!(whole.last(), Some(ScalarValue::Signed(11)));
        assert!(matches!(whole.sum(), Some(ScalarValue::Exact(_))));
        let mut floats = Totals::default();
        [Number::Unsigned(2), Number::Float(f64::NAN), Number::Float(1.5)]
            .into_iter()
            .enumerate()
            .for_each(|(row, value)| floats.push(row as u64 + 1, value));
        assert_eq!((floats.count(), floats.sum(), floats.mean()), (2, Some(ScalarValue::Float(3.5)), Some(ScalarValue::Float(1.75))));
    }
}
