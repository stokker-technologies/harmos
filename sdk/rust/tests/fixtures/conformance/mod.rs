/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Rust Plugin SDK

/* === Modules === */

mod wire;

/* === Re-Exports === */

pub use wire::{Graph, PayloadOnly, Value, Values, graph};

/* === Imports === */

// Standard Library Imports
use std::{collections::HashMap, future::Future, num::NonZeroUsize, sync::Arc, task::Poll, time::Duration};

// Third Party Imports
use prost::Message;
use prost_types::FileDescriptorSet;

// Local Imports
use graph::Nested;
use harmos::sdk::model::Failure;
use harmos::sdk::plugin::HostOperation;
use harmos::sdk::plugin::TimeGetResponse;
use harmos::sdk::plugin::{Context, Lane, Observer, Operation, Plugin, Producer, Publisher, Registrar, Registration, Stream, Window};
use harmos::sdk::{Classification, OperationRequest, Result, Visibility};
use harmos::sdk::{SettingDeclaration, SettingValue, SettingsDeclarations, setting_value};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos::sdk::Message)]
#[harmos(package = "conformance.model.v1", file = "conformance/model/v1/fixture.proto", name = "Value")]
struct HostEcho {
    value: Vec<u8>,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "harmos.host.v1", file = "harmos/host/v1/invocations.proto", name = "InvocationsCreateRequest")]
struct CreateInvocation {
    operation: String,
    fingerprint: Vec<u8>,
    payload: Vec<u8>,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "harmos.host.v1", file = "harmos/host/v1/invocations.proto", name = "InvocationsCreateResponse")]
struct CreatedInvocation {
    payload: Vec<u8>,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "conformance.model.v1", file = "conformance/model/v1/fixture.proto", name = "Value")]
struct HostPending {
    value: Vec<u8>,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "conformance.model.v1", file = "conformance/model/v1/fixture.proto", name = "Value")]
struct HostFail {
    value: Vec<u8>,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "conformance.model.v1", file = "conformance/model/v1/fixture.proto", name = "Value")]
struct HostWatch {
    value: Vec<u8>,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "conformance.model.v1", file = "conformance/model/v1/fixture.proto", name = "Value")]
struct LocalInput {
    value: Vec<u8>,
}

macro_rules! peer_request {
    ($name:ident, $id:literal) => {
        #[derive(harmos::sdk::Message)]
        #[harmos(package = "conformance.model.v1", file = "conformance/model/v1/fixture.proto", name = "Value")]
        struct $name {
            value: Vec<u8>,
        }
        impl OperationRequest for $name {
            type Response = Value;
            const ID: &'static str = $id;
        }
    };
}
peer_request!(PeerPublic, "conformance.peer.public");
peer_request!(PeerProtected, "conformance.peer.protected");
peer_request!(PeerLocal, "conformance.peer.local");
peer_request!(OwnProtected, "conformance.plugin.v1.Lifecycle/Initialize");

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl OperationRequest for CreateInvocation {
    type Response = CreatedInvocation;
    const ID: &'static str = "application.host.v1.Invocations/Create";
}

impl harmos::sdk::Message for Value {
    fn name() -> String {
        "conformance.model.v1.Value".into()
    }
    fn types() -> FileDescriptorSet {
        wire::types()
    }
}
impl harmos::sdk::Message for Values {
    fn name() -> String {
        "conformance.model.v1.Values".into()
    }
    fn types() -> FileDescriptorSet {
        wire::types()
    }
}
impl harmos::sdk::Message for PayloadOnly {
    fn name() -> String {
        "conformance.model.v1.PayloadOnly".into()
    }
    fn types() -> FileDescriptorSet {
        wire::types()
    }
}
impl harmos::sdk::Message for Graph {
    fn name() -> String {
        "conformance.model.v1.Graph".into()
    }
    fn types() -> FileDescriptorSet {
        wire::types()
    }
}
impl harmos::sdk::Message for Nested {
    fn name() -> String {
        "conformance.model.v1.Graph.Nested".into()
    }
    fn types() -> FileDescriptorSet {
        wire::types()
    }
}

