/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Everything a Report Can Say. Each Field Has a Closed Set of Values and an Unknown Field Is Refused,
// So There Is No Place for Text, Names or Paths

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

// Third Party Imports
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime, format_description::well_known::Iso8601};

/* === Constants === */

/// The version of this schema. A change to what is collected raises it and needs a new consent question.
pub const SCHEMA: u32 = 1;

/// How many days back a report may reach; older ones are dropped by the client and refused by the server.
pub const MAX_AGE: i64 = 30;

/// The most days one report holds: today, [`MAX_AGE`] days before it and one for a clock that runs ahead.
pub const MAX_DAYS: usize = MAX_AGE as usize + 2;

/// The largest count of one day; more is reported as this many.
pub const MAX_COUNT: u32 = 1000;

/* === Structs === */

/// What an installation sends: one entry for each day it was used and not reported yet.
///
/// A day replaces what was sent for it before, so sending it twice changes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema: u32,
    pub app: App,
    pub installation: Installation,
    pub days: Vec<UsageDay>,
}

/// One UTC day on which the application was used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageDay {
    pub day: Day,
    pub version: Version,
    pub active_time: ActiveTime,

    /// What [`App::counts`] names.
    pub count: u32,
}

/// Asks the server to delete everything it holds about one installation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deletion {
    pub schema: u32,
    pub app: App,
    pub installation: Installation,
}

/// A random number one application made for itself when its user opted in.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Installation([u8; 16]);

/// A calendar day in UTC, written `2027-01-31`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Day(Date);

/// A release number of three parts, such as `0.1.30`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version(String);

/// A value outside the schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid {0}")]
pub struct Invalid(pub &'static str);

/* === Enums === */

/// The applications that report. A new one is added here, with what it counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Dokime,
    Kastalia,
}

/// About how long the application was in use on a day, without idle time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ActiveTime {
    #[serde(rename = "under_5m")]
    Under5Minutes,
    #[serde(rename = "5m_to_30m")]
    Under30Minutes,
    #[serde(rename = "30m_to_2h")]
    Under2Hours,
    #[serde(rename = "2h_to_4h")]
    Under4Hours,
    #[serde(rename = "over_4h")]
    Over4Hours,
}

/* === Implementations === */

impl Report {
    /// Refuses a report whose values are well formed but out of bounds on `today`.
    pub fn validate(&self, today: Day) -> Result<(), Invalid> {
        if self.schema != SCHEMA {
            return Err(Invalid("schema"));
        }
        if self.days.is_empty() || self.days.len() > MAX_DAYS {
            return Err(Invalid("number of days"));
        }
        for (index, entry) in self.days.iter().enumerate() {
            if !(-1..=MAX_AGE).contains(&entry.day.until(today)) || self.days[..index].iter().any(|other| other.day == entry.day) {
                return Err(Invalid("day"));
            }
            if entry.count > MAX_COUNT {
                return Err(Invalid("count"));
            }
        }
        Ok(())
    }
}

impl App {
    pub const ALL: [Self; 2] = [Self::Dokime, Self::Kastalia];

    pub fn id(self) -> &'static str {
        match self {
            Self::Dokime => "dokime",
            Self::Kastalia => "kastalia",
        }
    }

    /// What the `count` of this application's days is.
    pub fn counts(self) -> &'static str {
        match self {
            Self::Dokime => "completed test runs",
            Self::Kastalia => "sessions with edits",
        }
    }
}

impl ActiveTime {
    pub const ALL: [Self; 5] = [Self::Under5Minutes, Self::Under30Minutes, Self::Under2Hours, Self::Under4Hours, Self::Over4Hours];

    pub fn id(self) -> &'static str {
        match self {
            Self::Under5Minutes => "under_5m",
            Self::Under30Minutes => "5m_to_30m",
            Self::Under2Hours => "30m_to_2h",
            Self::Under4Hours => "2h_to_4h",
            Self::Over4Hours => "over_4h",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Under5Minutes => "under 5 min",
            Self::Under30Minutes => "5 to 30 min",
            Self::Under2Hours => "30 min to 2 h",
            Self::Under4Hours => "2 to 4 h",
            Self::Over4Hours => "over 4 h",
        }
    }
}

impl From<Duration> for ActiveTime {
    fn from(value: Duration) -> Self {
        match value.as_secs() / 60 {
            0..5 => Self::Under5Minutes,
            5..30 => Self::Under30Minutes,
            30..120 => Self::Under2Hours,
            120..240 => Self::Under4Hours,
            _ => Self::Over4Hours,
        }
    }
}

