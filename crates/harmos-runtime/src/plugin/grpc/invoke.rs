/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Connection-Owned Plugin Invocations

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    collections::{BTreeMap, BTreeSet},
    error,
    sync::Arc,
};

// Third Party Imports
use futures_util::{
    StreamExt,
    future::BoxFuture,
    stream::{self, FuturesUnordered},
};
use harmos_operations::execution::{ExecutionContext, ServingError, operations::WireStreams};
use harmos_protocol::{
    model, plugin,
    plugin::{
        ChildResponse, InstanceInvokeRequest, InstanceInvokeResponse, InstanceSamplesRequest, Request, child_response,
        instance_invoke_request, instance_invoke_response, instance_samples_request, response,
    },
};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

// Local Imports
use super::call_ids::CallIds;
use super::{Activation, connection::Connection};
use crate::{
    Error, Refusal, Scope, clock,
    operations::{EncodedInvocation, ErasedResponse, FailureKind, HostContext, NativeInstance, Response, ServiceFuture},
    supervision::instance::Instance,
};
use harmos_operations::clock::WindDown;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone)]
pub(crate) struct Binding {
    pub(crate) contract: model::OperationContract,
    pub(crate) caller: super::CallingPlugin,
    connection: Arc<Connection>,
}

struct Invocation {
    binding: Binding,
    payload: Vec<u8>,
}

/* === Enums === */

#[derive(Clone)]
pub(super) enum ChildReplies {
    Invoke(mpsc::Sender<InstanceInvokeRequest>),
    Samples(mpsc::Sender<InstanceSamplesRequest>),
}

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("{0}")]
    Remote(#[source] Box<harmos_operations::Failure>),

    #[error("plugin transport failed: {0}")]
    Transport(tonic::Status),

    #[error("plugin protocol failed: {0}")]
    Protocol(String),
}

/* === Traits === */

/* === Implementations === */

impl ChildReplies {
    pub(super) async fn send(&self, child: ChildResponse) -> crate::Result<()> {
        let result = match self {
            Self::Invoke(output) => output
                .send(InstanceInvokeRequest {
                    frame: Some(instance_invoke_request::Frame::Child(child)),
                })
                .await
                .map_err(|_| ()),
            Self::Samples(output) => output
                .send(InstanceSamplesRequest {
                    frame: Some(instance_samples_request::Frame::Child(child)),
                })
                .await
                .map_err(|_| ()),
        };
        result.map_err(|()| Error::Closing { domain: "child response carrier" })
    }
}

impl Binding {
    pub(crate) fn is_lifecycle(&self) -> bool {
        super::lifecycle_operation(&self.caller.description.id, &self.contract.id)
    }

    pub(crate) fn is_file_service(&self) -> bool {
        super::file_service_operation(&self.caller.description.id, &self.contract.id)
    }

    pub(crate) fn new(activation: &Activation, contract: model::OperationContract) -> Self {
        Self {
            contract,
            caller: super::CallingPlugin {
                name: activation.entry_name.clone(),
                connection: activation.connection.clone(),
                provider: activation.provider.clone(),
                description: activation.description.clone(),
            },
            connection: activation.connection.clone(),
        }
    }

    pub(crate) fn prepare(&self, payload: Vec<u8>) -> Box<dyn NativeInstance> {
        Box::new(Invocation { binding: self.clone(), payload })
    }
}

impl CallError {
    pub fn classification(&self) -> model::Classification {
        match self {
            Self::Remote(failure) => model::Failure::from(failure.as_ref()).classification(),
            Self::Transport(status) => match status.code() {
                tonic::Code::Cancelled => model::Classification::Cancelled,
                tonic::Code::DeadlineExceeded => model::Classification::TimedOut,
                tonic::Code::Unavailable | tonic::Code::Unknown | tonic::Code::Internal => model::Classification::Transient,
                tonic::Code::NotFound | tonic::Code::PermissionDenied | tonic::Code::FailedPrecondition => model::Classification::Refused,
                _ => model::Classification::Permanent,
            },
            Self::Protocol(_) => model::Classification::Permanent,
        }
    }
}

