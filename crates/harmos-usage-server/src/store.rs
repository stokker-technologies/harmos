/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// One SQLite File With the Daily Entries, Cleared After 90 Days, and the Weekly Totals Kept for Good.

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use harmos_usage::{App, Day, Deletion, Report};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

// Local Imports
use crate::config::Limits;
use crate::error::{Error, Result};
use crate::totals::{COMPLETE_AFTER, Figures, Measure, SMALLEST_GROUP, figures, monday};

/* === Constants === */

/// Days an Entry Is Kept, Counted From Its Own Day.
pub const KEPT_DAYS: i32 = 90;

const VERSION: i32 = 1;
const TABLES: &str = "
CREATE TABLE entries (
    app TEXT NOT NULL,
    installation BLOB NOT NULL,
    day INTEGER NOT NULL,
    version TEXT NOT NULL,
    active INTEGER NOT NULL,
    count INTEGER NOT NULL,
    first INTEGER NOT NULL,
    PRIMARY KEY (app, installation, day)
) STRICT, WITHOUT ROWID;
CREATE INDEX entries_by_day ON entries (app, day);
CREATE TABLE totals (
    app TEXT NOT NULL,
    week INTEGER NOT NULL,
    measure TEXT NOT NULL,
    value INTEGER NOT NULL,
    PRIMARY KEY (app, week, measure)
) STRICT, WITHOUT ROWID;
CREATE TABLE closed_weeks (week INTEGER PRIMARY KEY) STRICT;
CREATE TABLE arrivals (day INTEGER PRIMARY KEY, installations INTEGER NOT NULL, refused INTEGER NOT NULL) STRICT;
";

/* === Structs === */

pub(crate) struct Store {
    database: Connection,
    limits: Limits,
}

/// New Installations That Arrived on One Day, for All Apps Together.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Arrivals {
    pub(crate) day: i32,
    pub(crate) installations: u32,
    pub(crate) refused: u32,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Acceptance {
    Saved,
    TooManyNew,
    StorageFull,
}

/* === Implementations === */

