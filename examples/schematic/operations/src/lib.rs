/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Generated Native Operation Handlers.

/* === Modules === */

pub mod directories;
pub mod schematic;
pub mod transfer;

pub use schematic_protocol as protocol;

mod error;

/* === Re-Exports === */

pub use error::Error;

pub use directories::list_directories::ListDirectories;
pub use schematic::analyze::AnalyzeSchematic;
pub use schematic::exchange::AnalyzeExchange;
pub use schematic::propose::ProposeRoute;
pub use schematic::upload::AnalyzeUpload;
pub use schematic::validate::ValidateSchematic;

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use harmos_operations::execution::operations::{Catalog, Contract, ContractError, OperationFactory};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub fn operations_catalog() -> Catalog {
    Catalog {
        name: "schematic.operations",
        operations: vec![
            OperationFactory::protobuf::<ValidateSchematic>().expect("ValidateSchematic declaration"),
            OperationFactory::protobuf::<ProposeRoute>().expect("ProposeRoute declaration"),
            OperationFactory::protobuf::<AnalyzeSchematic>().expect("AnalyzeSchematic declaration"),
        ],
        ..Default::default()
    }
}

pub fn native_catalog() -> Catalog {
    let mut catalog = operations_catalog();
    catalog.name = "schematic.native";
    catalog.operations.extend([
        OperationFactory::protobuf::<ListDirectories>().expect("ListDirectories declaration"),
        OperationFactory::protobuf::<AnalyzeUpload>().expect("AnalyzeUpload declaration"),
        OperationFactory::protobuf::<AnalyzeExchange>().expect("AnalyzeExchange declaration"),
    ]);
    catalog
}

pub fn native_contracts() -> Result<Vec<Contract>, ContractError> {
    native_catalog().contracts()
}

/* === Private Functions === */

/* === Tests === */
