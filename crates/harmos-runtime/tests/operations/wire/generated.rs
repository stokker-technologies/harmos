/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

// Standard Library Imports
use std::{
    future::Future,
    num::NonZeroUsize,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

// Third Party Imports
use prost_reflect::{DescriptorPool, MessageDescriptor, ReflectMessage};
use tonic::codegen::http::uri::PathAndQuery;

// Local Imports
use super::app::App;
use harmos_operations::execution::operations::{
    ExecutionContext, Grpc, ProtobufDependency, ProtobufInput, ProtobufOperation, ProtobufOutput, ServingError, Visibility,
};
use harmos_runtime::config::GrpcServerSettings;
use harmos_runtime::operations::{EncodedInvocation, OperationPolicy, ProtobufDownload, ProtobufExchange, ProtobufUpload, RetryPolicy};
use harmos_runtime::storage::{ObjectCatalog, StorageManager};

/* === Constants === */

const POLICY: OperationPolicy = OperationPolicy {
    timeout: Duration::from_secs(5),
    attempt_timeout: Duration::from_secs(5),
    cancellation_timeout: Duration::ZERO,
    retries: RetryPolicy::Never,
};

/* === Structs === */

#[rustfmt::skip]
#[path = "../../fixtures/protobuf/generated.rs"]
pub(super) mod messages;
use messages::{Reply, Request};

pub(super) struct Echo;
struct Forward;
pub(super) struct Watch;
struct Upload;
struct Exchange;
struct Access(AtomicBool);

/* === Implementations === */

impl ReflectMessage for Request {
    fn descriptor(&self) -> MessageDescriptor {
        pool().get_message_by_name("generated.v1.Request").unwrap()
    }
}
impl ReflectMessage for Reply {
    fn descriptor(&self) -> MessageDescriptor {
        pool().get_message_by_name("generated.v1.Reply").unwrap()
    }
}

impl ProtobufOperation for Forward {
    type Request = Request;
    type Response = Reply;
    type Endpoints = ();
    const ID: &'static str = "generated.forward";
    const POLICY: OperationPolicy = POLICY;
    const OPERATIONS: &'static [ProtobufDependency] = &[ProtobufDependency::of::<Echo>()];
    const RESOURCES: &'static [harmos_operations::execution::operations::Resource] =
        &[harmos_operations::execution::operations::Resource::of::<harmos_operations::execution::operations::Calls>()];
    async fn run(context: ExecutionContext, request: Request, _: &()) -> Result<Reply, ServingError> {
        Ok(context.call_protobuf::<Echo>(request).await?.into_owned())
    }
}

impl ProtobufOperation for Echo {
    type Request = Request;
    type Response = Reply;
    type Endpoints = ();
    const ID: &'static str = "generated.echo";
    const GRPC: Option<Grpc> = Some(Grpc::new("generated.host.v1", "Operations", "Echo"));
    const POLICY: OperationPolicy = POLICY;
    const VISIBILITY: Visibility = Visibility::Public;
    async fn run(_: ExecutionContext, request: Request, _: &()) -> Result<Reply, ServingError> {
        Ok(reply(request))
    }
}

impl ProtobufOperation for Watch {
    type Request = Request;
    type Response = Reply;
    type Endpoints = ProtobufOutput<Reply>;
    const ID: &'static str = "generated.watch";
    const GRPC: Option<Grpc> = Some(Grpc::new("generated.host.v1", "Operations", "Watch"));
    const POLICY: OperationPolicy = POLICY;
    const VISIBILITY: Visibility = Visibility::Public;
    async fn run(_: ExecutionContext, request: Request, output: &Self::Endpoints) -> Result<Reply, ServingError> {
        let response = reply(request);
        output.send(response.clone()).await.map_err(ServingError::Stream)?;
        Ok(response)
    }
}

impl ProtobufOperation for Upload {
    type Request = Request;
    type Response = Reply;
    type Endpoints = ProtobufInput<Reply>;
    const ID: &'static str = "generated.upload";
    const POLICY: OperationPolicy = POLICY;
    async fn run(_: ExecutionContext, request: Request, _: &Self::Endpoints) -> Result<Reply, ServingError> {
        Ok(reply(request))
    }
}

impl ProtobufOperation for Exchange {
    type Request = Request;
    type Response = Reply;
    type Endpoints = (ProtobufInput<Reply>, ProtobufOutput<Reply>);
    const ID: &'static str = "generated.exchange";
    const POLICY: OperationPolicy = POLICY;
    async fn run(_: ExecutionContext, request: Request, _: &Self::Endpoints) -> Result<Reply, ServingError> {
        Ok(reply(request))
    }
}

impl harmos_runtime::operations::authorization::Authorizer for Access {
    fn authorize(
        &self, _: &harmos_runtime::operations::CallContext, provider: harmos_runtime::operations::authorization::Provider<'_>,
    ) -> harmos_runtime::Result<Option<harmos_runtime::operations::authorization::Authorization>> {
        Ok(self.0.load(Ordering::SeqCst).then(|| harmos_runtime::operations::authorization::Authorization::Full(provider.contract.clone())))
    }
}

/* === Private Functions === */

fn pool() -> &'static DescriptorPool {
    static POOL: OnceLock<DescriptorPool> = OnceLock::new();
    POOL.get_or_init(|| DescriptorPool::decode(include_bytes!("../../fixtures/protobuf/operations.bin").as_slice()).unwrap())
}
fn reply(request: Request) -> Reply {
    Reply {
        text: request.text,
        offset: request.offset,
        samples: request.samples,
        annotation: request.annotation,
    }
}
fn request() -> Request {
    Request {
        text: "protobuf".into(),
        offset: -128,
        samples: vec![0, 127, 128],
        annotation: Some(String::new()),
    }
}