impl OperationRequest for Graph {
    type Response = Value;
    const ID: &'static str = "conformance.host.schema";
}

impl OperationRequest for HostWatch {
    const WATCH: bool = true;
    type Response = Value;
    const ID: &'static str = "conformance.host.watch";
}

impl OperationRequest for LocalInput {
    type Response = Value;
    const ID: &'static str = "conformance.local";
}

impl OperationRequest for HostEcho {
    type Response = Value;
    const ID: &'static str = "conformance.host.echo";
}
impl OperationRequest for HostPending {
    type Response = Value;
    const ID: &'static str = "conformance.host.pending";
}
impl OperationRequest for HostFail {
    type Response = Value;
    const ID: &'static str = "conformance.host.fail";
}

/* === Public Functions === */

/* === Private Functions === */

pub fn plugin() -> Plugin {
    Plugin {
        lanes: vec![Lane::serial("instrument"), Lane::concurrent("parallel", 2), Lane::unbounded("open"), Lane::serial("other")],
        failure_mapper: Some(Arc::new(|error| match error.downcast_ref::<harmos::sdk::Error>() {
            Some(harmos::sdk::Error::Io(error)) if error.to_string() == "Fixture Failure" => Some(fixture_failure().into()),
            _ => None,
        })),
        ..Plugin::new("conformance", "1.0.0", |ctx| ctx.register(catalog())).expect("Register Plugin Declarations")
    }
}

