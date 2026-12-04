/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Sources Reach Plugin File Services Through the Host's Operation Registry.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io;
use std::sync::Arc;

// Third Party Imports
use prost::Message;

// Local Imports
use crate::operations::OperationManager;
use crate::{Application, Error, Result, Runtime};
use harmos_protocol::plugin::{FilesListRequest, FilesListResponse, FilesReadRequest, FilesReadResponse};
use harmos_protocol::source::{FILES_LIST, FILES_READ};
use harmos_storage::sources::{Credentials, PluginFiles, SourceFile, Sources};
use harmos_storage::{BackendFailure, StorageFuture};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Calls a Plugin's Protected File Service as the Host.
struct Plugins(OperationManager);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<A: Application> Runtime<A> {
    /// Sources Reading Through This Runtime's Storage and Plugins; Products Build It Once After Storage Starts.
    pub fn sources(&self, credentials: Arc<dyn Credentials>) -> Result<Sources> {
        let storage = self.storage().ok_or(Error::NotReady { domain: "runtime storage" })?;
        Ok(Sources::new((**storage).clone(), credentials, Arc::new(Plugins(self.operations.clone()))))
    }
}

impl PluginFiles for Plugins {
    fn list<'a>(&'a self, plugin: &'a str, root: &'a str, globs: &'a [String]) -> StorageFuture<'a, Vec<SourceFile>> {
        Box::pin(async move {
            let request = FilesListRequest { root: root.into(), globs: globs.to_vec() };
            Ok(self.call::<FilesListResponse>(plugin, FILES_LIST, request.encode_to_vec()).await?.files)
        })
    }

    fn read<'a>(&'a self, plugin: &'a str, path: &'a str, offset: u64, length: u64) -> StorageFuture<'a, Vec<u8>> {
        Box::pin(async move {
            let request = FilesReadRequest { path: path.into(), offset, length };
            Ok(self.call::<FilesReadResponse>(plugin, FILES_READ, request.encode_to_vec()).await?.data)
        })
    }
}

impl Plugins {
    async fn call<R: Message + Default>(&self, plugin: &str, operation: &str, payload: Vec<u8>) -> harmos_storage::Result<R> {
        let id = format!("{plugin}.{operation}");
        if self.0.definition(&id).is_err() {
            let action =
                format!("Read Files of Plugin {plugin}: It Serves No {id}; Rebuild It With an SDK That Serves the Built-In File Service");
            return Err(harmos_storage::Error::backend("plugin source", BackendFailure::Unsupported, io::Error::other(action)));
        }
        let reply = self.0.call_encoded(&id, payload).await.map_err(|error| harmos_storage::Error::OperationFailed {
            operation: id.clone(),
            source: Arc::new(error),
        })?;
        R::decode(reply.as_slice()).map_err(|error| harmos_storage::Error::backend("plugin source", BackendFailure::Corrupt, error))
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
