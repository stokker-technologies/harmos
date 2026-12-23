/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Transfer Operations for the Host and Guest.

/* === Modules === */

pub mod download;
pub mod files;
pub mod hash;
pub mod put;
pub mod store;
pub mod take;
pub mod upload;
pub mod uploads;

/* === Re-Exports === */

pub use download::Download;
pub use files::{FilesHash, FilesRead};
pub use hash::Hash;
pub use put::Put;
pub use store::Store;
pub use take::Take;
pub use upload::Upload;
pub use uploads::{UploadsAppend, UploadsCreate, UploadsDelete, UploadsGet, UploadsPublish, UploadsResume};

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use harmos_operations::execution::operations::{Catalog, OperationFactory};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub fn transfers_catalog() -> Catalog {
    Catalog {
        name: "schematic.transfers",
        operations: vec![
            OperationFactory::protobuf::<Upload>().expect("Upload declaration"),
            OperationFactory::protobuf::<Download>().expect("Download declaration"),
            OperationFactory::protobuf::<Put>().expect("Put declaration"),
            OperationFactory::protobuf::<Take>().expect("Take declaration"),
            OperationFactory::protobuf::<FilesHash>().expect("FilesHash declaration"),
            OperationFactory::protobuf::<Hash>().expect("Hash declaration"),
        ],
        ..Default::default()
    }
}

pub fn files_catalog() -> Catalog {
    Catalog {
        name: "schematic.files",
        operations: vec![
            OperationFactory::protobuf::<FilesHash>().expect("FilesHash declaration"),
            OperationFactory::protobuf::<FilesRead>().expect("FilesRead declaration"),
            OperationFactory::protobuf::<UploadsCreate>().expect("UploadsCreate declaration"),
            OperationFactory::protobuf::<UploadsGet>().expect("UploadsGet declaration"),
            OperationFactory::protobuf::<UploadsResume>().expect("UploadsResume declaration"),
            OperationFactory::protobuf::<UploadsAppend>().expect("UploadsAppend declaration"),
            OperationFactory::protobuf::<UploadsPublish>().expect("UploadsPublish declaration"),
            OperationFactory::protobuf::<UploadsDelete>().expect("UploadsDelete declaration"),
        ],
        ..Default::default()
    }
}

/* === Private Functions === */

/* === Tests === */
