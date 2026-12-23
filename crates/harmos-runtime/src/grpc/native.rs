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
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

// Third Party Imports
use futures_core::Stream;
use futures_util::StreamExt;
use tonic::{Request, Response, Status, Streaming, body::Body, codegen::http};

// Local Imports
use super::{Codec, InputEnvelope, server};
use crate::Error;
use crate::config::GrpcServerSettings;
use crate::operations::{EncodedInvocation, GrpcBinding, StreamItem};
use harmos_operations::execution::operations::{WireStreamLimits, WireStreams};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Incoming = Streaming<StreamItem<InputEnvelope<Vec<u8>, Vec<u8>>>>;
type Forward = Pin<Box<dyn Future<Output = Result<(), Status>> + Send>>;
type OutputStream = Pin<Box<dyn Stream<Item = Result<Output, Status>> + Send>>;

/* === Structs === */

struct Raw;

struct Output {
    bytes: Vec<u8>,
    tag: Option<u32>,
}

struct Endpoint {
    binding: GrpcBinding,
    settings: GrpcServerSettings,
}

struct Pending {
    operation: String,
    invocation: EncodedInvocation,
    streams: Option<WireStreams>,
    forward: Option<Forward>,
    response: Option<Vec<u8>>,
    output: bool,
    streaming: bool,
    managed: bool,
    settled: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl super::Wire<Vec<u8>> for Raw {
    fn encode(value: &Vec<u8>, bytes: &mut Vec<u8>) -> Result<(), crate::MessageError> {
        bytes.extend_from_slice(value);
        Ok(())
    }

    fn encode_admitted(
        value: &Vec<u8>, bytes: &mut Vec<u8>, limit: usize, admit: &mut dyn FnMut(usize) -> Result<(), Status>,
    ) -> Result<(), Status> {
        super::codec::encode_bytes(value, bytes, limit, admit)
    }

    fn decode_admitted<C>(
        input: harmos_operations::execution::grpc::DecodeInput<'_>, admit: impl FnOnce(usize) -> Result<C, Status>,
    ) -> Result<(Vec<u8>, C), Status> {
        let bytes = input.contiguous().map_err(|error| Status::invalid_argument(error.to_string()))?;
        let claim = admit(bytes.len().saturating_add(std::mem::size_of::<Vec<u8>>()))?;
        Ok((bytes.to_vec(), claim))
    }
}

impl super::Encode<Raw> for Output {
    fn write(&self, bytes: &mut Vec<u8>) -> Result<(), crate::MessageError> {
        match self.tag {
            Some(tag) => super::envelope::delimited(tag, bytes, |bytes| {
                bytes.extend_from_slice(&self.bytes);
                Ok(())
            }),
            None => {
                bytes.extend_from_slice(&self.bytes);
                Ok(())
            }
        }
    }

