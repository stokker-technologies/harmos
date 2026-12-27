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
use crate::state::{Point, Schematic, SymbolId};
use harmos::{state::Invertible, state::Transaction};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos::Described, Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct MoveSymbol {
    pub symbol: SymbolId,
    pub to: Point,
}
impl MoveSymbol {
    pub const ENTRY: harmos::state::TransactionEntry<Schematic, Self> = harmos::state::TransactionEntry {
        undo: harmos::state::Undo::inverse::<Self>(),
        ..harmos::state::TransactionEntry::new("symbol.move")
    };
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Transaction<Schematic> for MoveSymbol {
    type Error = SchematicError;

    fn check(&self, schematic: &Schematic) -> Result<(), Self::Error> {
        schematic.require_symbol(self.symbol)
    }

    fn apply(&self, schematic: &mut Schematic) {
        schematic.symbol_mut(self.symbol).position = self.to;
    }
}

impl Invertible<Schematic> for MoveSymbol {
    type Inverse = Self;

    fn inverse(&self, before: &Schematic) -> Self::Inverse {
        Self {
            symbol: self.symbol,
            to: before.symbol(self.symbol).position,
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
