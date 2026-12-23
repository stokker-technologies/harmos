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
use std::path::Path;
use std::sync::Arc;
use std::{env, error, fs, io};

// Third Party Imports

// Local Imports
use crate::app::Runtime;
use harmos_packaging::bundle::{self, Identity, Source};
use harmos_protocol::host::{
    PluginState, PluginsDeleteRequest, PluginsGetRequest, PluginsWatchRequest, plugin_change::Kind, plugins_watch_response::Event,
};
use harmos_runtime::operations::{Catalog, Lane, OperationFactory};
use harmos_runtime::plugin::manager::{Install, InstallSource, Management, Manager};
use harmos_runtime::{Error, Result};
use schematic_operations::schematic::upload::AnalysisResources;
use schematic_operations::{AnalyzeExchange, AnalyzeSchematic, AnalyzeUpload, transfer};

/* === Constants === */

pub const NAME: &str = "schematic";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub struct Running {
    manager: Arc<Manager>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Running {
    pub async fn stop(self) -> Result<()> {
        let entry =
            self.manager.get(PluginsGetRequest { name: NAME.into(), at: None }).await.map_err(failed)?.entry.ok_or(Error::NotReady {
                domain: "Stop Schematic Plugin: Missing Entry",
            })?;
        self.manager
            .delete(PluginsDeleteRequest {
                name: NAME.into(),
                expected_revision: entry.revision,
            })
            .await
            .map_err(failed)?;
        Ok(())
    }
}

/* === Public Functions === */

pub async fn start(runtime: &Runtime, path: &Path, directory: &Path) -> Result<Running> {
    let executable = fs::canonicalize(path).map_err(failed)?;
    let directory = fs::canonicalize(directory).map_err(failed)?;

    // Keep Operation Streaming in the Host
    let resources = runtime.operations.context().resource::<AnalysisResources>()?;
    let streams = runtime.streams.clone();
    resources.progress.get_or_init(|| Arc::new(move |row| streams.publish(row)));
    runtime
        .register_catalog(
            Catalog {
                operations: vec![
                    OperationFactory::protobuf::<AnalyzeSchematic>().expect("AnalyzeSchematic declaration"),
                    OperationFactory::protobuf::<AnalyzeUpload>().expect("AnalyzeUpload declaration"),
                    OperationFactory::protobuf::<AnalyzeExchange>().expect("AnalyzeExchange declaration"),
                    OperationFactory::protobuf::<transfer::Upload>().expect("Upload declaration"),
                    OperationFactory::protobuf::<transfer::Download>().expect("Download declaration"),
                    OperationFactory::protobuf::<transfer::Put>().expect("Put declaration"),
                    OperationFactory::protobuf::<transfer::Take>().expect("Take declaration"),
                ],
                ..Default::default()
            },
            Lane::default(),
        )
        .await?;

    // Package the Sidecar for the Existing Managed Registry
    let bytes = fs::read(executable).map_err(failed)?;
    let program = format!("schematic-sidecar{}", env::consts::EXE_SUFFIX);
    let directory = directory.to_str().ok_or(Error::InvalidInput {
        field: "schematic directory",
        reason: "select a directory with a UTF-8 path",
    })?;
    let launch = vec![format!("./{program}"), directory.into()];
    let bundle = bundle::build(
        Identity {
            name: NAME.into(),
            version: env!("CARGO_PKG_VERSION").parse().map_err(failed)?,
            description: "Schematic Tools".into(),
            package: Default::default(),
        },
        &[Source {
            path: &program,
            bytes: &bytes,
            executable: None,
        }],
        Some(&launch),
        Default::default(),
    )
    .map_err(failed)?;

    // Let the Registry Own Launch, Settings and Process Settlement
    let manager = runtime.operations.context().resource::<Manager>()?;
    let mut watch = manager.watch(PluginsWatchRequest { name: Some(NAME.into()), at: None }).await.map_err(failed)?;
    manager
        .install(Install {
            name: NAME.into(),
            source: InstallSource::Bundle(bundle.bytes().to_vec()),
            enabled: true,
            origin: String::new(),
            settings: Default::default(),
        })
        .await
        .map_err(failed)?;
    loop {
        let response = watch.recv().await.ok_or(Error::NotReady {
            domain: "Start Schematic Plugin: Entry Watch Closed",
        })?;
        let entry = match response.event {
            Some(Event::Snapshot(snapshot)) => snapshot.entries.into_iter().find(|entry| entry.name == NAME),
            Some(Event::Change(change)) => match change.kind {
                Some(Kind::Entry(entry)) => Some(entry),
                _ => None,
            },
            _ => None,
        };
        let Some(entry) = entry else {
            continue;
        };
        if let Some(failure) = entry.failure {
            return Err(failed(io::Error::other(failure.message)));
        }
        if entry.state == PluginState::Ready as i32 {
            break;
        }
    }
    Ok(Running { manager })
}

/* === Private Functions === */

fn failed(source: impl error::Error + Send + Sync + 'static) -> Error {
    Error::OperationFailed {
        operation: "Manage Schematic Plugin".into(),
        source: Arc::new(source),
    }
}

/* === Tests === */
