/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Storage Commands for Product Command Lines.
//!
//! A product opens its own backends (Harmos does not know how to find a product's root) and
//! passes them here: `status` reports each layout and how it opened, which also performs and
//! reports any upgrade, and `downgrade` rewrites one layout for an older build.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::num::NonZeroU32;

// Third Party Imports

// Local Imports
use crate::{Error, LayoutFingerprint, OpenOutcome, Result, StorageBackends, StorageFormat, StorageLayout};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutStatus {
    pub format: StorageFormat,
    pub outcome: OpenOutcome,
    pub fingerprint: LayoutFingerprint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageStatus {
    pub primary: LayoutStatus,
    pub recovery: LayoutStatus,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl fmt::Display for LayoutStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let StorageFormat { id, version, minimum } = &self.format;
        let outcome = match &self.outcome {
            OpenOutcome::Current => "current".to_owned(),
            OpenOutcome::Upgraded { from, to } => format!("upgraded {from} -> {to}"),
            OpenOutcome::Refused(refusal) => format!("refused: {refusal}"),
        };
        write!(formatter, "{id} layout {version} (upgrades from {minimum}), {outcome}, {}", self.fingerprint)
    }
}

impl fmt::Display for StorageStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "primary:  {}", self.primary)?;
        write!(formatter, "recovery: {}", self.recovery)
    }
}

/* === Public Functions === */

/// Report Both Layouts of Opened Backends; Opening Already Applied or Refused Any Upgrade.
pub async fn status(backends: &StorageBackends) -> Result<StorageStatus> {
    Ok(StorageStatus {
        primary: layout(backends.primary.as_ref()).await?,
        recovery: layout(backends.state.as_ref()).await?,
    })
}

/// Rewrite One Layout to an Older Version, Before Installing the Older Build.
/// Run It With the Newer Build: Only It Knows the Down Steps.
pub async fn downgrade(layout: &dyn StorageLayout, to: NonZeroU32) -> Result<()> {
    let format = layout.format();
    if to >= format.version || to < format.minimum {
        return Err(Error::InvalidInput {
            field: "downgrade target",
            reason: "choose a layout between the minimum and the current version",
        });
    }
    layout.downgrade(to).await
}

/* === Private Functions === */

async fn layout(layout: &dyn StorageLayout) -> Result<LayoutStatus> {
    Ok(LayoutStatus {
        format: layout.format(),
        outcome: layout.open_outcome(),
        fingerprint: layout.layout_fingerprint().await?,
    })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use harmos_domain::Identifier;

    use super::*;
    use crate::memory::{Backend, RecoveryBackend};
    use crate::{IncompatibleReason, StoreHistory};

    fn history() -> StoreHistory {
        StoreHistory {
            store: Identifier::new("tools.test").unwrap(),
            epoch: Identifier::new("one").unwrap(),
        }
    }

    #[tokio::test]
    async fn status_reports_both_layouts() {
        let backends = StorageBackends {
            primary: Arc::new(Backend::new(history())),
            state: Arc::new(RecoveryBackend::new(history())),
        };
        let status = status(&backends).await.unwrap();
        assert_eq!(status.primary.format.id.as_str(), "harmos.memory");
        assert_eq!(status.recovery.format.id.as_str(), "harmos.memory.recovery");
        assert_eq!(status.primary.outcome, OpenOutcome::Current);
        let rendered = status.to_string();
        assert!(rendered.contains("harmos.memory layout 1 (upgrades from 1), current, sha256:"), "{rendered}");
    }

    #[tokio::test]
    async fn downgrade_refuses_targets_outside_the_supported_range() {
        let backend = Backend::new(history());
        let error = downgrade(&backend, NonZeroU32::MIN).await.unwrap_err();
        assert!(matches!(error, Error::InvalidInput { field: "downgrade target", .. }), "{error:?}");
    }

    #[tokio::test]
    async fn backends_without_down_steps_refuse_as_irreversible() {
        let error = StorageLayout::downgrade(&Backend::new(history()), NonZeroU32::MIN).await.unwrap_err();
        assert!(error.to_string().contains(&IncompatibleReason::Irreversible.to_string()), "{error}");
    }
}