impl NativeInstance for Invocation {
    fn classify(&self, error: &(dyn error::Error + Send + Sync + 'static)) -> FailureKind {
        match error.downcast_ref::<CallError>().map(CallError::classification) {
            Some(model::Classification::Transient) => FailureKind::Transient,
            Some(model::Classification::Cancelled) => FailureKind::Cancelled,
            Some(model::Classification::Refused) => FailureKind::Unauthorized,
            _ => FailureKind::Permanent,
        }
    }

    fn initialize(&mut self, _: ExecutionContext) -> ServiceFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn run(&mut self, context: ExecutionContext) -> ServiceFuture<'_, ErasedResponse> {
        Box::pin(async move {
            if !self.binding.is_lifecycle() && !self.binding.caller.is_ready() {
                let error: Error = Error::NotReady { domain: "operation plugin" };
                return Err(ServingError::Native(Arc::new(error)));
            }
            let host = context.resource::<HostContext>().map_err(|_| ServingError::Catalog)?;
            let result = invoke(&self.binding, self.payload.clone(), &context, &host).await;
            result.map(|bytes| Response::from(bytes).into_erased()).map_err(|error| ServingError::Native(Arc::new(error)))
        })
    }

    fn stop(&mut self) -> ServiceFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn finalize(&mut self) -> ServiceFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn transferred(&self) -> bool {
        false
    }
    fn progress(&self) -> Vec<watch::Receiver<Option<Instant>>> {
        Vec::new()
    }
}

/* === Public Functions === */

/* === Private Functions === */

async fn invoke(binding: &Binding, payload: Vec<u8>, context: &ExecutionContext, host: &HostContext) -> Result<Vec<u8>, CallError> {
    let connection = &binding.connection;
    let closed = connection.closed.subscribe();
    let work = async {
        let (output, input) = mpsc::channel(1);
        let request = Request {
            operation: binding.contract.id.clone(),
            payload,
            invocation: host.borrow().id().to_string(),
            attempt: host.borrow().attempt() as u32 + 1,
            scope: host.borrow().context().get::<Scope>().map(|scope| scope.as_str().to_owned()).unwrap_or_default(),
            capturing_executions: host
                .borrow()
                .context()
                .get::<crate::streams::CapturingExecutions>()
                .map(|captures| captures.0.clone())
                .unwrap_or_default(),
        };
        output
            .send(InstanceInvokeRequest {
                frame: Some(instance_invoke_request::Frame::Request(request)),
            })
            .await
            .unwrap();
        let input = stream::unfold(input, |mut input| async { input.recv().await.map(|frame| (frame, input)) });
        let mut client = connection.client();
        let mut input = client.invoke(input).await.map_err(CallError::Transport)?.into_inner();
        let mut children = FuturesUnordered::<BoxFuture<'static, (u64, String, crate::Result<Vec<u8>>)>>::new();
        let mut controls = BTreeMap::new();
        let mut seen = CallIds::default();
        let mut ended = CallIds::default();
        let mut cancelled = false;
        let wind_down = host.borrow().context().get::<WindDown>().cloned().unwrap_or_default();
        let mut winding_down = false;
        let mut cancelled_children = BTreeSet::new();
        enum Event {
            Cancel,
            WindDown,
            Child(u64, String, crate::Result<Vec<u8>>),
            Frame(Result<Option<InstanceInvokeResponse>, tonic::Status>),
        }
        loop {
            let has_children = !children.is_empty();
            let waiting = controls.values().any(|(_, background, _): &(Arc<Instance>, bool, Option<mpsc::Sender<()>>)| !background);
            let next = async {
                tokio::select! {
                    biased;
                    () = context.cancellation.cancelled(), if !cancelled => Event::Cancel,
                    () = wind_down.requested(), if !winding_down => Event::WindDown,
                    Some((call, operation, result)) = children.next(), if has_children => Event::Child(call, operation, result),
                    frame = input.message() => Event::Frame(frame),
                }
            };
            let event = if waiting { clock::waiting(next).await } else { next.await };
            match event {
                Event::WindDown => {
                    winding_down = true;
                    let _ = output
                        .send(InstanceInvokeRequest {
                            frame: Some(instance_invoke_request::Frame::WindDown(true)),
                        })
                        .await;
                }
                Event::Cancel => {
                    cancelled = true;
                    let cancel = plugin::Cancel {
                        reason: format!("Operation {} Cancelled", binding.contract.id),
                    };
                    let _ = output
                        .send(InstanceInvokeRequest {
                            frame: Some(instance_invoke_request::Frame::Cancel(cancel)),
                        })
                        .await;
                }
                Event::Child(call, operation, result) => {
                    controls.remove(&call);
                    ended.insert(call);
                    if cancelled_children.remove(&call) {
                        continue;
                    }
                    let result = match result {
                        Ok(payload) => child_response::Result::Payload(payload),
                        Err(error) => child_response::Result::Failure(failure(&error, &operation, "host")),
                    };
                    let child = ChildResponse { call, result: Some(result) };
                    let _ = output
                        .send(InstanceInvokeRequest {
                            frame: Some(instance_invoke_request::Frame::Child(child)),
                        })
                        .await;
                }
                Event::Frame(frame) => match frame.map_err(CallError::Transport)?.and_then(|frame| frame.frame) {
                    Some(instance_invoke_response::Frame::Response(response)) => {
                        if input.message().await.map_err(CallError::Transport)?.is_some() {
                            return Err(CallError::Protocol("Frame After Terminal Response".into()));
                        }
                        return match response.result {
                            Some(response::Result::Payload(payload)) => Ok(payload),
                            Some(response::Result::Failure(failure)) => Err(CallError::Remote(Box::new(failure.into()))),
                            None => Err(CallError::Protocol("Missing Response Result".into())),
                        };
                    }
                    Some(instance_invoke_response::Frame::Child(child)) => {
                        if !seen.insert(child.call) {
                            return Err(CallError::Protocol(format!("Duplicate Child ID {}", child.call)));
                        }
                        let call = child.call;
                        let operation = child.operation.clone();
                        let background = child.background;
                        let invocation = host.borrow().submit_grpc_child(&binding.caller, child);
                        let (demand, credits) = mpsc::channel(1);
                        if let Ok(child) = &invocation {
                            controls.insert(call, (child.invocation.control.clone(), background, child.streams.as_ref().map(|_| demand)));
                        }
                        let output = output.clone();
                        children.push(Box::pin(async move {
                            let result = match invocation {
                                Ok(child) => match child.streams {
                                    Some(streams) => {
                                        watch_child(call, child.invocation, streams, credits, ChildReplies::Invoke(output)).await
                                    }
                                    None => child.invocation.await,
                                },
                                Err(error) => Err(error),
                            };
                            (call, operation, result)
                        }));
                    }
                    Some(instance_invoke_response::Frame::ChildCancel(child)) => {
                        if let Some((control, _, _)) = controls.get(&child.call) {
                            cancelled_children.insert(child.call);
                            control.request_cancel();
                        } else if !seen.contains(&child.call) {
                            return Err(CallError::Protocol(format!("Unknown Child ID {}", child.call)));
                        }
                    }
                    Some(instance_invoke_response::Frame::ChildDemand(demand)) => {
                        // Demand Can Cross the Terminal Child Response on the Carrier.
                        if ended.contains(&demand.call) {
                            continue;
                        }
                        let Some((_, _, Some(credits))) = controls.get(&demand.call) else {
                            return Err(CallError::Protocol(format!("Watch {}: Unknown Child Demand", demand.call)));
                        };
                        credits.try_send(()).map_err(|_| CallError::Protocol(format!("Watch {}: Duplicate Demand", demand.call)))?;
                    }
                    None => return Err(CallError::Protocol("Invoke Ended Without Response".into())),
                },
            }
        }
    };
    tokio::select! {
        biased;
        _ = super::disconnected(closed) => Err(CallError::Transport(tonic::Status::unavailable("Plugin Connection Closed"))),
        result = work => result,
    }
}