    fn write_admitted(&self, bytes: &mut Vec<u8>, limit: usize, admit: &mut dyn FnMut(usize) -> Result<(), Status>) -> Result<(), Status> {
        match self.tag {
            Some(tag) => super::envelope::delimited_admitted(tag, bytes, limit, admit, |bytes, admit| {
                super::codec::encode_bytes(&self.bytes, bytes, limit, admit)
            }),
            None => super::codec::encode_bytes(&self.bytes, bytes, limit, admit),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.settled {
            self.invocation.request_cancel();
        }
    }
}

impl Pending {
    async fn next(&mut self) -> Result<Option<Output>, Status> {
        loop {
            if !self.output
                && let Some(bytes) = self.response.take()
                && (!self.streaming || self.managed)
            {
                return Ok(Some(Output { bytes, tag: self.managed.then_some(2) }));
            }
            if self.settled && !self.output {
                return Ok(None);
            }
            tokio::select! {
                biased;
                result = &mut self.invocation, if !self.settled => {
                    self.settled = true;
                    self.response = Some(result.map_err(|error| server::in_operation(server::status(error), &self.operation))?);
                }
                result = async { self.forward.as_mut().expect("enabled input").await }, if self.forward.is_some() => {
                    self.forward = None;
                    if let Err(error) = result {
                        if !self.settled {
                            self.invocation.request_cancel();
                            let _ = (&mut self.invocation).await;
                            self.settled = true;
                        }
                        return Err(error);
                    }
                }
                result = async { self.streams.as_ref().expect("declared output").receive_current().await }, if self.output => {
                    match result.map_err(|source| server::status(Error::TaskFailed { domain: "operation stream", source: Arc::new(source) }))? {
                        Some(bytes) => return Ok(Some(Output { bytes, tag: self.managed.then_some(1) })),
                        None => self.output = false,
                    }
                }
            }
        }
    }
    fn output(self) -> OutputStream {
        Box::pin(futures_util::stream::unfold(Some(self), |state| async {
            let mut pending = state?;
            match pending.next().await {
                Ok(Some(output)) => Some((Ok(output), Some(pending))),
                Ok(None) => None,
                Err(error) => Some((Err(error), None)),
            }
        }))
    }
    async fn response(mut self) -> Result<Response<Output>, Status> {
        let mut output = self.next().await?.ok_or_else(|| Status::internal("missing operation response"))?;
        output.tag = None;
        Ok(Response::new(output))
    }
}

impl Endpoint {
    fn binding<T>(&self, request: &Request<T>) -> GrpcBinding {
        request
            .extensions()
            .get::<super::inbound::TrustedContext>()
            .map_or_else(|| self.binding.clone(), |context| self.binding.with_context(context.0.clone()))
    }
    fn start(&self, binding: GrpcBinding, payload: StreamItem<Vec<u8>>) -> Result<Pending, Status> {
        let output = binding.contract().output().is_some();
        let (invocation, streams) = binding
            .submit_native(
                payload,
                WireStreamLimits {
                    input: self.settings.input,
                    output: self.settings.output,
                },
            )
            .map_err(server::status)?;
        if let Some(scope) = binding.operations.call_context().get::<Arc<super::connection::Scope>>() {
            scope.track(invocation.control.clone());
        }
        Ok(Pending {
            operation: binding.contract().operation().id.to_string(),
            invocation,
            streams,
            output,
            streaming: output,
            managed: binding.contract().grpc().is_some_and(|grpc| grpc.managed),
            forward: None,
            response: None,
            settled: false,
        })
    }
    async fn opening(&self, request: Request<Incoming>) -> Result<Pending, Status> {
        let binding = self.binding(&request);
        let (request, incoming) = self
            .binding
            .operations
            .clock()
            .timeout(self.settings.opening_timeout, super::open(request.into_inner()))
            .await
            .map_err(|_| Status::deadline_exceeded("operation opening timed out"))??;
        let mut pending = self.start(binding, request)?;
        let streams = pending.streams.clone().ok_or_else(|| Status::internal("missing operation input"))?;
        pending.forward = Some(Box::pin(async move {
            tokio::pin!(incoming);
            while let Some(item) = incoming.next().await {
                streams.send(1, &item?).await.map_err(|source| {
                    server::status(Error::TaskFailed {
                        domain: "operation stream",
                        source: Arc::new(source),
                    })
                })?;
            }
            streams.finish_input(1).map_err(|source| {
                server::status(Error::TaskFailed {
                    domain: "operation stream",
                    source: Arc::new(source),
                })
            })
        }));
        Ok(pending)
    }
}

impl tonic::server::UnaryService<StreamItem<Vec<u8>>> for Endpoint {
    type Response = Output;
    type Future = tonic::codegen::BoxFuture<Response<Output>, Status>;
    fn call(&mut self, request: Request<StreamItem<Vec<u8>>>) -> Self::Future {
        let pending = self.start(self.binding(&request), request.into_inner());
        let maximum = self.settings.encode.message_bytes.get();
        let action = self.binding.contract().operation().id.to_string();
        Box::pin(async move {
            let response = pending?.response().await?;
            if response.get_ref().bytes.len() > maximum {
                return Err(Status::resource_exhausted(format!("{action}: response exceeds carrier message_bytes")));
            }
            Ok(response)
        })
    }
}

impl tonic::server::ServerStreamingService<StreamItem<Vec<u8>>> for Endpoint {
    type Response = Output;
    type ResponseStream = OutputStream;
    type Future = tonic::codegen::BoxFuture<Response<OutputStream>, Status>;
    fn call(&mut self, request: Request<StreamItem<Vec<u8>>>) -> Self::Future {
        let pending = self.start(self.binding(&request), request.into_inner());
        Box::pin(async move { Ok(Response::new(pending?.output())) })
    }
}

impl tonic::server::ClientStreamingService<StreamItem<InputEnvelope<Vec<u8>, Vec<u8>>>> for Endpoint {
    type Response = Output;
    type Future = tonic::codegen::BoxFuture<Response<Output>, Status>;
    fn call(&mut self, request: Request<Incoming>) -> Self::Future {
        let endpoint = Self {
            binding: self.binding.clone(),
            settings: self.settings,
        };
        Box::pin(async move { endpoint.opening(request).await?.response().await })
    }
}

impl tonic::server::StreamingService<StreamItem<InputEnvelope<Vec<u8>, Vec<u8>>>> for Endpoint {
    type Response = Output;
    type ResponseStream = OutputStream;
    type Future = tonic::codegen::BoxFuture<Response<OutputStream>, Status>;
    fn call(&mut self, request: Request<Incoming>) -> Self::Future {
        let endpoint = Self {
            binding: self.binding.clone(),
            settings: self.settings,
        };
        Box::pin(async move { Ok(Response::new(endpoint.opening(request).await?.output())) })
    }
}

impl tonic::server::StreamingService<StreamItem<super::ControlEnvelope<Vec<u8>, Vec<u8>>>> for Endpoint {
    type Response = Output;
    type ResponseStream = OutputStream;
    type Future = tonic::codegen::BoxFuture<Response<OutputStream>, Status>;

