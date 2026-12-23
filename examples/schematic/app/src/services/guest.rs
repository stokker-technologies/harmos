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
use std::sync::Arc;

// Third Party Imports

// Local Imports
use crate::app::{Runtime, SchematicEditor};
use harmos_runtime::Identifier;
use harmos_runtime::config::PluginSettings;
use harmos_runtime::guest::{Host, Loaded};
use harmos_runtime::operations::{Catalog, OperationFactory};

/* === Constants === */

pub const NAME: &str = "schematic";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub async fn start(runtime: &Runtime, loaded: Loaded<SchematicEditor>) -> harmos_runtime::Result<()> {
    if loaded.declaration().id != NAME {
        return Err(harmos_runtime::Error::InvalidInput {
            field: "schematic tools artifact",
            reason: "the inspected component has a different owner",
        });
    }
    // Keep Operation Streaming in the Host
    let resources = runtime.operations.context().resource::<schematic_operations::schematic::upload::AnalysisResources>()?;
    let streams = runtime.streams.clone();
    resources.progress.get_or_init(|| Arc::new(move |row| streams.publish(row)));
    runtime
        .register_catalog(
            Catalog {
                operations: vec![
                    OperationFactory::protobuf::<schematic_operations::AnalyzeSchematic>().expect("AnalyzeSchematic declaration"),
                    OperationFactory::protobuf::<schematic_operations::AnalyzeUpload>().expect("AnalyzeUpload declaration"),
                    OperationFactory::protobuf::<schematic_operations::AnalyzeExchange>().expect("AnalyzeExchange declaration"),
                    OperationFactory::protobuf::<schematic_operations::transfer::Upload>().expect("Upload declaration"),
                    OperationFactory::protobuf::<schematic_operations::transfer::Download>().expect("Download declaration"),
                    OperationFactory::protobuf::<schematic_operations::transfer::Put>().expect("Put declaration"),
                    OperationFactory::protobuf::<schematic_operations::transfer::Take>().expect("Take declaration"),
                ],
                ..Default::default()
            },
            harmos_runtime::operations::Lane::default(),
        )
        .await?;

    runtime
        .plugin
        .register_guest(
            loaded,
            PluginSettings {
                configuration: b"null".to_vec(),
                host_operations: [Identifier::new("harmos.plugin.v1.plugins.Settings/List").unwrap()].into_iter().collect(),
                ..PluginSettings::default()
            },
            harmos_runtime::operations::Lane::default(),
        )
        .await?;
    runtime.plugin.initialize().await
}

pub fn load(runtime: &Runtime, component: &[u8]) -> Result<Loaded<SchematicEditor>, harmos_runtime::guest::Error> {
    let host = Host::new(runtime)?;
    host.load(component)
}

/* === Private Functions === */

/* === Tests === */
