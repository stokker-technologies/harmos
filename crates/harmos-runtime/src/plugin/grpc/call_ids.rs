/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Child Call Identities Held as Ranges

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

/* === Structs === */

/// Child Call Identities a Plugin Call Has Used, Kept as Inclusive Ranges.
///
/// SDKs Number Children Sequentially, So a Call That Lives for the Whole Run Holds a Few Ranges Instead of One Entry per Child.
#[derive(Debug, Default)]
pub(crate) struct CallIds(BTreeMap<u64, u64>);

/* === Implementations === */

impl CallIds {
    /// Adds `call`; False When It Was Already Present.
    pub(crate) fn insert(&mut self, call: u64) -> bool {
        if self.contains(&call) {
            return false;
        }
        let below = self.0.range(..call).next_back().filter(|(_, end)| end.checked_add(1) == Some(call)).map(|(start, _)| *start);
        let above = call.checked_add(1).and_then(|next| self.0.remove(&next));
        match below {
            Some(start) => self.0.insert(start, above.unwrap_or(call)),
            None => self.0.insert(call, above.unwrap_or(call)),
        };
        true
    }

    pub(crate) fn contains(&self, call: &u64) -> bool {
        self.0.range(..=call).next_back().is_some_and(|(_, end)| end >= call)
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_calls_merge_into_one_range_and_refuse_duplicates() {
        let mut ids = CallIds::default();
        for call in [3, 1, 2, 5, 4, 0, u64::MAX] {
            assert!(ids.insert(call), "{call}");
        }
        assert_eq!(ids.0.into_iter().collect::<Vec<_>>(), [(0, 5), (u64::MAX, u64::MAX)]);

        let mut ids = CallIds::default();
        for call in (1..10_000).step_by(2).chain((0..10_000).step_by(2)) {
            assert!(ids.insert(call));
        }
        assert!((0..10_000).all(|call| ids.contains(&call) && !ids.insert(call)));
        assert!(!ids.contains(&10_000));
        assert_eq!(ids.0.len(), 1);
    }
}