impl Store {
    pub(crate) fn open(path: &Path, limits: Limits) -> Result<Self> {
        let mut database = Connection::open(path)?;
        // Deleted Entries Are Overwritten in the File, Not Only Unlinked.
        database.pragma_update(None, "secure_delete", true)?;
        database.pragma_update(None, "synchronous", "FULL")?;
        let transaction = database.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        match transaction.pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0))? {
            0 => {
                transaction.execute_batch(TABLES)?;
                transaction.pragma_update(None, "user_version", VERSION)?;
            }
            VERSION => {}
            _ => return Err(Error::NewerDatabase),
        }
        transaction.commit()?;
        Ok(Self { database, limits })
    }

    /// Save One Entry per Installation and Day; a Later Report for the Same Day Replaces the Earlier One.
    pub(crate) fn accept(&mut self, report: &Report, today: i32) -> Result<Acceptance> {
        if self.used_bytes()? >= self.limits.storage_bytes {
            return Ok(Acceptance::StorageFull);
        }
        let (app, installation) = (report.app.id(), report.installation.as_bytes());
        let transaction = self.database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (index, entry) in report.days.iter().enumerate() {
            let day = number(entry.day);
            let earliest: Option<(i32, bool)> = transaction
                .prepare_cached("SELECT day, first FROM entries WHERE app = ?1 AND installation = ?2 ORDER BY day LIMIT 1")?
                .query_row(params![app, installation], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            if index == 0 && earliest.is_none() && !arrive(&transaction, today, self.limits.new_installations_per_day)? {
                transaction.commit()?;
                return Ok(Acceptance::TooManyNew);
            }
            // An Installation Whose First Entry Was Already Cleared Stays Known Through Its Later Ones.
            let first = earliest.is_none_or(|(earliest, first)| first && day <= earliest);
            if first {
                transaction
                    .prepare_cached("UPDATE entries SET first = FALSE WHERE app = ?1 AND installation = ?2 AND first")?
                    .execute(params![app, installation])?;
            }
            transaction
                .prepare_cached(
                    "INSERT INTO entries VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT DO UPDATE
                        SET version = excluded.version, active = excluded.active, count = excluded.count, first = excluded.first",
                )?
                .execute(params![app, installation, day, entry.version.as_str(), entry.active_time as i32, entry.count, first])?;
        }
        transaction.commit()?;
        Ok(Acceptance::Saved)
    }

    /// Remove Every Entry of One Installation. Totals Hold No Installation, So They Stay.
    pub(crate) fn delete(&mut self, deletion: &Deletion) -> Result<()> {
        self.database.execute(
            "DELETE FROM entries WHERE app = ?1 AND installation = ?2",
            params![deletion.app.id(), deletion.installation.as_bytes()],
        )?;
        Ok(())
    }

    /// Form the Totals of Every Complete Week, Then Clear Entries Older Than 90 Days.
    pub(crate) fn maintain(&mut self, today: i32) -> Result<()> {
        let transaction = self.database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let oldest: Option<i32> = transaction.query_row("SELECT MIN(day) FROM entries", [], |row| row.get(0))?;
        let mut week = monday(oldest.unwrap_or(today));
        while week + COMPLETE_AFTER <= today {
            if transaction.execute("INSERT OR IGNORE INTO closed_weeks VALUES (?1)", [week])? == 1 {
                for app in App::ALL {
                    for (measure, value) in figures(&transaction, app, week)? {
                        transaction
                            .execute("INSERT INTO totals VALUES (?1, ?2, ?3, ?4)", params![app.id(), week, measure.name(), value])?;
                    }
                }
            }
            week += 7;
        }
        transaction.execute("DELETE FROM entries WHERE day + ?1 <= ?2", [KEPT_DAYS, today])?;
        transaction.execute("DELETE FROM arrivals WHERE day + ?1 <= ?2", [KEPT_DAYS, today])?;
        transaction.commit()?;
        Ok(())
    }

    /// The Weeks of One App, Newest First; `true` Marks Totals That Are Final.
    pub(crate) fn weeks(&self, app: App, today: i32) -> Result<Vec<(i32, Figures, bool)>> {
        let mut weeks = Vec::new();
        let mut week = monday(today);
        let oldest: Option<i32> = self.database.query_row(
            "SELECT MIN(day) FROM (SELECT MIN(day) AS day FROM entries WHERE app = ?1 UNION ALL SELECT MIN(week) FROM totals WHERE app = ?1)",
            [app.id()],
            |row| row.get(0),
        )?;
        while oldest.is_some_and(|oldest| week >= monday(oldest)) {
            let last = self.database.query_row("SELECT EXISTS (SELECT 1 FROM closed_weeks WHERE week = ?1)", [week], |row| row.get(0))?;
            let values = if last { self.totals(app, week)? } else { figures(&self.database, app, week)? };
            weeks.push((week, values, last));
            week -= 7;
        }
        Ok(weeks)
    }

    /// Installations Active From `start` to `end`, if Enough to Show.
    pub(crate) fn active(&self, app: App, start: i32, end: i32) -> Result<Option<u32>> {
        let active: u32 = self.database.query_row(
            "SELECT COUNT(DISTINCT installation) FROM entries WHERE app = ?1 AND day BETWEEN ?2 AND ?3",
            params![app.id(), start, end],
            |row| row.get(0),
        )?;
        Ok((active >= SMALLEST_GROUP).then_some(active))
    }

    /// Installations Active From `start` to `end`, by the Version They Last Reported, Largest First.
    pub(crate) fn versions(&self, app: App, start: i32, end: i32) -> Result<Vec<(String, u32)>> {
        // SQLite Takes the Bare Column From the Row That Holds the Maximum.
        let mut statement = self.database.prepare_cached(
            "SELECT version, COUNT(*) AS installations FROM (SELECT version, MAX(day) FROM entries WHERE app = ?1 AND day BETWEEN ?2 AND ?3
                GROUP BY installation) GROUP BY version ORDER BY installations DESC, version",
        )?;
        let rows = statement.query_map(params![app.id(), start, end], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Recent Arrival Days, Newest First.
    pub(crate) fn arrivals(&self) -> Result<Vec<Arrivals>> {
        let mut statement = self.database.prepare_cached("SELECT day, installations, refused FROM arrivals ORDER BY day DESC LIMIT 15")?;
        let rows = statement.query_map([], |row| {
            Ok(Arrivals {
                day: row.get(0)?,
                installations: row.get(1)?,
                refused: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Bytes in Use; Space Freed by Cleared Entries Is Used Again and Does Not Count.
    pub(crate) fn used_bytes(&self) -> Result<u64> {
        let value = |name| self.database.pragma_query_value(None, name, |row| row.get::<_, u64>(0));
        Ok((value("page_count")? - value("freelist_count")?) * value("page_size")?)
    }

    fn totals(&self, app: App, week: i32) -> Result<Figures> {
        let mut statement = self.database.prepare_cached("SELECT value FROM totals WHERE app = ?1 AND week = ?2 AND measure = ?3")?;
        let mut figures = Figures::new();
        for measure in Measure::all() {
            if let Some(value) = statement.query_row(params![app.id(), week, measure.name()], |row| row.get(0)).optional()? {
                figures.insert(measure, value);
            }
        }
        Ok(figures)
    }
}

/* === Public Functions === */

/// A Day as the Number of Days Since 1970.
pub(crate) fn number(day: Day) -> i32 {
    epoch().until(day) as i32
}

/// The Day of a Number of Days Since 1970.
pub(crate) fn date(number: i32) -> Day {
    epoch().plus(number.into())
}

/* === Private Functions === */

fn epoch() -> Day {
    "1970-01-01".parse().expect("a valid date")
}

/// Count One New Installation, or Refuse It Beyond the Daily Limit.
fn arrive(database: &Connection, today: i32, limit: u32) -> Result<bool> {
    database.execute("INSERT OR IGNORE INTO arrivals VALUES (?1, 0, 0)", [today])?;
    let arrived: u32 = database.query_row("SELECT installations FROM arrivals WHERE day = ?1", [today], |row| row.get(0))?;
    let admitted = arrived < limit;
    let column = if admitted { "installations" } else { "refused" };
    database.execute(&format!("UPDATE arrivals SET {column} = {column} + 1 WHERE day = ?1"), [today])?;
    Ok(admitted)
}