pub fn catalog() -> impl Registration {
    let second = Some(prost_types::Duration { seconds: 1, nanos: 0 });
    let interval = Stream::<Value>::new("conformance.interval");
    let observer = Observer {
        interval: second,
        ..Observer::new(&interval, sequence)
    };
    let device = Stream {
        producer: Some(Producer::new(device)),
        ..Stream::<Value>::new("conformance.device")
    };
    let settings = Stream::<Value>::new("conformance.settings");
    let configured = Observer {
        interval: second,
        interval_setting: "interval".into(),
        ..Observer::new(&settings, sequence)
    };
    let children_stream = Stream::<Value>::new("conformance.window_children");
    let children_observer = Observer {
        interval: second,
        ..Observer::new(&children_stream, window_children)
    };
    let context_stream = Stream::<Value>::new("conformance.window_context");
    let context_observer = Observer {
        interval: second,
        ..Observer::new(&context_stream, window_context)
    };
    let failure_stream = Stream::<Value>::new("conformance.window_failure");
    let failure_observer = Observer {
        interval: second,
        ..Observer::new(&failure_stream, window_failure)
    };
    let watch_stream = Stream::<Value>::new("conformance.window_watch");
    let watch_observer = Observer {
        interval: second,
        ..Observer::new(&watch_stream, window_watch)
    };
    let cancel_stream = Stream::<Value>::new("conformance.window_cancel");
    let cancel_observer = Observer {
        interval: second,
        ..Observer::new(&cancel_stream, window_cancel)
    };
    let refusal_stream = Stream::<Value>::new("conformance.window_caller_refusal");
    let refusal_observer = Observer {
        interval: second,
        ..Observer::new(&refusal_stream, window_caller_refusal)
    };
    let window_stream = Stream::<Value>::new("conformance.window");
    let window_observer = Observer {
        interval: second,
        ..Observer::window(&window_stream, window)
    };
    let oversized_stream = Stream::<Value>::new("conformance.oversized");
    let oversized_observer = Observer {
        interval: second,
        ..Observer::new(&oversized_stream, oversized)
    };
    let instrument = Lane::serial("instrument");
    let parallel = Lane::concurrent("parallel", 2);
    let other = Lane::serial("other");
    move |ctx: &mut Registrar<'_>| {
        ctx.register(SettingsDeclarations {
            values: vec![
                SettingDeclaration {
                    name: "enabled".into(),
                    title: "Enabled".into(),
                    description: String::new(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Flag(false)),
                    }),
                    minimum: None,
                    maximum: None,
                    choices: Vec::new(),
                    required: false,
                },
                SettingDeclaration {
                    name: "count".into(),
                    title: "Count".into(),
                    description: String::new(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Integer(3)),
                    }),
                    minimum: None,
                    maximum: None,
                    choices: Vec::new(),
                    required: false,
                },
                SettingDeclaration {
                    name: "gain".into(),
                    title: "Gain".into(),
                    description: String::new(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Number(1.5)),
                    }),
                    minimum: None,
                    maximum: None,
                    choices: Vec::new(),
                    required: false,
                },
                SettingDeclaration {
                    name: "label".into(),
                    title: "Label".into(),
                    description: String::new(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Text("default".into())),
                    }),
                    minimum: None,
                    maximum: None,
                    choices: Vec::new(),
                    required: false,
                },
                SettingDeclaration {
                    name: "interval".into(),
                    title: "Interval".into(),
                    description: String::new(),
                    default: Some(SettingValue {
                        value: Some(setting_value::Value::Duration(prost_types::Duration { seconds: 2, nanos: 0 })),
                    }),
                    minimum: None,
                    maximum: None,
                    choices: Vec::new(),
                    required: false,
                },
            ],
        })?;
        ctx.register(harmos::sdk::plugin::Descriptor::<PayloadOnly>::new())?;
        ctx.register(Operation {
            replay_safe: true,
            ..Operation::new("conformance.local", Visibility::Private, local)
        })?;
        ctx.register(Operation::new("conformance.local_call", Visibility::Public, local_call))?;
        ctx.register(Operation::new("conformance.step.0", Visibility::Public, echo))?;
        ctx.register(Operation::new("conformance.children", Visibility::Public, children))?;
        ctx.register(Operation::new("conformance.cancel", Visibility::Public, cancel))?;
        ctx.register(Operation::new("conformance.failure", Visibility::Public, failure))?;
        ctx.register(Operation::new("conformance.child_failure", Visibility::Public, child_failure))?;
        ctx.register(Operation::new("conformance.policy", Visibility::Public, policy))?;
        ctx.register(Operation::new("conformance.untyped", Visibility::Public, untyped_call))?;
        ctx.register(Operation::new("conformance.schema", Visibility::Public, schema))?;
        ctx.register(Operation::new("conformance.nested", Visibility::Public, nested))?;
        ctx.register(Operation::new("conformance.projected", Visibility::Public, projected))?;
        ctx.register(Operation::new("conformance.clock", Visibility::Public, clock))?;
        ctx.register(Operation::new("conformance.plugin.v1.Lifecycle/Initialize", harmos::sdk::Visibility::Protected, echo))?;
        ctx.register(Operation {
            replay_safe: true,
            ..Operation::new("conformance.plugin.v1.Steps/Execute", Visibility::Public, resources)
        })?;
        ctx.register(Operation::new("conformance.cancel_reason", Visibility::Public, cancel_reason))?;
        ctx.register(Operation::new("conformance.watch", Visibility::Public, watch))?;
        ctx.register(Operation::new("conformance.peer_call", Visibility::Public, peer_call))?;
        ctx.register(Operation::new("conformance.settings_read", Visibility::Public, settings_read))?;
        ctx.register(Operation::new("conformance.discover", Visibility::Public, discover))?;
        ctx.register(Operation::new("conformance.caller_refusal", Visibility::Public, caller_refusal))?;
        ctx.register(Operation {
            lane: Some(instrument.clone()),
            ..Operation::new("conformance.lane.first", Visibility::Public, cancel)
        })?;
        ctx.register(Operation {
            lane: Some(instrument.clone()),
            ..Operation::new("conformance.lane.second", Visibility::Public, cancel)
        })?;
        ctx.register(Operation {
            lane: Some(parallel.clone()),
            ..Operation::new("conformance.lane.parallel", Visibility::Public, cancel)
        })?;
        ctx.register(Operation {
            lane: Some(other.clone()),
            ..Operation::new("conformance.lane.other", Visibility::Public, cancel)
        })?;
        ctx.register(Operation::new("conformance.lane.open", Visibility::Public, cancel))?;
        ctx.register(harmos::sdk::plugin::Dependency::<CreateInvocation>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<PeerPublic>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<PeerProtected>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<OwnProtected>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<PeerLocal>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<HostWatch>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<HostEcho>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<HostPending>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<HostFail>::new())?;
        ctx.register(harmos::sdk::plugin::Dependency::<Graph>::new())?;
        ctx.register(HostOperation::TimeSleep)?;
        ctx.register(HostOperation::TimeGet)?;
        ctx.register(HostOperation::PluginsSettingsList)?;
        ctx.register(HostOperation::OperationsList)?;
        ctx.register(HostOperation::OperationsGet)?;
        ctx.register(interval)?;
        ctx.register(device)?;
        ctx.register(settings)?;
        ctx.register(children_stream)?;
        ctx.register(children_observer)?;
        ctx.register(context_stream)?;
        ctx.register(context_observer)?;
        ctx.register(failure_stream)?;
        ctx.register(failure_observer)?;
        ctx.register(watch_stream)?;
        ctx.register(watch_observer)?;
        ctx.register(cancel_stream)?;
        ctx.register(cancel_observer)?;
        ctx.register(refusal_stream)?;
        ctx.register(refusal_observer)?;
        ctx.register(window_stream)?;
        ctx.register(window_observer)?;
        ctx.register(oversized_stream)?;
        ctx.register(oversized_observer)?;
        ctx.register(observer)?;
        ctx.register(configured)?;
        ctx.register(harmos::sdk::plugin::Contribution(Graph {
            interval: Some(prost_types::Duration { seconds: 2, nanos: 0 }),
            ..Default::default()
        }))?;
        Ok(())
    }
}

