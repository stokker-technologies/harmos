/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Client Calls a Public Plugin Through the Host

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{num::NonZeroUsize, time::Duration};

// Third Party Imports

// Local Imports
use super::{invoke_support::*, support};
use harmos_conformance::host::invocations_client::InvocationsClient;
use harmos_protocol::host::InvocationsCreateRequest;
use harmos_protocol::host::TimeGetRequest;
use harmos_protocol::host::TimeGetResponse;
use harmos_protocol::plugin::InstanceGetRequest;
use harmos_protocol::plugin::instance_client::InstanceClient;
use harmos_runtime::plugin::grpc::Placement;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[tokio::test]
async fn client_invokes_public_plugin_through_the_host_and_protected_is_refused() {
    // Admit a Plugin and the Generic Client Service on the Same Host.
    let host = HostFixture::new().await;
    host.runtime.operations.register_catalog(harmos_conformance::product::catalog(), Default::default()).await.unwrap();
    let control = harmos_operations::execution::operations::OperationFactory::protobuf::<super::protected_builtin::Control>().unwrap();
    let control_contract = control.contract().unwrap();
    host.runtime.register_batch(harmos_runtime::operations::Registration::new(Default::default()).entry(control)).await.unwrap();
    let plugin = host.sdk("provider").await;
    let plugin = host.runtime.attach_grpc(Placement::Remote(plugin.address.clone()), support::settings()).await.unwrap();
    let listener = host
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
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{}", listener.local_addr())).unwrap().connect().await.unwrap();
    let mut client = InvocationsClient::new(channel.clone());

    let activation = plugin.activation().unwrap();

    // Public Operations Are Invoked Through the Host Registry.
    let operation = activation
        .description
        .declarations
        .as_ref()
        .unwrap()
        .operations
        .iter()
        .find(|operation| operation.id == "fixture.plugin.v1.Steps/Execute")
        .unwrap();
    let input = payload(b"client request");
    let response = client
        .create(InvocationsCreateRequest {
            operation: operation.id.clone(),
            fingerprint: operation.fingerprint.clone(),
            payload: input.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response.payload, input);

    // Neither a Matching Fingerprint nor the Client Carrier Broadens Protected Visibility.
    let operation = activation
        .description
        .declarations
        .as_ref()
        .unwrap()
        .operations
        .iter()
        .find(|operation| operation.id == "fixture.plugin.v1.Lifecycle/Initialize")
        .unwrap();
    let error = client
        .create(InvocationsCreateRequest {
            operation: operation.id.clone(),
            fingerprint: operation.fingerprint.clone(),
            payload: payload(b"refused"),
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("fixture.plugin.v1.Lifecycle/Initialize"));
    // The Same Client Cannot Reach a Protected Host Built-In.
    let error = client
        .create(InvocationsCreateRequest {
            operation: "fixture.control".into(),
            fingerprint: control_contract.fingerprint().0.to_vec(),
            payload: Vec::new(),
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("fixture.control"));

    // The Client Uses Shared Host Operations And Cannot Connect To A Plugin Instance.
    let mut instance = InstanceClient::new(channel.clone());
    let error = instance.get(InstanceGetRequest { revision: 1, ..Default::default() }).await.unwrap_err();
    assert_eq!(error.code(), tonic::Code::Unimplemented);
    let mut context = tonic::client::Grpc::new(channel);
    context.ready().await.unwrap();
    let result: Result<tonic::Response<TimeGetResponse>, tonic::Status> = context
        .unary(
            tonic::Request::new(TimeGetRequest {}),
            tonic::codegen::http::uri::PathAndQuery::from_static("/harmos.host.v1.Time/Get"),
            tonic_prost::ProstCodec::default(),
        )
        .await;
    assert_eq!(result.unwrap_err().code(), tonic::Code::Unimplemented);
    drop(listener);
    host.runtime.stop().await.unwrap();
}