    fn call(&mut self, request: Request<Streaming<StreamItem<super::ControlEnvelope<Vec<u8>, Vec<u8>>>>>) -> Self::Future {
        let endpoint = Self {
            binding: self.binding(&request),
            settings: self.settings,
        };
        Box::pin(async move {
            let mut incoming = request.into_inner();
            let first = endpoint
                .binding
                .operations
                .clock()
                .timeout(endpoint.settings.opening_timeout, incoming.next())
                .await
                .map_err(|_| Status::deadline_exceeded("operation opening timed out"))?
                .transpose()?
                .ok_or_else(|| Status::invalid_argument("missing opening request"))?;
            let request = first
                .project(|frame| match frame {
                    super::ControlEnvelope::Request(request) => Ok(request),
                    _ => Err(()),
                })
                .map_err(|error| server::status(error.into()))?
                .map_err(|_| Status::invalid_argument("opening request required"))?;
            let mut pending = endpoint.start(endpoint.binding.clone(), request)?;
            let control = pending.invocation.control.clone();
            let streams = pending.streams.clone();
            let input = endpoint.binding.contract().input().is_some();
            pending.forward = Some(Box::pin(async move {
                let mut finished = false;
                while let Some(frame) = incoming.next().await {
                    let frame = frame?;
                    if matches!(&*frame, super::ControlEnvelope::Cancel) {
                        control.request_cancel();
                        return Ok(());
                    }
                    if !input {
                        return Err(Status::invalid_argument("operation has no input stream"));
                    }
                    if finished {
                        return Err(Status::invalid_argument("input already finished"));
                    }
                    if matches!(&*frame, super::ControlEnvelope::Finish) {
                        streams.as_ref().expect("declared input").finish_input(1).map_err(|source| {
                            server::status(Error::TaskFailed {
                                domain: "operation stream",
                                source: Arc::new(source),
                            })
                        })?;
                        finished = true;
                        continue;
                    }
                    let item = frame
                        .project(|frame| match frame {
                            super::ControlEnvelope::Item(item) => Ok(item),
                            _ => Err(()),
                        })
                        .map_err(|error| server::status(error.into()))?
                        .map_err(|_| Status::invalid_argument("duplicate opening request"))?;
                    streams.as_ref().expect("declared input").send(1, &item).await.map_err(|source| {
                        server::status(Error::TaskFailed {
                            domain: "operation stream",
                            source: Arc::new(source),
                        })
                    })?;
                }
                if input && !finished {
                    streams.as_ref().expect("declared input").finish_input(1).map_err(|source| {
                        server::status(Error::TaskFailed {
                            domain: "operation stream",
                            source: Arc::new(source),
                        })
                    })?;
                }
                Ok(())
            }));
            Ok(Response::new(pending.output()))
        })
    }
}

/* === Public Functions === */

pub(crate) fn serve(authority: server::Authority, settings: GrpcServerSettings, request: http::Request<Body>) -> server::HttpFuture {
    Box::pin(async move {
        let server::Authority::Binding(binding) = authority else {
            return Status::internal("native operation binding required").into_http();
        };
        let managed = super::controlled::is_managed(&server::Authority::Binding(binding.clone()), request.uri().path());
        let input = binding.contract().input().is_some();
        let output = binding.contract().output().is_some();
        let factory = match binding.native_factory() {
            Ok(factory) => factory,
            Err(error) => return server::status(error).into_http(),
        };
        let memory: super::decoding::AdditionalMemory = Arc::new(move |bytes| {
            let encoded = harmos_operations::execution::grpc::DecodeInput::new(bytes);
            let payload = if input || managed {
                let (tag, payload) = encoded
                    .variant(if managed { &[1, 2, 3, 4] } else { &[1, 2] })
                    .map_err(|error| Status::invalid_argument(error.to_string()))?
                    .ok_or_else(|| Status::invalid_argument("empty operation envelope"))?;
                if tag != 1 {
                    return Ok(0);
                }
                payload.contiguous().map_err(|error| Status::invalid_argument(error.to_string()))?
            } else {
                bytes
            };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| factory.grpc_decoding_memory(payload)))
                .map_err(|_| Status::internal("operation decoding panicked"))?
                .map_err(|error| Status::invalid_argument(error.to_string()))
        });
        let preparation = binding.operations.preparation.clone();
        let endpoint = Endpoint { binding, settings };
        if managed {
            let codec = match Codec::<Raw, super::ControlEnvelope<Vec<u8>, Vec<u8>>, Output>::new(settings.decode, settings.encode) {
                Ok(codec) => codec.with_additional_memory(memory).with_preparation(preparation),
                Err(error) => return error.into_http(),
            };
            let endpoint = codec.reserve(endpoint);
            codec.server().streaming(endpoint, request).await
        } else if input {
            let codec = match Codec::<Raw, InputEnvelope<Vec<u8>, Vec<u8>>, Output>::new(settings.decode, settings.encode) {
                Ok(codec) => codec.with_additional_memory(memory).with_preparation(preparation),
                Err(error) => return error.into_http(),
            };
            let endpoint = codec.reserve(endpoint);
            if output {
                codec.server().streaming(endpoint, request).await
            } else {
                codec.server().client_streaming(endpoint, request).await
            }
        } else {
            let codec = match Codec::<Raw, Vec<u8>, Output>::new(settings.decode, settings.encode) {
                Ok(codec) => codec.with_additional_memory(memory).with_preparation(preparation),
                Err(error) => return error.into_http(),
            };
            let endpoint = codec.reserve(endpoint);
            if output { codec.server().server_streaming(endpoint, request).await } else { codec.server().unary(endpoint, request).await }
        }
    })
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::time::Duration;

