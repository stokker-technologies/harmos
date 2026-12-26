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

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports
use crate::error::SchematicError;
use crate::state::{NetId, Point, Schematic};
use harmos_runtime::{state::Invertible, state::Transaction};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos_runtime::Described, Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ApplyRoute {
    pub net: NetId,
    pub points: Vec<Point>,
}
impl ApplyRoute {
    pub const ENTRY: harmos_runtime::state::TransactionEntry<Schematic, Self> = harmos_runtime::state::TransactionEntry {
        undo: harmos_runtime::state::Undo::inverse::<Self>(),
        ..harmos_runtime::state::TransactionEntry::new("net.route")
    };
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Transaction<Schematic> for ApplyRoute {
    type Error = SchematicError;

    fn check(&self, schematic: &Schematic) -> Result<(), Self::Error> {
        schematic.require_net(self.net)?;
        // Check / Number of Points
        let number_ok = self.points.len() != 1;

        // Check / Orthogonal Segments
        let segments_ok = self.points.windows(2).all(|pair| {
            let horizontal = pair[0].y == pair[1].y;
            let vertical = pair[0].x == pair[1].x;
            horizontal || vertical
        });
        if !(number_ok && segments_ok) {
            return Err(SchematicError::InvalidRoute);
        }
        Ok(())
    }

    fn apply(&self, schematic: &mut Schematic) {
        schematic.net_mut(self.net).route = self.points.clone();
    }
}

impl Invertible<Schematic> for ApplyRoute {
    type Inverse = Self;

    fn inverse(&self, before: &Schematic) -> Self::Inverse {
        Self {
            net: self.net,
            points: before.net(self.net).route.clone(),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
