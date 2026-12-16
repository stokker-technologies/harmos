/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Physical Storage Layout Contract

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::num::NonZeroU32;

// Third Party Imports
use sha2::{Digest, Sha256};

// Local Imports
use crate::Identifier;
use crate::backend::StorageFuture;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The Physical Layout a Backend Owner Writes and the Oldest Layout It Can Still Upgrade.
/// Versions Are Owned by the Backend; They Move Independently of Stored Type Revisions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageFormat {
    pub id: Identifier,
    pub version: NonZeroU32,
    pub minimum: NonZeroU32,
}

/// A Stable Digest of One Layout Version, Locked per Release by Layout Conformance.
/// The Backend Chooses What It Covers, Such as a Normalised SQL Schema.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayoutFingerprint(pub [u8; 32]);

/// A Root the Backend Could Not Open Without Losing or Misreading Data. The Root Is Untouched.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("storage format `{format}` refused layout {found:?} ({reason}); this build writes {version} and upgrades from {minimum}")]
pub struct Incompatible {
    pub format: Identifier,
    pub found: Option<u32>,
    pub minimum: NonZeroU32,
    pub version: NonZeroU32,
    pub reason: IncompatibleReason,
}

/* === Enums === */

/// How a Backend Owner Opened Its Root. Upgrades Complete Atomically Before This Is Reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenOutcome {
    Current,
    Upgraded { from: NonZeroU32, to: NonZeroU32 },
    Refused(Incompatible),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncompatibleReason {
    /// Written by a Newer Layout This Build Does Not Know.
    Newer,
    /// Older Than the Oldest Layout This Build Upgrades.
    TooOld,
    /// Not a Root of This Format.
    Unrecognized,
    /// A Requested Downgrade Has No Declared Step.
    Irreversible,
}

/* === Traits === */

/// Layout Contract Shared by Primary and Recovery Backends. Every Backend Declares Its Format;
/// How It Migrates Between Versions Is the Backend's Own Detail.
pub trait StorageLayout: Send + Sync + 'static {
    fn format(&self) -> StorageFormat;

    /// The Outcome of the Open That Produced This Owner.
    fn open_outcome(&self) -> OpenOutcome;

    /// Digest of the Layout as Written Now; Fresh and Upgraded Roots of One Version Must Match.
    fn layout_fingerprint(&self) -> StorageFuture<'_, LayoutFingerprint>;

    /// Atomically Rewrite the Root to an Older Layout Before an Older Build Opens It.
    /// Backends Without Declared Down Steps Refuse With an `Irreversible` Incompatibility.
    fn downgrade(&self, to: NonZeroU32) -> StorageFuture<'_, ()> {
        let format = self.format();
        Box::pin(async move {
            OpenOutcome::Refused(Incompatible {
                found: Some(to.get()),
                minimum: format.minimum,
                version: format.version,
                format: format.id,
                reason: IncompatibleReason::Irreversible,
            })
            .check()
        })
    }
}

/* === Implementations === */

impl StorageFormat {
    /// The Outcome for a Root Stamped With `found`, Before Any Upgrade Runs.
    pub fn classify(&self, found: Option<u32>) -> Result<Option<NonZeroU32>, Incompatible> {
        let refuse = |reason| Incompatible {
            format: self.id.clone(),
            found,
            minimum: self.minimum,
            version: self.version,
            reason,
        };
        match found.and_then(NonZeroU32::new) {
            None => Err(refuse(IncompatibleReason::Unrecognized)),
            Some(found) if found > self.version => Err(refuse(IncompatibleReason::Newer)),
            Some(found) if found < self.minimum => Err(refuse(IncompatibleReason::TooOld)),
            Some(found) if found == self.version => Ok(None),
            Some(found) => Ok(Some(found)),
        }
    }

    pub fn validate(&self) -> crate::Result<()> {
        if self.minimum > self.version {
            return Err(crate::Error::InvalidInput {
                field: "storage format",
                reason: "the minimum upgradable layout exceeds the current layout",
            });
        }
        Ok(())
    }
}

impl LayoutFingerprint {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.strip_prefix("sha256:")?;
        if hex.len() != 64 {
            return None;
        }
        let mut digest = [0u8; 32];
        for (index, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hex.get(index * 2..index * 2 + 2)?, 16).ok()?;
        }
        Some(Self(digest))
    }
}

impl fmt::Display for LayoutFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("sha256:")?;
        self.0.iter().try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

impl fmt::Debug for LayoutFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl fmt::Display for IncompatibleReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Newer => "written by a newer layout",
            Self::TooOld => "older than the oldest upgradable layout",
            Self::Unrecognized => "not a root of this format",
            Self::Irreversible => "no declared downgrade",
        })
    }
}

impl OpenOutcome {
    /// Refuse Opening Without Touching the Root.
    pub fn check(&self) -> crate::Result<()> {
        match self {
            Self::Refused(incompatible) => {
                Err(crate::Error::backend("open storage", crate::BackendFailure::Permanent, incompatible.clone()))
            }
            Self::Current | Self::Upgraded { .. } => Ok(()),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn format() -> StorageFormat {
        StorageFormat {
            id: Identifier::new("acme.sqlite").unwrap(),
            version: NonZeroU32::new(10).unwrap(),
            minimum: NonZeroU32::new(8).unwrap(),
        }
    }

    #[test]
    fn classify_upgrades_only_inside_the_declared_range() {
        let format = format();
        assert_eq!(format.classify(Some(10)), Ok(None));
        assert_eq!(format.classify(Some(9)), Ok(NonZeroU32::new(9)));
        assert_eq!(format.classify(Some(11)).unwrap_err().reason, IncompatibleReason::Newer);
        assert_eq!(format.classify(Some(7)).unwrap_err().reason, IncompatibleReason::TooOld);
        assert_eq!(format.classify(None).unwrap_err().reason, IncompatibleReason::Unrecognized);
        assert_eq!(format.classify(Some(0)).unwrap_err().reason, IncompatibleReason::Unrecognized);
    }

    #[test]
    fn fingerprints_round_trip_through_text() {
        let fingerprint = LayoutFingerprint::of(b"layout");
        assert_eq!(LayoutFingerprint::parse(&fingerprint.to_string()), Some(fingerprint));
        assert_eq!(LayoutFingerprint::parse("sha256:00"), None);
    }

    #[test]
    fn refused_outcomes_keep_the_incompatibility() {
        let refusal = format().classify(Some(11)).unwrap_err();
        let error = OpenOutcome::Refused(refusal.clone()).check().unwrap_err();
        let crate::Error::Backend { source, .. } = error else { panic!("refusal is a backend failure") };
        assert_eq!(source.downcast_ref::<Incompatible>(), Some(&refusal));
    }
}