impl Installation {
    /// A new one from the system's random numbers; nothing about the device goes into it.
    pub fn random() -> Result<Self, getrandom::Error> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl From<[u8; 16]> for Installation {
    fn from(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for Installation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// Keeps the number out of logs that print a report.
impl fmt::Debug for Installation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Installation(..)")
    }
}

impl TryFrom<String> for Installation {
    type Error = Invalid;

    fn try_from(text: String) -> Result<Self, Invalid> {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        let mut bytes = [0; 16];
        if text.len() != 32 {
            return Err(Invalid("installation"));
        }
        for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
            let (Some(high), Some(low)) = (digit(pair[0]), digit(pair[1])) else { return Err(Invalid("installation")) };
            *byte = high << 4 | low;
        }
        Ok(Self(bytes))
    }
}

impl From<Installation> for String {
    fn from(value: Installation) -> Self {
        value.to_string()
    }
}

impl Day {
    pub fn today() -> Self {
        Self(OffsetDateTime::now_utc().date())
    }

    /// Days from this one to `later`; negative when `later` is before it.
    pub fn until(self, later: Self) -> i64 {
        i64::from(later.0.to_julian_day()) - i64::from(self.0.to_julian_day())
    }

    /// The day `days` after this one, or before it when negative.
    pub fn plus(self, days: i64) -> Self {
        Self(self.0.saturating_add(time::Duration::days(days)))
    }
}

impl FromStr for Day {
    type Err = Invalid;

    fn from_str(text: &str) -> Result<Self, Invalid> {
        let day = Date::parse(text, &Iso8601::DATE).map(Self).map_err(|_| Invalid("day"))?;
        // ISO 8601 Has Other Spellings of a Date; One Day Has One Here.
        if day.to_string() == text { Ok(day) } else { Err(Invalid("day")) }
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl TryFrom<String> for Day {
    type Error = Invalid;

    fn try_from(text: String) -> Result<Self, Invalid> {
        text.parse()
    }
}

impl From<Day> for String {
    fn from(value: Day) -> Self {
        value.to_string()
    }
}

impl Version {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Version {
    type Error = Invalid;

    fn try_from(text: String) -> Result<Self, Invalid> {
        let number = |part: &str| (1..=5).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit());
        if text.split('.').count() == 3 && text.split('.').all(number) { Ok(Self(text)) } else { Err(Invalid("version")) }
    }
}

/// Reads a release number, leaving out a pre-release or build suffix.
impl FromStr for Version {
    type Err = Invalid;

    fn from_str(text: &str) -> Result<Self, Invalid> {
        text.split(['-', '+']).next().unwrap_or_default().to_owned().try_into()
    }
}

impl From<Version> for String {
    fn from(value: Version) -> Self {
        value.0
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"{"schema":1,"app":"dokime","installation":"000102030405060708090a0b0c0d0e0f","days":[{"day":"2027-01-10","version":"0.1.30","active_time":"5m_to_30m","count":2}]}"#;

    fn refused(from: &str, to: &str) -> bool {
        let text = REPORT.replace(from, to);
        assert_ne!(text, REPORT);
        let today = "2027-01-10".parse().unwrap();
        serde_json::from_str::<Report>(&text).map_or(true, |report| report.validate(today).is_err())
    }

    #[test]
    fn a_report_has_one_spelling() {
        let report: Report = serde_json::from_str(REPORT).unwrap();
        report.validate("2027-01-10".parse().unwrap()).unwrap();
        assert_eq!(serde_json::to_string(&report).unwrap(), REPORT);
        assert!(!format!("{report:?}").contains("0001"));
    }

    #[test]
    fn nothing_outside_the_schema_is_accepted() {
        for (from, to) in [
            (r#""count":2"#, r#""count":2,"path":"C:/work""#),
            (r#""days""#, r#""user":"someone","days""#),
            ("dokime", "other"),
            ("0.1.30", "0.1.30-my-machine"),
            ("0.1.30", "0.1"),
            ("5m_to_30m", "17 minutes"),
            ("2027-01-10", "2027-W01-7"),
            ("2027-01-10", "2026-12-01"),
            ("2027-01-10", "2027-01-12"),
            ("000102", "00010G"),
            (r#""count":2"#, r#""count":1001"#),
            (r#""count":2"#, r#""count":"2""#),
            (r#""schema":1"#, r#""schema":2"#),
            (r#"{"day":"2027-01-10","version":"0.1.30","active_time":"5m_to_30m","count":2}"#, ""),
        ] {
            assert!(refused(from, to), "{to}");
        }
    }

    #[test]
    fn active_time_is_coarse() {
        let bucket = |minutes: u64| ActiveTime::from(Duration::from_secs(minutes * 60));
        assert_eq!([0, 4, 5, 29, 30, 119, 120, 240].map(bucket).map(|b| b as u8), [0, 0, 1, 1, 2, 2, 3, 4]);
    }
}
