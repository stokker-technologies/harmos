/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Generated SDK Client Journey

/* === Imports === */

// Standard Library Imports
use std::{num::NonZeroUsize, time::Duration};

// Third Party Imports
use tonic::transport::Endpoint;

// Local Imports
use super::{
    app::App,
    generated::{
        Echo, Watch,
        messages::{Reply, Request},
    },
};
use harmos::sdk::{Client, ClientSettings, client::Method};
use harmos_conformance::product::client::Root;
use harmos_protocol::model::StorageTransferSettings;
use harmos_runtime::operations::{
    ExecutionContext, Grpc, OperationPolicy, ProtobufInput, ProtobufOperation, ProtobufOutput, RetryPolicy, ServingError, Visibility,
};

/* === Constants === */

const POLICY: OperationPolicy = OperationPolicy {
    timeout: Duration::from_secs(30),
    attempt_timeout: Duration::from_secs(30),
    cancellation_timeout: Duration::from_secs(1),
    retries: RetryPolicy::Never,
};

/* === Structs === */

struct Collect;
struct Exchange;
struct Wait;

/* === Implementations === */

impl ProtobufOperation for Collect {
    type Request = Request;
    type Response = Reply;
    type Endpoints = ProtobufInput<Request>;
    const ID: &'static str = "generated.collect";
    const GRPC: Option<Grpc> = Some(Grpc {
        managed: true,
        ..Grpc::new("generated.host.v1", "Operations", "Collect")
    });
    const POLICY: OperationPolicy = POLICY;
    const VISIBILITY: Visibility = Visibility::Public;
    async fn run(_: ExecutionContext, request: Request, input: &Self::Endpoints) -> Result<Reply, ServingError> {
        let mut response = Reply {
            offset: request.offset,
            ..Default::default()
        };
        while let Some(item) = input.recv().await {
            response.offset += item.offset;
            response.samples.extend_from_slice(&item.samples);
        }
        Ok(response)
    }
}

impl ProtobufOperation for Exchange {
    type Request = Request;
    type Response = Reply;
    type Endpoints = (ProtobufInput<Request>, ProtobufOutput<Reply>);
    const ID: &'static str = "generated.exchange";
    const GRPC: Option<Grpc> = Some(Grpc {
        managed: true,
        ..Grpc::new("generated.host.v1", "Operations", "Exchange")
    });
    const POLICY: OperationPolicy = POLICY;
    const VISIBILITY: Visibility = Visibility::Public;
    async fn run(_: ExecutionContext, request: Request, endpoints: &Self::Endpoints) -> Result<Reply, ServingError> {
        let mut total = request.offset;
        while let Some(item) = endpoints.0.recv().await {
            total += item.offset;
            endpoints
                .1
                .send(Reply {
                    offset: item.offset * 2,
                    samples: item.samples.clone(),
                    ..Default::default()
                })
                .await
                .map_err(ServingError::Stream)?;
        }
        Ok(Reply { offset: total, ..Default::default() })
    }
}

impl ProtobufOperation for Wait {
    type Request = Request;
    type Response = Reply;
    type Endpoints = ProtobufOutput<Reply>;
    const ID: &'static str = "generated.wait";
    const GRPC: Option<Grpc> = Some(Grpc {
        managed: true,
        ..Grpc::new("generated.host.v1", "Operations", "Wait")
    });
    const POLICY: OperationPolicy = POLICY;
    const VISIBILITY: Visibility = Visibility::Public;
    async fn run(context: ExecutionContext, request: Request, output: &Self::Endpoints) -> Result<Reply, ServingError> {
        output
            .send(Reply {
                text: request.text.clone(),
                ..Default::default()
            })
            .await
            .map_err(ServingError::Stream)?;
        context.cancellation.cancelled().await;
        Ok(Reply {
            text: request.text,
            offset: request.offset,
            ..Default::default()
        })
    }
}

/* === Tests === */