    use futures_util::stream;
    use tonic::{Code, client::Grpc, codegen::http::uri::PathAndQuery, transport};

    use super::*;
    use crate::grpc::{self, Encode, Wire};
    use crate::operations;
    use crate::operations::{ExecutionContext, OperationPolicy, ProtobufInput, ProtobufOperation, RetryPolicy, ServingError, Visibility};
    use crate::state::Never;
    use crate::{Application, Lifecycle, Runtime, Setup, Startup};
    use harmos_protocol::host::OperationsListRequest;

    struct Model;
    struct Collect;

    impl Lifecycle for Model {
        type Config = ();
        type Error = Infallible;
        type Context = Startup<Self>;

        async fn prepare(_: (), _: &mut Setup<Self>) -> Result<Self, Self::Error> {
            Ok(Self)
        }
    }

    impl Application for Model {
        type State = ();
        type Transaction = Never;
        type Record = ();
    }

    impl ProtobufOperation for Collect {
        type Request = OperationsListRequest;
        type Response = OperationsListRequest;
        type Endpoints = ProtobufInput<OperationsListRequest>;
        const ID: &'static str = "native.collect";
        const GRPC: Option<operations::Grpc> = Some(operations::Grpc::new("fixture.host.v1", "Native", "Collect"));
        const POLICY: OperationPolicy = OperationPolicy {
            timeout: Duration::from_secs(30),
            attempt_timeout: Duration::from_secs(30),
            cancellation_timeout: Duration::from_secs(1),
            retries: RetryPolicy::Never,
        };
        const VISIBILITY: Visibility = Visibility::Public;