pub(super) async fn watch_child(
    call: u64, mut invocation: EncodedInvocation, streams: WireStreams, mut credits: mpsc::Receiver<()>, output: ChildReplies,
) -> crate::Result<Vec<u8>> {
    let mut response = None;
    loop {
        // Completion Is Observed Even While the Consumer Is Not Requesting an Item.
        tokio::select! {
            result = &mut invocation, if response.is_none() => { response = Some(result?); continue; }
            credit = credits.recv() => if credit.is_none() { invocation.request_cancel(); return invocation.await; }
        }
        let item = loop {
            tokio::select! {
                result = &mut invocation, if response.is_none() => response = Some(result?),
                item = streams.receive_current() => break item.map_err(|source| Error::OperationFailed {
                    operation: "Watch child".into(), source: Arc::new(source),
                })?,
            }
        };
        let Some(payload) = item else {
            return match response {
                Some(response) => Ok(response),
                None => invocation.await,
            };
        };
        output
            .send(ChildResponse {
                call,
                result: Some(child_response::Result::Item(payload)),
            })
            .await?;
    }
}

pub(crate) fn failure(mut error: &Error, operation: &str, plugin: &str) -> model::Failure {
    if let Some(failure) = error.operation_failure() {
        let mut failure = model::Failure::from(&failure);
        if failure.plugin.is_empty() {
            failure.plugin = plugin.into();
        }
        return failure;
    }
    let mut source: &(dyn error::Error + 'static) = error;
    loop {
        if let Some(inner) = source.downcast_ref::<Error>() {
            error = inner;
            if let Error::OperationFailed { source: inner, .. } | Error::TaskFailed { source: inner, .. } = inner {
                source = inner.as_ref();
                continue;
            }
        }
        if let Some(CallError::Remote(failure)) = source.downcast_ref::<CallError>() {
            return model::Failure::from(failure.as_ref());
        }
        let transport = source.downcast_ref::<CallError>().map(|error| (error.classification(), error.to_string())).or_else(|| {
            source
                .downcast_ref::<tonic::Status>()
                .map(|status| (CallError::Transport(status.clone()).classification(), status.message().to_owned()))
        });
        if let Some((classification, message)) = transport {
            return model::Failure {
                classification: classification as i32,
                code: "transport".into(),
                message,
                action: "Retry the Operation".into(),
                operation: operation.into(),
                plugin: plugin.into(),
                ..Default::default()
            };
        }
        // Native Carriers May Hide the Concrete Error Behind an Arc.
        if let Some(ServingError::Native(inner)) = source.downcast_ref::<ServingError>() {
            source = inner.as_ref();
            continue;
        }
        let Some(inner) = source.source() else { break };
        source = inner;
    }
    let classification = match error {
        Error::NotRegistered { .. } | Error::OperationUnauthorized { .. } | Error::PermissionDenied | Error::InvalidInput { .. } => {
            model::Classification::Refused
        }
        Error::OperationRefused(Refusal::Cancelled { .. }) => model::Classification::Cancelled,
        Error::OperationRefused(Refusal::TimedOut { .. }) => model::Classification::TimedOut,
        Error::OperationRefused(Refusal::Unavailable) => model::Classification::Transient,
        _ => model::Classification::Permanent,
    };
    model::Failure {
        classification: classification as i32,
        code: "refused".into(),
        message: source.to_string(),
        action: "Check the Operation Contract".into(),
        operation: operation.into(),
        plugin: plugin.into(),
        ..Default::default()
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_failure_fields_survive_nested_carriers() {
        let expected = model::Failure {
            classification: model::Classification::Refused as i32,
            code: "fixture_code".into(),
            message: "fixture_message".into(),
            action: "fixture_action".into(),
            operation: "fixture.echo".into(),
            plugin: "fixture".into(),
            cause: Some(Box::new(model::Failure {
                classification: model::Classification::Transient as i32,
                code: "fixture_cause".into(),
                ..Default::default()
            })),
            details: [("key".into(), "value".into())].into(),
            diagnostics: "fixture_diagnostics".into(),
            retry: None,
        };
        let error = Error::OperationFailed {
            operation: "fixture.outer".into(),
            source: Arc::new(ServingError::Native(Arc::new(CallError::Remote(Box::new(expected.clone().into()))))),
        };
        assert_eq!(failure(&error, "fixture.outer", "other"), expected);
    }

    #[test]
    fn host_causes() {
        for (status, classification) in [
            (tonic::Status::not_found("fixture_missing: restore the entry"), model::Classification::Refused),
            (tonic::Status::unavailable("fixture_unavailable: reconnect"), model::Classification::Transient),
            (tonic::Status::deadline_exceeded("fixture_deadline: inspect the handler"), model::Classification::TimedOut),
            (tonic::Status::cancelled("fixture_cancelled: restart the call"), model::Classification::Cancelled),
        ] {
            let marker = status.message().split(':').next().unwrap().to_owned();
            let inner: Error = Error::OperationFailed {
                operation: "inner".into(),
                source: Arc::new(status),
            };
            let error = Error::OperationFailed {
                operation: "outer".into(),
                source: Arc::new(ServingError::Native(Arc::new(inner))),
            };
            let failure = failure(&error, "inner", "host");
            assert_eq!(failure.classification(), classification);
            assert!(failure.message.contains(&marker));
            assert_eq!(failure.operation, "inner");
        }
        let denied: Error = Error::PermissionDenied;
        let error = Error::OperationFailed {
            operation: "outer".into(),
            source: Arc::new(denied),
        };
        assert_eq!(failure(&error, "inner", "host").classification(), model::Classification::Refused);
    }
}
