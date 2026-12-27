/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Unary Contracts Shared by the Native Plugin and Its Host.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use harmos::sdk::plugin::{Registrar, Registration};

use harmos::sdk::plugin::HostOperation;

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports

// Local Imports
use harmos::sdk::plugin::{Context, Operation, Plugin};
use harmos::sdk::{Error, OperationRequest, Result, Visibility};
use schematic_protocol::Point;

use harmos::sdk::setting_value::Value;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

use schematic_protocol::plugin::{
    SchematicListDirectoriesRequest, SchematicListDirectoriesResponse, SchematicProposeRouteRequest, SchematicProposeRouteResponse,
    SchematicValidateRequest, SchematicValidateResponse,
};

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub fn plugin(directory: PathBuf) -> Plugin {
    Plugin::new("schematic", env!("CARGO_PKG_VERSION"), |ctx| ctx.register(catalog(directory))).expect("Register Plugin Declarations")
}

pub fn catalog(directory: PathBuf) -> impl Registration {
    let validate = Operation::new(SchematicValidateRequest::ID, Visibility::Public, validate);
    let route = Operation::new(SchematicProposeRouteRequest::ID, Visibility::Public, route);
    let directories = Operation::new(
        SchematicListDirectoriesRequest::ID,
        Visibility::Public,
        async move |_: &Context, _: SchematicListDirectoriesRequest| {
            let entries = std::fs::read_dir(&directory)?;
            let mut directories = Vec::new();
            for entry in entries {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    let name = entry
                        .file_name()
                        .into_string()
                        .map_err(|_| Error::Invalid("List SchematicListDirectoriesResponse: Name Is Not UTF-8".into()))?;
                    directories.push(name);
                }
            }
            directories.sort();
            Ok(SchematicListDirectoriesResponse { directories })
        },
    );
    move |ctx: &mut Registrar<'_>| {
        ctx.register(schematic_protocol::settings_declarations())?;
        ctx.register(HostOperation::PluginsSettingsList)?;
        ctx.register(validate)?;
        ctx.register(route)?;
        ctx.register(directories)?;
        Ok(())
    }
}

/* === Private Functions === */

async fn validate(_: &Context, request: SchematicValidateRequest) -> Result<SchematicValidateResponse> {
    let schematic: schematic_domain::model::Snapshot =
        request.schematic.ok_or_else(|| Error::Invalid("Validate Schematic: Missing Snapshot".into()))?.into();
    Ok(SchematicValidateResponse { diagnostics: schematic.diagnostics() })
}

async fn route(context: &Context, request: SchematicProposeRouteRequest) -> Result<SchematicProposeRouteResponse> {
    let from = request.from.ok_or_else(|| Error::Invalid("Propose Route: Missing From Point".into()))?;
    let to = request.to.ok_or_else(|| Error::Invalid("Propose Route: Missing To Point".into()))?;
    let settings = context.host().plugins.settings.list().await?.value.ok_or_else(|| Error::Invalid("Route: Missing Settings".into()))?;
    let Some(Value::Flag(horizontal_first)) = settings.values.get("horizontal_first").and_then(|value| value.value.as_ref()) else {
        return Err(Error::Invalid("Route: Missing Horizontal First Flag".into()));
    };
    let corner = if *horizontal_first { Point { x: to.x, y: from.y } } else { Point { x: from.x, y: to.y } };
    let mut points = vec![from, corner, to];
    points.dedup();
    Ok(SchematicProposeRouteResponse { points })
}

/* === Tests === */
