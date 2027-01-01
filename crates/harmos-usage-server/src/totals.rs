/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Weekly Figures of One App, With Small Groups Left Out.

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use harmos_usage::{ActiveTime, App};
use rusqlite::{Connection, params};

// Local Imports
use crate::error::Result;

/* === Constants === */

/// A Number About Fewer Installations Than This Is Left Out.
pub const SMALLEST_GROUP: u32 = 5;
/// Days After the First One in Which a Return Counts.
pub(crate) const RETURNS: [(Measure, i32, i32); 3] =
    [(Measure::ReturnedDay1, 1, 1), (Measure::ReturnedWeek1, 7, 13), (Measure::ReturnedMonth1, 30, 36)];
/// Days From a Week's Monday Until Every Return Window Has Closed and No Late Report Is Accepted Anymore.
pub(crate) const COMPLETE_AFTER: i32 = 6 + 36 + harmos_usage::MAX_AGE as i32 + 1;

/* === Type Aliases === */

/// The Numbers That May Be Shown or Kept; a Missing One Was Left Out.
pub(crate) type Figures = BTreeMap<Measure, u64>;

/* === Enums === */

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Measure {
    Active,
    New,
    ReturnedDay1,
    ReturnedWeek1,
    ReturnedMonth1,
    /// Installations by Their Longest Day of the Week.
    Longest(ActiveTime),
    /// Installations With a Count Above Zero, and the Sum of Their Counts.
    Counting,
    Count,
}

/* === Implementations === */

impl Measure {
    pub(crate) fn name(self) -> String {
        match self {
            Self::Active => "active".into(),
            Self::New => "new".into(),
            Self::ReturnedDay1 => "returned_day_1".into(),
            Self::ReturnedWeek1 => "returned_week_1".into(),
            Self::ReturnedMonth1 => "returned_month_1".into(),
            Self::Longest(active) => format!("longest_{}", active.id()),
            Self::Counting => "counting".into(),
            Self::Count => "count".into(),
        }
    }

    pub(crate) fn all() -> impl Iterator<Item = Self> {
        [Self::Active, Self::New, Self::ReturnedDay1, Self::ReturnedWeek1, Self::ReturnedMonth1, Self::Counting, Self::Count]
            .into_iter()
            .chain(ActiveTime::ALL.map(Self::Longest))
    }
}

/* === Public Functions === */

/// The Monday of the Week a Day Belongs To, Both as Days Since 1970.
pub(crate) fn monday(day: i32) -> i32 {
    day - (day + 3).rem_euclid(7)
}

/// Count the Held Entries of the Seven Days From `start`.
pub(crate) fn figures(database: &Connection, app: App, start: i32) -> Result<Figures> {
    let (app, end) = (app.id(), start + 6);
    let count = |query: &str| -> Result<u32> { Ok(database.prepare_cached(query)?.query_row(params![app, start, end], |row| row.get(0))?) };
    let mut figures = Figures::new();
    let active = count("SELECT COUNT(DISTINCT installation) FROM entries WHERE app = ?1 AND day BETWEEN ?2 AND ?3")?;
    if active < SMALLEST_GROUP {
        return Ok(figures);
    }
    figures.insert(Measure::Active, active.into());

    // New Installations and Their Returns
    let new = count("SELECT COUNT(*) FROM entries WHERE app = ?1 AND day BETWEEN ?2 AND ?3 AND first")?;
    if let [Some(new), _] = visible([new, active - new]) {
        figures.insert(Measure::New, new.into());
        for (measure, from, to) in RETURNS {
            let returned: u32 = database
                .prepare_cached(
                    "SELECT COUNT(*) FROM entries AS earliest WHERE app = ?1 AND day BETWEEN ?2 AND ?3 AND first AND EXISTS (
                        SELECT 1 FROM entries AS later WHERE later.app = earliest.app AND later.installation = earliest.installation
                        AND later.day BETWEEN earliest.day + ?4 AND earliest.day + ?5)",
                )?
                .query_row(params![app, start, end, from, to], |row| row.get(0))?;
            if let [Some(returned), _] = visible([returned, new - returned]) {
                figures.insert(measure, returned.into());
            }
        }
    }

    // Each Installation Once, by Its Longest Day
    let mut ranges = [0_u32; ActiveTime::ALL.len()];
    let mut statement = database.prepare_cached(
        "SELECT longest, COUNT(*) FROM (SELECT MAX(active) AS longest FROM entries WHERE app = ?1 AND day BETWEEN ?2 AND ?3
            GROUP BY installation) GROUP BY longest",
    )?;
    let mut rows = statement.query(params![app, start, end])?;
    while let Some(row) = rows.next()? {
        ranges[row.get::<_, usize>(0)?] = row.get(1)?;
    }
    for (range, installations) in ActiveTime::ALL.into_iter().zip(visible(ranges)) {
        if let Some(installations) = installations {
            figures.insert(Measure::Longest(range), installations.into());
        }
    }

    // The App's Own Count
    let counting = count("SELECT COUNT(DISTINCT installation) FROM entries WHERE app = ?1 AND day BETWEEN ?2 AND ?3 AND count > 0")?;
    if let [Some(counting), _] = visible([counting, active - counting]) {
        let sum: u64 = database
            .prepare_cached("SELECT SUM(count) FROM entries WHERE app = ?1 AND day BETWEEN ?2 AND ?3")?
            .query_row(params![app, start, end], |row| row.get(0))?;
        figures.insert(Measure::Counting, counting.into());
        figures.insert(Measure::Count, sum);
    }
    Ok(figures)
}

/// Leave Out Small Parts of a Known Whole, and Enough Others That Subtraction Does Not Reveal Them.
pub(crate) fn visible<const N: usize>(parts: [u32; N]) -> [Option<u32>; N] {
    let mut shown = parts.map(|part| (part >= SMALLEST_GROUP).then_some(part));
    loop {
        let hidden: u32 = parts.iter().zip(&shown).filter(|(_, shown)| shown.is_none()).map(|(part, _)| part).sum();
        if hidden == 0 || hidden >= SMALLEST_GROUP {
            return shown;
        }
        let Some(smallest) = (0..N).filter(|index| shown[*index].is_some()).min_by_key(|index| parts[*index]) else {
            return shown;
        };
        shown[smallest] = None;
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_groups_cannot_be_found_by_subtraction() {
        assert_eq!(visible([20, 9, 7]), [Some(20), Some(9), Some(7)]);
        assert_eq!(visible([20, 9, 2]), [Some(20), None, None]);
        assert_eq!(visible([20, 3, 2]), [Some(20), None, None]);
        assert_eq!(visible([20, 0, 0]), [Some(20), None, None]);
        assert_eq!(visible([6, 2]), [None, None]);
    }

    #[test]
    fn weeks_start_on_monday() {
        // 1970-01-01 Was a Thursday.
        assert_eq!([monday(-4), monday(-3), monday(0), monday(3), monday(4)], [-10, -3, -3, -3, 4]);
    }
}