        async fn run(
            _: ExecutionContext, request: OperationsListRequest, input: &Self::Endpoints,
        ) -> Result<OperationsListRequest, ServingError> {
            while input.recv().await.is_some() {}
            Ok(request)
        }
    }

    #[tokio::test]
    async fn malformed_native_stream_input_is_invalid_argument() {
        // Register the Native Protobuf Operation
        let runtime = Runtime::<Model>::start((), ()).await.unwrap();
        runtime
            .operations
            .register_operation(crate::operations::OperationFactory::protobuf::<Collect>().unwrap(), Default::default())
            .await
            .unwrap();

        // Connect to Its Native gRPC Adapter
        let attached = runtime
            .grpc()
            .attach(grpc::Settings {
                address: "127.0.0.1:0".parse().unwrap(),
                ..Default::default()
            })
            .await
            .unwrap();
        let channel = transport::Endpoint::from_shared(format!("http://{}", attached.local_addr())).unwrap().connect().await.unwrap();
        let mut client = Grpc::new(channel);
        client.ready().await.unwrap();

        // Send a Valid Opening and a Malformed Protobuf Stream Item
        let frames = [InputEnvelope::Request(Vec::new()), InputEnvelope::Item(vec![0xff])].map(operations::Response::new);
        let request = Request::new(stream::iter(frames));
        let settings = GrpcServerSettings::default();
        let codec =
            Codec::<Raw, Vec<u8>, operations::Response<InputEnvelope<Vec<u8>, Vec<u8>>>>::new(settings.decode, settings.encode).unwrap();
        let result = client.client_streaming(request, PathAndQuery::from_static("/fixture.host.v1.Native/Collect"), codec).await;
        assert_eq!(result.err().expect("malformed input must fail").code(), Code::InvalidArgument);

        // Settle the Listener and Runtime
        drop(attached);
        runtime.stop().await.unwrap();
    }

    #[test]
    fn raw_encoding_admits_actual_workspace() {
        let payload = vec![37; 32];
        let mut bytes = Vec::new();
        let mut peak = 0;
        let mut admit = |required| {
            peak = peak.max(required);
            if required > 4096 { Err(Status::resource_exhausted("fixture credit")) } else { Ok(()) }
        };
        Raw::encode_admitted(&payload, &mut bytes, 65536, &mut admit).unwrap();
        assert_eq!(bytes, payload);

        for tag in [None, Some(1), Some(2)] {
            let output = Output { bytes: payload.clone(), tag };
            let mut expected = Vec::new();
            output.write(&mut expected).unwrap();
            bytes.clear();
            output.write_admitted(&mut bytes, 65536, &mut admit).unwrap();
            assert_eq!(bytes, expected);
        }
        assert!(peak < 4096);
    }

    #[test]
    fn raw_growth_refused_before_allocation() {
        let payload = vec![37; 65];
        let mut bytes = Vec::with_capacity(32);
        let capacity = bytes.capacity();
        let mut admit = |required| {
            if required > 64 { Err(Status::resource_exhausted("fixture credit")) } else { Ok(()) }
        };
        let error = Raw::encode_admitted(&payload, &mut bytes, 65536, &mut admit).unwrap_err();
        assert_eq!(error.code(), Code::ResourceExhausted);
        assert!(bytes.is_empty());
        assert_eq!(bytes.capacity(), capacity);

        for tag in [None, Some(1), Some(2)] {
            let output = Output { bytes: payload.clone(), tag };
            let error = output.write_admitted(&mut bytes, 65536, &mut admit).unwrap_err();
            assert_eq!(error.code(), Code::ResourceExhausted);
            assert!(bytes.is_empty());
            assert_eq!(bytes.capacity(), capacity);
        }

        let error = Raw::encode_admitted(&payload, &mut bytes, 64, &mut |_| Ok(())).unwrap_err();
        assert_eq!(error.code(), Code::ResourceExhausted);
        assert!(bytes.is_empty());
        assert_eq!(bytes.capacity(), capacity);
    }
}