async fn caller_refusal(ctx: &Context, value: Value) -> Result<Value> {
    let request = <CreateInvocation as prost::Message>::decode(include_bytes!("caller-request.bin").as_slice())
        .map_err(|error| harmos::sdk::Error::Invalid(format!("Create Invocation: {error}")))?;
    match ctx.operation(request).await {
        Err(harmos::sdk::Error::Failure(failure)) if value.value != b"propagate" => Ok(Value { value: failure.encode_to_vec() }),
        Err(error) => Err(error),
        Ok(_) => Err(harmos::sdk::Error::Invalid("Create Invocation: Client-Only Operation Was Admitted".into())),
    }
}

async fn window_caller_refusal(ctx: &Context) -> Result<Value> {
    caller_refusal(ctx, Value::default()).await
}

async fn local_call(ctx: &Context, request: Value) -> Result<Value> {
    ctx.operation(LocalInput { value: request.value }).await
}

async fn clock(ctx: &Context, request: Value) -> Result<Value> {
    if request.value == b"wind_down" {
        assert!(!ctx.wind_down_requested());
        ctx.sleep(Duration::from_secs(3600)).await?;
        assert!(ctx.wind_down_requested());
        ctx.sleep(Duration::from_secs(3600)).await?;
        assert!(ctx.wind_down_requested());
        return Ok(Value { value: b"wound down".to_vec() });
    }
    let before = ctx.now().await?;
    ctx.sleep(Duration::from_secs(3600)).await?;
    let after = ctx.now().await?;
    Ok(Value {
        value: (after.seconds - before.seconds).to_le_bytes().to_vec(),
    })
}

async fn policy(ctx: &Context, request: Value) -> Result<Value> {
    let first = ctx
        .operation_with(
            HostEcho { value: request.value },
            Some(harmos::sdk::OperationPolicy {
                retries: Some(harmos::sdk::RetryPolicy { total_attempts: 3, ..Default::default() }),
                ..Default::default()
            }),
        )
        .await?;
    ctx.operation(HostEcho { value: first.value }).await
}

async fn projected(_: &Context, request: Graph) -> Result<Value> {
    Ok(request.tail.and_then(|tail| tail.value).unwrap_or_default())
}

async fn schema(_: &Context, request: Graph) -> Result<Nested> {
    Ok(Nested {
        count: Some(request.items.len() as i32),
        next: Some(request),
    })
}

async fn nested(_: &Context, request: Nested) -> Result<Graph> {
    Ok(request.next.unwrap_or_default())
}

async fn echo(ctx: &Context, request: Value) -> Result<Value> {
    if request.value == b"scope" {
        return Ok(Value { value: ctx.scope()?.as_bytes().to_vec() });
    }
    Ok(request)
}

