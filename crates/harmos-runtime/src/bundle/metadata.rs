/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::borrow::Cow;
use std::fmt;
// Third Party Imports
use serde::de::{IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
// Local Imports
use super::{Error, Limits};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Files;

struct Registrations;

/// Counts Read Without Decoding File Entries, Bounded by the Manifest Byte Limit.
struct Counts {
    files: usize,

    /// The Executable File Declaring the Most Registrations.
    registrations: Option<(String, usize)>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<'de> Visitor<'de> for Files {
    type Value = Counts;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a file array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Counts, A::Error> {
        #[derive(Deserialize)]
        struct File<'a> {
            #[serde(borrow)]
            path: Cow<'a, str>,

            #[serde(borrow)]
            executable: Option<&'a RawValue>,
        }
        #[derive(Deserialize)]
        struct Executable<'a> {
            #[serde(borrow)]
            registrations: &'a RawValue,
        }
        let mut counts = Counts { files: 0, registrations: None };
        while let Some(raw) = sequence.next_element::<&'de RawValue>()? {
            counts.files += 1;
            let file: File<'_> = serde_json::from_str(raw.get()).map_err(serde::de::Error::custom)?;
            if let Some(raw) = file.executable {
                let executable: Executable<'_> = serde_json::from_str(raw.get()).map_err(serde::de::Error::custom)?;
                let mut json = serde_json::Deserializer::from_str(executable.registrations.get());
                let count = json.deserialize_seq(Registrations).map_err(serde::de::Error::custom)?;
                json.end().map_err(serde::de::Error::custom)?;
                if counts.registrations.as_ref().is_none_or(|(_, most)| count > *most) {
                    counts.registrations = Some((file.path.into_owned(), count));
                }
            }
        }
        Ok(counts)
    }
}

impl<'de> Visitor<'de> for Registrations {
    type Value = usize;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a registration array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<usize, A::Error> {
        let mut count = 0usize;
        while sequence.next_element::<IgnoredAny>()?.is_some() {
            count += 1;
        }
        Ok(count)
    }
}

/* === Public Functions === */

/// Refuse File and Registration Counts Before the Full Manifest Allocates Them.
pub(super) fn preflight(bytes: &[u8], limits: Limits) -> Result<(), Error> {
    #[derive(Deserialize)]
    struct Manifest<'a> {
        #[serde(borrow)]
        files: &'a RawValue,
    }
    let manifest: Manifest<'_> = serde_json::from_slice(bytes)?;
    let mut json = serde_json::Deserializer::from_str(manifest.files.get());
    let counts = json.deserialize_seq(Files)?;
    json.end()?;
    if counts.files > limits.files {
        return Err(Error::FileCount { count: counts.files, limit: limits.files });
    }
    match counts.registrations {
        Some((path, count)) if count > limits.registrations => Err(Error::RegistrationCount { path, count, limit: limits.registrations }),
        _ => Ok(()),
    }
}

/* === Private Functions === */

/* === Tests === */