/* === Tests === */

#[test]
fn public_protobuf_session_futures_are_send() {
    fn assert_send(_: impl Future + Send) {}
    fn assert_spawnable(_: impl Future + Send + 'static) {}

    // Type-Check Every Session Direction Without Submitting Work.
    let _ = |mut download: ProtobufDownload<Watch>| {
        assert_send(download.next());
        assert_send(download.join());
    };
    let _ = |download: ProtobufDownload<Watch>| assert_spawnable(download.cancel_and_settle());
    let _ = |mut upload: ProtobufUpload<Upload>| {
        assert_send(upload.send(reply(request())));
        assert_send(upload.finish());
    };
    let _ = |upload: ProtobufUpload<Upload>| assert_send(upload.join());
    let _ = |upload: ProtobufUpload<Upload>| assert_spawnable(upload.cancel_and_settle());
    let _ = |mut exchange: ProtobufExchange<Exchange>| {
        assert_send(exchange.send(reply(request())));
        assert_send(exchange.next());
        assert_send(exchange.join());
    };
    let _ = |exchange: ProtobufExchange<Exchange>| assert_spawnable(exchange.cancel_and_settle());
    let _ = |invocation: EncodedInvocation| {
        assert_spawnable(invocation.settle());
        assert_send(invocation.cancel());
    };
    let _ = |invocation: EncodedInvocation| assert_send(invocation.join());
}

#[tokio::test]
async fn generated_messages_are_registered_reflected_and_admitted() {
    // Compile the Test Contract with the Pinned Compiler, Without Installed Protoc.
    let output = tempfile::tempdir().unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protobuf");
    let mut compiler = prost_build::Config::new();
    let protoc = if std::env::var_os("STKR_TEST_PROFILE").is_some() {
        crate::support::fixtures::protoc()
    } else {
        protoc_bin_vendored::protoc_bin_path().unwrap()
    };
    compiler.protoc_executable(protoc);
    compiler.out_dir(output.path());
    compiler.file_descriptor_set_path(output.path().join("operations.bin"));
    compiler.compile_protos(&[source.join("operations.proto")], &[source]).unwrap();
    assert_eq!(std::fs::read(output.path().join("generated.v1.rs")).unwrap(), include_bytes!("../../fixtures/protobuf/generated.rs"));
    assert_eq!(std::fs::read(output.path().join("operations.bin")).unwrap(), include_bytes!("../../fixtures/protobuf/operations.bin"));

    // Register Generated Handlers and the Product Authorization Hook.
    let mut storage_settings = crate::storage::fixture::config();
    storage_settings.transfer.chunk_bytes = Some(1024);
    let storage = StorageManager::in_memory(ObjectCatalog::default(), storage_settings).unwrap();
    let runtime = harmos_runtime::Runtime::<App>::start_with((), (), |setup| {
        setup.settings().storage(&storage);
        setup.settings().operation_settings(harmos_runtime::operations::Settings {
            preparation_bytes: std::num::NonZeroUsize::new(256 * 1024),
            ..Default::default()
        });
    })
    .await
    .unwrap();
    assert!(
        runtime
            .operations
            .register_operation(
                harmos_runtime::operations::OperationFactory::protobuf::<Forward>().unwrap(),
                harmos_runtime::operations::Lane::default()
            )
            .await
            .is_err()
    );
    runtime
        .operations
        .register_catalog(
            harmos_runtime::operations::Catalog {
                operations: vec![
                    harmos_runtime::operations::OperationFactory::protobuf::<Echo>().unwrap(),
                    harmos_runtime::operations::OperationFactory::protobuf::<Watch>().unwrap(),
                    harmos_runtime::operations::OperationFactory::protobuf::<Forward>().unwrap(),
                ],
                ..Default::default()
            },
            harmos_runtime::operations::Lane::default(),
        )
        .await
        .unwrap();
    let native = runtime.operations.call_protobuf::<Forward>(request()).await.unwrap();
    assert_eq!(native, reply(request()));
    let access = Arc::new(Access(AtomicBool::new(false)));
    runtime.operations.register_authorizer(access.clone()).unwrap();
    let settings = harmos_runtime::grpc::Settings {
        address: "127.0.0.1:0".parse().unwrap(),
        reflection: true,
        tls: None,
        connections: NonZeroUsize::new(4).unwrap(),
        calls_per_connection: NonZeroUsize::new(8).unwrap(),
        request_timeout: Duration::from_secs(5),
        shutdown_timeout: Duration::from_secs(5),
        web: None,
        operations: GrpcServerSettings {
            decode: harmos_runtime::grpc::DecodeSettings {
                message_bytes: NonZeroUsize::new(128 * 1024).unwrap(),
                retained_bytes: NonZeroUsize::new(64 * 1024).unwrap(),
            },
            ..Default::default()
        },
    };
    let attached = runtime.grpc().attach(settings).await.unwrap();
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{}", attached.local_addr())).unwrap().connect().await.unwrap();
    let mut client = tonic::client::Grpc::new(channel.clone());
    client.ready().await.unwrap();

    // Refuse an Unauthorized Client Before Running the Handler.
    let denied = client
        .unary(
            tonic::Request::new(request()),
            PathAndQuery::from_static("/generated.host.v1.Operations/Echo"),
            tonic_prost::ProstCodec::<Request, Reply>::default(),
        )
        .await;
    assert_eq!(denied.unwrap_err().code(), tonic::Code::PermissionDenied);
    access.0.store(true, Ordering::SeqCst);

    // Reflect the Original Message Names, Signed Encoding and Presence.
    use {
        tonic_reflection::pb, tonic_reflection::pb::v1::server_reflection_request::MessageRequest,
        tonic_reflection::pb::v1::server_reflection_response::MessageResponse,
    };
    let mut reflector = pb::v1::server_reflection_client::ServerReflectionClient::new(channel);
    let reflected = reflector
        .server_reflection_info(futures_util::stream::iter([pb::v1::ServerReflectionRequest {
            host: String::new(),
            message_request: Some(MessageRequest::FileContainingSymbol("generated.host.v1.Operations".into())),
        }]))
        .await
        .unwrap()
        .into_inner()
        .message()
        .await
        .unwrap()
        .unwrap();
    let Some(MessageResponse::FileDescriptorResponse(files)) = reflected.message_response else { panic!("expected descriptors") };
    let mut descriptors = prost_types::FileDescriptorSet::default();
    for file in files.file_descriptor_proto {
        descriptors.file.push(<prost_types::FileDescriptorProto as prost::Message>::decode(file.as_slice()).unwrap());
    }
    let reflected = DescriptorPool::from_file_descriptor_set(descriptors).unwrap();
    let service = reflected.get_service_by_name("generated.host.v1.Operations").unwrap();
    let method = service.methods().find(|method| method.name() == "Echo").unwrap();
    assert_eq!(method.input().full_name(), "generated.v1.Request");
    assert_eq!(method.input().get_field_by_name("offset").unwrap().kind(), prost_reflect::Kind::Sint64);
    assert!(method.input().get_field_by_name("annotation").unwrap().supports_presence());

    // Call Unary and Server-Streamed Operations Without a Rust Mirror.
    client.ready().await.unwrap();
    let response = client
        .unary(
            tonic::Request::new(request()),
            PathAndQuery::from_static("/generated.host.v1.Operations/Echo"),
            tonic_prost::ProstCodec::<Request, Reply>::default(),
        )
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response, reply(request()));
    client.ready().await.unwrap();
    let mut stream = client
        .server_streaming(
            tonic::Request::new(request()),
            PathAndQuery::from_static("/generated.host.v1.Operations/Watch"),
            tonic_prost::ProstCodec::<Request, Reply>::default(),
        )
        .await
        .unwrap()
        .into_inner();
    assert_eq!(stream.message().await.unwrap().unwrap(), reply(request()));
    assert!(stream.message().await.unwrap().is_none());

    // Admit a Byte-Heavy Message That Fits the Decoding Budget.
    client.ready().await.unwrap();
    let bytes = Request {
        text: "x".repeat(4096),
        ..Default::default()
    };
    let expected = reply(bytes.clone());
    let response = client
        .unary(
            tonic::Request::new(bytes),
            PathAndQuery::from_static("/generated.host.v1.Operations/Echo"),
            tonic_prost::ProstCodec::<Request, Reply>::default(),
        )
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response, expected);

    // Refuse Decoding Memory While the Wire Payload Still Fits the Message Limit.
    client.ready().await.unwrap();
    let oversized = Request {
        text: "x".repeat(96 * 1024),
        ..Default::default()
    };
    let refused = client
        .unary(
            tonic::Request::new(oversized),
            PathAndQuery::from_static("/generated.host.v1.Operations/Echo"),
            tonic_prost::ProstCodec::<Request, Reply>::default(),
        )
        .await;
    assert_eq!(refused.unwrap_err().code(), tonic::Code::ResourceExhausted);

    // Shut Down the Listener and Host.
    drop(attached);
    crate::support::app::stop(&runtime).await.unwrap();
}
