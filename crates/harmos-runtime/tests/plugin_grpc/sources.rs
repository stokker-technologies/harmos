/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A Plugin's Built-In File Service Serves Sources to Its Host Only.

/* === Modules === */

#[path = "../../../harmos-storage/tests/support/sources.rs"]
mod story;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{num::NonZeroUsize, sync::Arc, time::Duration};

// Third Party Imports
use harmos::sdk::plugin::Plugin;

// Local Imports
use super::{invoke_support::*, support};
use harmos_conformance::host::invocations_client::InvocationsClient;
use harmos_protocol::host::InvocationsCreateRequest;
use harmos_runtime::plugin::grpc::Placement;
use harmos_runtime::storage::StorageFuture;
use harmos_runtime::storage::sources::{Credential, Credentials, Source};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(crate) struct NoSecrets;

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Credentials for NoSecrets {
    fn resolve<'a>(&'a self, _: &'a str, _: &'a str) -> StorageFuture<'a, Credential> {
        unreachable!("plugin sources resolve no secrets")
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[tokio::test]
async fn plugin_sources_read_through_the_file_service_a_client_cannot_call() {
    // Attach an SDK Plugin That Registers Nothing but Serves Its Files
    let host = HostFixture::new().await;
    let mut listener = Plugin::new("reader", "1.0.0", |_| Ok(())).unwrap().start("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.address());
    let plugin = host.runtime.attach_grpc(Placement::Remote(address), support::settings()).await.unwrap();

    // The Host Selects, Reads and Follows Files on the Plugin's Machine
    let directory = tempfile::tempdir().unwrap();
    let sources = host.runtime.sources(Arc::new(NoSecrets), Default::default()).unwrap();
    story::story(&sources, "reader", Source::plugin(directory.path().to_str().unwrap()), directory.path()).await;

    // A Client Holding the Exact Contract Is Refused the Protected Read
    host.runtime.operations.register_catalog(harmos_conformance::product::catalog(), Default::default()).await.unwrap();
    let declarations = plugin.activation().unwrap().description.declarations.clone().unwrap();
    let read = declarations.operations.iter().find(|operation| operation.id == "reader.files.read").unwrap();
    let grpc = host
        .runtime
        .grpc()
        .attach(harmos_runtime::grpc::Settings {
            operations: Default::default(),
            reflection: false,
            address: "127.0.0.1:0".parse().unwrap(),
            tls: None,
            connections: NonZeroUsize::new(4).unwrap(),
            calls_per_connection: NonZeroUsize::new(8).unwrap(),
            request_timeout: Duration::from_secs(2),
            shutdown_timeout: Duration::from_secs(2),
            web: None,
        })
        .await
        .unwrap();
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{}", grpc.local_addr())).unwrap().connect().await.unwrap();
    let request = InvocationsCreateRequest {
        operation: read.id.clone(),
        fingerprint: read.fingerprint.clone(),
        payload: payload(b"refused"),
    };
    let error = InvocationsClient::new(channel).create(request).await.unwrap_err();
    assert!(error.to_string().contains("reader.files.read"), "{error}");
    drop(grpc);
    listener.close().await.unwrap();
    host.runtime.stop().await.unwrap();
}