async fn children(ctx: &Context, _: Value) -> Result<Value> {
    let first = ctx.operation(HostEcho { value: vec![1] });
    let second = ctx.operation(HostEcho { value: vec![2] });
    let (first, second) = futures_util::future::try_join(first, second).await?;
    Ok(Value {
        value: [first.value, second.value].concat(),
    })
}

async fn cancel(ctx: &Context, request: Value) -> Result<Value> {
    ctx.operation(HostPending { value: request.value }).await
}

async fn child_failure(ctx: &Context, request: Value) -> Result<Value> {
    ctx.operation(HostFail { value: request.value }).await
}

async fn failure(_: &Context, _: Value) -> Result<Value> {
    Err(std::io::Error::other("Fixture Failure").into())
}

fn fixture_failure() -> Failure {
    Failure {
        classification: Classification::Permanent as i32,
        code: "fixture_failure".into(),
        message: "Fixture Failed".into(),
        action: "Use Another Input".into(),
        operation: "conformance.failure".into(),
        plugin: "conformance".into(),
        cause: Some(Box::new(Failure {
            classification: Classification::Transient as i32,
            code: "fixture_cause".into(),
            message: "Fixture Cause".into(),
            action: "Retry".into(),
            operation: "conformance.host.fail".into(),
            plugin: "host".into(),
            ..Default::default()
        })),
        details: HashMap::from([("fixture".into(), "value".into())]),
        diagnostics: "Fixture Diagnostics".into(),
        retry: None,
    }
}

async fn sequence(ctx: &Context) -> Result<Value> {
    Ok(Value {
        value: ctx.sequence().to_le_bytes().to_vec(),
    })
}

/// Each Sample Holds as Many Bytes as Its Sequence, So a Grant Can Exceed the harmos::sdk::Message Size.
async fn oversized(ctx: &Context) -> Result<Value> {
    Ok(Value { value: vec![0; ctx.sequence() as usize] })
}

async fn window(_: &Context, window: &Window) -> Result<Values> {
    Ok(Values {
        value: (0..window.count).map(|index| (window.sequence + index).to_le_bytes().to_vec()).collect(),
    })
}

async fn device(ctx: &Context, publisher: Publisher<Value>) -> Result<()> {
    publisher.publish(Value { value: b"device".to_vec() }).await?;
    ctx.cancelled().await;
    Ok(())
}

/* === Tests === */

async fn resources(ctx: &Context, request: Value) -> Result<Value> {
    ctx.set(request.clone());
    ctx.operation(HostEcho { value: request.value }).await?;
    Ok((*ctx.get::<Value>()?).clone())
}

async fn cancel_reason(ctx: &Context, request: Value) -> Result<Value> {
    ctx.operation(HostEcho { value: request.value }).await?;
    Ok(Value {
        value: ctx.cancelled().await.into_bytes(),
    })
}

async fn watch(context: &Context, request: Value) -> Result<Value> {
    let mut watching = context.watch(HostWatch { value: request.value.clone() }, std::num::NonZeroUsize::new(4096).unwrap()).await?;
    let mut value = Vec::new();
    while let Some(item) = watching.next().await? {
        value.extend(item.value);
        if request.value == b"cancel" {
            break;
        }
    }
    Ok(Value { value })
}

async fn local(context: &Context, request: Value) -> Result<Value> {
    let _ = context;
    Ok(request)
}

async fn peer_call(context: &Context, request: Value) -> Result<Value> {
    match request.value.as_slice() {
        b"public" => {
            context
                .operation(PeerPublic {
                    value: context.scope()?.as_bytes().to_vec(),
                })
                .await
        }
        b"protected" => context.operation(PeerProtected { value: request.value }).await,
        b"self" => context.operation(OwnProtected { value: request.value }).await,
        _ => context.operation(PeerLocal { value: request.value }).await,
    }
}

async fn settings_read(context: &Context, _: Value) -> Result<Value> {
    let settings =
        context.settings().list().await?.value.ok_or_else(|| harmos::sdk::Error::Invalid("List Settings: Values Missing".into()))?;
    Ok(Value { value: settings.encode_to_vec() })
}