#[tokio::test]
async fn generated_sdk_client_invokes_streams_and_settles_cancellation() {
    // Register The Application's Generated Contracts And Start Its Listener.
    let runtime = harmos_runtime::Runtime::<App>::start_with((), (), |_| {}).await.unwrap();
    runtime
        .operations
        .register_catalog(
            harmos_runtime::operations::Catalog {
                operations: vec![
                    harmos_runtime::operations::OperationFactory::protobuf::<harmos_operations::host::List>().unwrap(),
                    harmos_runtime::operations::OperationFactory::protobuf::<Echo>().unwrap(),
                    harmos_runtime::operations::OperationFactory::protobuf::<Watch>().unwrap(),
                    harmos_runtime::operations::OperationFactory::protobuf::<Collect>().unwrap(),
                    harmos_runtime::operations::OperationFactory::protobuf::<Exchange>().unwrap(),
                    harmos_runtime::operations::OperationFactory::protobuf::<Wait>().unwrap(),
                ],
                ..Default::default()
            },
            harmos_runtime::operations::Lane::default(),
        )
        .await
        .unwrap();
    runtime.operations.register_catalog(harmos_conformance::product::catalog(), Default::default()).await.unwrap();
    let attached = runtime
        .grpc()
        .attach(harmos_runtime::grpc::Settings {
            address: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        })
        .await
        .unwrap();
    let channel = Endpoint::from_shared(format!("http://{}", attached.local_addr())).unwrap().connect().await.unwrap();
    let settings = ClientSettings {
        transfer: StorageTransferSettings { chunk_bytes: Some(64 * 1024) },
        retained_bytes: NonZeroUsize::new(16 * 1024 * 1024).unwrap(),
        message_bytes: NonZeroUsize::new(128 * 1024).unwrap(),
        input_items: NonZeroUsize::new(1).unwrap(),
        input_bytes: NonZeroUsize::new(128 * 1024).unwrap(),
    };
    let client = Client::new(channel.clone(), settings).unwrap();

    // Discover And Bind The Exact Generated Application Types.
    let resources = Root::new(client.transport_handle());
    let page = resources.operations.list().await.unwrap();
    let contract =
        |id: &str| page.iter().filter_map(|operation| operation.contract.as_ref()).find(|operation| operation.id == id).unwrap().clone();
    let echo = Method::<Request, Reply>::new(contract("generated.echo")).unwrap();
    let watch = Method::<Request, Reply>::new(contract("generated.watch")).unwrap().with_output::<Reply>().unwrap();
    let collect = Method::<Request, Reply>::new(contract("generated.collect")).unwrap().with_input::<Request>().unwrap();
    let exchange = Method::<Request, Reply>::new(contract("generated.exchange"))
        .unwrap()
        .with_input::<Request>()
        .unwrap()
        .with_output::<Reply>()
        .unwrap();
    let wait = Method::<Request, Reply>::new(contract("generated.wait")).unwrap().with_output::<Reply>().unwrap();

    // Refuse Mismatched Generated Schemas And Fingerprints Before Invocation.
    assert!(Method::<Reply, Request>::new(contract("generated.echo")).is_err());
    let mut forged = contract("generated.echo");
    forged.fingerprint[0] ^= 1;
    assert!(Method::<Request, Reply>::new(forged).is_err());
    let unbound = Method::<Request, Reply>::new(contract("generated.watch")).unwrap();
    assert!(client.start(&unbound, Request::default()).await.is_err());

    // Preserve Signed Encoding, Repeated Scalars And Explicit Empty Presence.
    let request = Request {
        text: "generated".into(),
        offset: -128,
        samples: vec![0, 127, 128],
        annotation: Some(String::new()),
    };
    let expected = Reply {
        text: "generated".into(),
        offset: -128,
        samples: vec![0, 127, 128],
        annotation: Some(String::new()),
    };
    let response = client.operation(&echo, request.clone()).await.unwrap();
    assert_eq!(response, expected);
    assert!(client.start(&echo, request.clone()).await.is_err());

    // Receive Output Items And The Distinct Final Response.
    let mut handle = client.watch(&watch, request).await.unwrap();
    assert_eq!(handle.next().await.unwrap().unwrap(), expected);
    assert!(handle.next().await.unwrap().is_none());

    // Upload Input Items, Half-Close Input And Join The Computed Result.
    let mut handle = client.start(&collect, Request { offset: 10, ..Default::default() }).await.unwrap();
    handle
        .send(Request {
            offset: -3,
            samples: vec![1, 2],
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .send(Request {
            offset: 5,
            samples: vec![3],
            ..Default::default()
        })
        .await
        .unwrap();
    handle.finish_input().await.unwrap();
    assert!(handle.send(Request::default()).await.is_err());
    let response = handle.join().await.unwrap();
    assert_eq!(response.offset, 12);
    assert_eq!(response.samples, [1, 2, 3]);

    // Upload And Receive Concurrently With One Independently Owned Input Direction.
    let mut handle = client.start(&exchange, Request { offset: 7, ..Default::default() }).await.unwrap();
    let mut input = handle.take_input().unwrap();
    assert!(handle.take_input().is_err());
    assert!(handle.send(Request::default()).await.is_err());
    let (seen, observed) = tokio::sync::oneshot::channel();
    let uploading = async {
        input
            .send(Request {
                offset: -2,
                samples: vec![4],
                ..Default::default()
            })
            .await
            .unwrap();
        observed.await.unwrap();
        input.send(Request { offset: 3, ..Default::default() }).await.unwrap();
        input.finish().await.unwrap();
    };
    let receiving = async {
        let item = handle.next().await.unwrap().unwrap();
        assert_eq!(item.offset, -4);
        assert_eq!(item.samples, [4]);
        seen.send(()).unwrap();
        assert_eq!(handle.next().await.unwrap().unwrap().offset, 6);
        assert_eq!(handle.join().await.unwrap().offset, 8);
    };
    tokio::join!(uploading, receiving);

    // Request Cancellation While Retaining The Server's Final Typed Response.
    let mut handle = client
        .start(
            &wait,
            Request {
                text: "settled".into(),
                offset: 19,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(handle.next().await.unwrap().unwrap().text, "settled");
    let response = handle.cancel().await.unwrap();
    assert_eq!(response.text, "settled");
    assert_eq!(response.offset, 19);

    // A Compact Wire Reply Must Fit The Decoded Bound Before Prost Allocates Its List.
    let bound = 384;
    let bounded = Client::new(
        channel,
        ClientSettings {
            retained_bytes: NonZeroUsize::new(bound).unwrap(),
            ..settings
        },
    )
    .unwrap();
    let compact = Request {
        samples: vec![0; 256],
        ..Default::default()
    };
    assert!(prost::Message::encoded_len(&compact) < bound);
    let error = bounded.operation(&echo, compact.clone()).await.unwrap_err();
    assert_eq!(error.code(), tonic::Code::ResourceExhausted);
    assert!(error.message().contains("retained_bytes"));
    let mut running = bounded.watch(&watch, compact).await.unwrap();
    assert_eq!(running.next().await.unwrap_err().code(), tonic::Code::ResourceExhausted);

    // Discovery Refuses A Complete Catalog Above The Carrier Ceiling.
    let resources = Root::new(bounded.transport_handle());
    let error = resources.operations.list().await.unwrap_err();
    assert_eq!(error.code(), tonic::Code::ResourceExhausted);

    assert!(error.message().contains("operations.list"));

    // Retained Caller Values Do Not Consume SDK Claims In Later Calls Or Cancellation.
    let first = bounded.operation(&echo, Request::default()).await.unwrap();
    let second = bounded.operation(&echo, Request::default()).await.unwrap();
    assert_eq!(first, second);
    let mut running = bounded.start(&wait, Request { offset: 23, ..Default::default() }).await.unwrap();
    // An Unpolled Stream Keeps Wire Backpressure Without Reserving Decoded Values.
    assert!(bounded.operation(&echo, Request::default()).await.is_ok());
    let item = running.next().await.unwrap().unwrap();
    assert!(bounded.operation(&echo, Request::default()).await.is_ok());
    running.request_cancel().await.unwrap();
    assert!(running.next().await.unwrap().is_none());

    // The Queued Final Response Keeps Its Claim Until Join Hands It To The Caller: Its Empty Reply
    // Claims Its Layout, So A Reply Claiming Its Layout And Text Fits The Bound Only Without It.
    let competing = Request {
        text: "x".repeat(bound - size_of::<Reply>() * 3 / 2),
        ..Default::default()
    };
    assert_eq!(bounded.clone().operation(&echo, competing.clone()).await.unwrap_err().code(), tonic::Code::ResourceExhausted);
    assert_eq!(running.join().await.unwrap().offset, 23);
    assert_eq!(item.offset, 0);
    assert_eq!(bounded.operation(&echo, competing.clone()).await.unwrap().text, competing.text);

    // Refuse An Oversized Request Before It Enters The Outgoing Queue.
    let oversized = Request {
        text: "x".repeat(settings.message_bytes.get()),
        ..Default::default()
    };
    assert_eq!(client.operation(&echo, oversized).await.unwrap_err().code(), tonic::Code::ResourceExhausted);

    // Close The Listener And Host.
    drop(attached);
    crate::support::app::stop(&runtime).await.unwrap();
}