async fn discover(context: &Context, _: Value) -> Result<Value> {
    let first = context
        .host()
        .operations
        .list()
        .await?
        .into_iter()
        .next()
        .and_then(|entry| entry.contract)
        .ok_or_else(|| harmos::sdk::Error::Invalid("List Operations: Contract Missing".into()))?;
    let selected = context
        .host()
        .operations
        .get(first.id.clone())
        .await?
        .contract
        .ok_or_else(|| harmos::sdk::Error::Invalid("Get Operation: Contract Missing".into()))?;
    if first != selected {
        return Err(harmos::sdk::Error::Invalid("Get Operation: Metadata Changed".into()));
    }
    Ok(Value { value: first.id.into_bytes() })
}

async fn window_children(context: &Context) -> Result<Value> {
    let (first, second) = tokio::join!(context.operation(HostEcho { value: vec![1] }), context.operation(HostEcho { value: vec![2] }));
    let mut value = first?.value;
    value.extend(second?.value);
    Ok(Value { value })
}

async fn window_context(context: &Context) -> Result<Value> {
    let echo = context
        .operation(HostEcho {
            value: context.scope()?.as_bytes().to_vec(),
        })
        .await?
        .encode_to_vec();
    let clock = TimeGetResponse {
        now: Some(context.host().time.get().await?),
    }
    .encode_to_vec();
    let settings = context.settings().list().await?.encode_to_vec();
    let mut value = Vec::new();
    for payload in [echo, clock, settings] {
        let length =
            u32::try_from(payload.len()).map_err(|error| harmos::sdk::Error::Invalid(format!("Encode Window Context: {error}")))?;
        value.extend(length.to_le_bytes());
        value.extend(payload);
    }
    Ok(Value { value })
}

async fn window_failure(context: &Context) -> Result<Value> {
    match context.operation(HostFail { value: Vec::new() }).await {
        Err(harmos::sdk::Error::Failure(failure)) => Ok(Value { value: failure.encode_to_vec() }),
        Err(error) => Err(error),
        Ok(_) => Err(harmos::sdk::Error::Invalid("Call Failure Fixture: Expected Failure".into())),
    }
}

async fn window_watch(context: &Context) -> Result<Value> {
    let mut watching = context
        .watch(
            HostWatch {
                value: context.scope()?.as_bytes().to_vec(),
            },
            NonZeroUsize::new(4096).unwrap(),
        )
        .await?;
    let mut value = Vec::new();
    while let Some(item) = watching.next().await? {
        value.extend(item.value);
    }
    Ok(Value { value })
}

async fn window_cancel(context: &Context) -> Result<Value> {
    {
        let pending = context.operation(HostPending { value: Vec::new() });
        let release = context.operation(HostEcho { value: b"release".to_vec() });
        tokio::pin!(pending, release);
        tokio::select! {
            biased;
            result = &mut pending => { result?; return Err(harmos::sdk::Error::Invalid("Cancel Window Child: Pending Child Answered".into())); },
            result = &mut release => { result?; },
        }
    }
    let pending = context.operation(HostPending { value: Vec::new() });
    tokio::pin!(pending);
    futures_util::future::poll_fn(|cx| match pending.as_mut().poll(cx) {
        Poll::Ready(result) => Poll::Ready(result.map(|_| ())),
        Poll::Pending => Poll::Ready(Ok(())),
    })
    .await?;
    Ok(Value { value: b"cancelled".to_vec() })
}

async fn untyped_call(context: &Context, request: Value) -> Result<Value> {
    let request: serde_json::Value = serde_json::from_slice(&request.value).expect("Conformance JSON Request");
    let operation = request["operation"].as_str().expect("Conformance Operation Identifier");
    match context.operation(harmos::sdk::untyped(operation, request["payload"].clone())).await {
        Ok(reply) => Ok(Value {
            value: serde_json::to_vec(&reply).expect("Conformance JSON Reply"),
        }),
        Err(harmos::sdk::Error::Failure(failure)) => Ok(Value { value: failure.encode_to_vec() }),
        Err(error) => Err(error),
    }
}
