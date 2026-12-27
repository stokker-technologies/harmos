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

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    collections::BTreeMap,
    marker::PhantomData,
    mem, result,
    sync::{Arc, Mutex, OnceLock},
};

// Third Party Imports
use prost_types::{Duration, FileDescriptorSet, Timestamp};
use tokio::sync::{self, mpsc::Sender};
use tonic::Status;

// Local Imports
use crate::sdk::{
    Context, Message, Result,
    columns::Columns,
    operation::{Handler, LocalFuture},
};
use harmos_protocol::model::StreamDeclaration;
use harmos_protocol::plugin::{self, CollectionBatch, CollectionRows, SampleBatch};
use harmos_protocol::transfer;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A Typed Stream; Compose It With `..Stream::new(id)`.
pub struct Stream<T: Message> {
    pub id: String,
    pub description: String,
    /// Publishes Rows When the Device Has Them; an Observer Samples Them Instead.
    pub producer: Option<Producer<T>>,
}

/// A Device Handler That Publishes a Stream's Rows.
pub struct Producer<T: Message> {
    handler: Arc<dyn Handler>,
    marker: PhantomData<fn() -> T>,
}

/// Answers Each Granted Window With Its Samples as Columns; Compose It With `..Observer::new(&stream, handler)`.
#[derive(Clone)]
pub struct Observer {
    pub sampler: Sampler,
    pub interval: Option<Duration>,
    /// Names a Plugin Duration Setting That Overrides the Interval.
    pub interval_setting: String,
    /// Names a Plugin Duration Setting That Overrides the Host's Window Length.
    pub window_setting: String,
    pub on_start: Option<Hook>,
    pub on_stop: Option<Hook>,
    /// Ends Sampling at the First Failure; by Default It Leaves a Hole and Sampling Continues.
    pub strict: bool,
}

/// One Handler Publishing Zero or More Rows to Each Declared Stream per Tick; Compose It With `..Collection::new(handler)`.
pub struct Collection {
    pub streams: Vec<CollectionStream>,
    pub sampler: Sampler,
    pub interval: Option<Duration>,
    pub interval_setting: String,
    pub window_setting: String,
    pub on_start: Option<Hook>,
    pub on_stop: Option<Hook>,
    pub strict: bool,
}

/// One Stream a Collection Fills, Converted From Its Typed `Stream`.
pub struct CollectionStream(pub(crate) StreamDefinition);

/// The Typed Sampling Handler of an Observer or a Collection.
#[derive(Clone)]
pub struct Sampler {
    pub(crate) stream: String,

    #[cfg_attr(
        target_arch = "wasm32",
        allow(dead_code, reason = "guest metadata rejects observers; native Samples dispatch owns this handler")
    )]
    pub(crate) handler: Arc<dyn Handler>,

    pub(crate) columns: Option<result::Result<Columns, String>>,
    /// The Collection's Streams and Their Row Types, Set When It Registers.
    pub(crate) members: Arc<OnceLock<BTreeMap<String, String>>>,

    #[cfg_attr(
        target_arch = "wasm32",
        allow(dead_code, reason = "guest metadata rejects observers; native Samples demands own this count")
    )]
    pub(crate) active: Arc<sync::Mutex<usize>>,
}

/// Runs When a Stream's First Listener Arrives or Its Last One Leaves, or When a Guest Shuts Down.
#[derive(Clone)]
pub struct Hook(pub(crate) Arc<dyn Handler>);

/// An Owned Typed Publication Handle for One Collection Tick.
#[derive(Clone)]
pub struct CollectionOutput {
    members: Arc<OnceLock<BTreeMap<String, String>>>,
    tick: Arc<Mutex<Tick>>,
}

struct Tick {
    rows: BTreeMap<String, Vec<Vec<u8>>>,
    bytes: usize,
    failed: Option<Status>,
    closed: bool,
}

struct TickScope(Arc<Mutex<Tick>>);

struct Collect<H> {
    handler: H,
    members: Arc<OnceLock<BTreeMap<String, String>>>,
}

struct Run<H>(H);

/// One Granted Window: `count` Samples, the First at `start`, Each One `period` Later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub start: Timestamp,
    pub period: Duration,
    pub count: u64,
    /// The One-Based Sequence of the Window's First Sample Within Its Samples Call.
    pub sequence: u64,
}

pub struct Publisher<T: Message> {
    output: Sender<(Vec<u8>, Option<Timestamp>)>,
    marker: PhantomData<fn() -> T>,
}

#[derive(Clone)]
pub(crate) struct StreamDefinition {
    pub declaration: StreamDeclaration,
    pub types: FileDescriptorSet,
    pub producer: Option<Arc<dyn Handler>>,
}

/// A Window's Answer Before Splitting: Consecutive Runs of Sampled Columns, or the Failure That Leaves Them a Hole.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Runs {
    #[prost(message, repeated, tag = "1")]
    pub runs: Vec<SampleBatch>,
}

/// Calls a One-Sample Observer Once per Sample of the Window, Then Transposes Each Run of Rows.
struct Observe<T, H> {
    handler: H,
    columns: Option<Columns>,
    marker: PhantomData<fn() -> T>,
}
/// Calls a Window Observer Once per Window.
struct ObserveWindow<C, H> {
    handler: H,
    marker: PhantomData<fn() -> C>,
}
struct Produce<T, H> {
    handler: H,
    marker: PhantomData<fn() -> T>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<T: Message> Clone for Stream<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            description: self.description.clone(),
            producer: self.producer.clone(),
        }
    }
}

impl<T: Message> Clone for Producer<T> {
    fn clone(&self) -> Self {
        Self {
            handler: self.handler.clone(),
            marker: PhantomData,
        }
    }
}

impl Drop for TickScope {
    fn drop(&mut self) {
        // Cancellation and Panics Discard the Entire Tick, Including a Poisoned Encoder's Buffer.
        let mut tick = self.0.lock().unwrap_or_else(|error| error.into_inner());
        tick.closed = true;
        tick.rows.clear();
    }
}

impl<T: Message> Stream<T> {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            description: String::new(),
            producer: None,
        }
    }
}

impl<T: Message> Producer<T> {
    pub fn new<H>(handler: H) -> Self
    where
        H: for<'a> AsyncFn(&'a Context, Publisher<T>) -> Result<()> + Send + Sync + 'static,
    {
        Self {
            handler: Arc::new(Produce { handler, marker: PhantomData }),
            marker: PhantomData,
        }
    }
}

impl<T: Message> From<Stream<T>> for StreamDefinition {
    fn from(stream: Stream<T>) -> Self {
        Self {
            declaration: StreamDeclaration {
                id: stream.id,
                row: T::name(),
                description: stream.description,
                ..Default::default()
            },
            types: T::types(),
            producer: stream.producer.map(|producer| producer.handler),
        }
    }
}

impl<T: Message> From<Stream<T>> for CollectionStream {
    fn from(stream: Stream<T>) -> Self {
        Self(stream.into())
    }
}

impl Observer {
    /// Observe One Sample per Call; the SDK Calls It for Each Sample of a Window, in Order.
    pub fn new<T, H>(stream: &Stream<T>, handler: H) -> Self
    where
        T: Message,
        H: for<'a> AsyncFn(&'a Context) -> Result<T> + Send + Sync + 'static,
    {
        let columns = Columns::of::<T>();
        let handler = Observe {
            handler,
            columns: columns.clone().ok(),
            marker: PhantomData,
        };
        Self::sampling(stream, handler, columns)
    }

    /// Observe a Whole Window per Call; `C` Repeats Every Field of `T` With Its Number and Type.
    pub fn window<T, C, H>(stream: &Stream<T>, handler: H) -> Self
    where
        T: Message,
        C: Message,
        H: for<'a> AsyncFn(&'a Context, &'a Window) -> Result<C> + Send + Sync + 'static,
    {
        let columns = Columns::of::<T>().and_then(|columns| columns.check::<C>().map(|()| columns));
        Self::sampling(stream, ObserveWindow { handler, marker: PhantomData }, columns)
    }

    fn sampling<T: Message>(stream: &Stream<T>, handler: impl Handler + 'static, columns: result::Result<Columns, String>) -> Self {
        Self {
            sampler: Sampler {
                stream: stream.id.clone(),
                handler: Arc::new(handler),
                columns: Some(columns),
                members: Default::default(),
                active: Default::default(),
            },
            interval: None,
            interval_setting: String::new(),
            window_setting: String::new(),
            on_start: None,
            on_stop: None,
            strict: false,
        }
    }
}

impl Collection {
    pub fn new<H>(handler: H) -> Self
    where
        H: for<'a> AsyncFn(&'a Context, CollectionOutput) -> Result<()> + Send + Sync + 'static,
    {
        let members = Arc::new(OnceLock::new());
        Self {
            streams: Vec::new(),
            sampler: Sampler {
                stream: String::new(),
                handler: Arc::new(Collect { handler, members: members.clone() }),
                columns: None,
                members,
                active: Default::default(),
            },
            interval: None,
            interval_setting: String::new(),
            window_setting: String::new(),
            on_start: None,
            on_stop: None,
            strict: false,
        }
    }
}

impl Hook {
    pub fn new<H>(hook: H) -> Self
    where
        H: for<'a> AsyncFn(&'a Context) -> Result<()> + Send + Sync + 'static,
    {
        Self(Arc::new(Run(hook)))
    }
}

impl CollectionOutput {
    /// Publish a Registered Member's Typed Row; Errors Are Returned by the Handler's Completion.
    pub fn publish<T: Message>(&self, stream: &Stream<T>, value: T) {
        let id = &stream.id;
        let mut tick = self.tick.lock().expect("collection output lock is healthy");
        if tick.closed || tick.failed.is_some() {
            return;
        }
        if self.members.get().and_then(|members| members.get(id)) != Some(&T::name()) {
            tick.failed = Some(Status::invalid_argument(format!(
                "Publish Collection Row `{id}`: select a declared member with its registered message type"
            )));
            return;
        }
        let row = value.encode_to_vec();
        // Include the Row, Group and Response Framing Before Retaining Its Bytes.
        let bytes = tick.bytes.saturating_add(row.len()).saturating_add(id.len()).saturating_add(32);
        if bytes > transfer::default_message_bytes().get() {
            tick.failed = Some(Status::resource_exhausted(format!(
                "Publish Collection Row `{id}`: reduce rows per tick to fit the carrier message ceiling"
            )));
            return;
        }
        tick.bytes = bytes;
        tick.rows.entry(id.clone()).or_default().push(row);
    }
}

impl<H> Handler for Collect<H>
where
    H: for<'a> AsyncFn(&'a Context, CollectionOutput) -> Result<()> + Send + Sync + 'static,
{
    fn validate(&self, _: &[u8]) -> result::Result<(), Status> {
        Ok(())
    }

    fn execute<'a>(&'a self, context: &'a Context, payload: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let window = Window::decode(&payload)?;
            let output = context.samples.as_ref().expect("collection window output");
            let mut sample = context.clone();
            for offset in 0..window.count {
                sample.sequence = window.sequence + offset;
                let tick = Arc::new(Mutex::new(Tick {
                    rows: BTreeMap::new(),
                    bytes: 32,
                    failed: None,
                    closed: false,
                }));
                let publisher = CollectionOutput {
                    members: self.members.clone(),
                    tick: tick.clone(),
                };
                let _tick = TickScope(tick.clone());
                let result = (self.handler)(&sample, publisher).await;
                let (rows, failure) = {
                    let mut tick = tick.lock().expect("collection output lock is healthy");
                    tick.closed = true;
                    let failure = match result {
                        Ok(()) => None,
                        Err(error) if context.strict => return Err(error),
                        Err(error) => Some(error.to_string()),
                    };
                    if let Some(error) = tick.failed.take() {
                        return Err(error.into());
                    }
                    // A Failed Tick Is a Hole, So Rows Published Before the Failure Are Dropped.
                    (
                        if failure.is_none() {
                            mem::take(&mut tick.rows)
                        } else {
                            BTreeMap::new()
                        },
                        failure,
                    )
                };
                let batch = CollectionBatch {
                    offset,
                    last: offset + 1 == window.count,
                    streams: rows.into_iter().map(|(stream, rows)| CollectionRows { stream, rows }).collect(),
                    failure,
                };
                let bytes = prost::Message::encode_to_vec(&batch);
                output.send((bytes, None)).await.map_err(|_| Status::cancelled("Collection Demand Closed"))?;
            }
            Ok(Vec::new())
        })
    }
}

impl<H> Handler for Run<H>
where
    H: for<'a> AsyncFn(&'a Context) -> Result<()> + Send + Sync + 'static,
{
    fn validate(&self, _: &[u8]) -> result::Result<(), Status> {
        Ok(())
    }
    fn execute<'a>(&'a self, context: &'a Context, _: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            (self.0)(context).await?;
            Ok(Vec::new())
        })
    }
}

impl Window {
    pub(crate) fn decode(payload: &[u8]) -> Result<Self> {
        let window = <plugin::Window as prost::Message>::decode(payload).map_err(|error| crate::sdk::Error::Invalid(error.to_string()))?;
        Ok(Self {
            start: window.start.unwrap_or_default(),
            period: window.period.unwrap_or_default(),
            count: window.count,
            sequence: window.sequence,
        })
    }
}

impl<T: Message> Publisher<T> {
    pub async fn publish(&self, value: T) -> Result<()> {
        self.publish_at(value, None).await
    }

    pub async fn publish_at(&self, value: T, at: Option<Timestamp>) -> Result<()> {
        if let Some(at) = at {
            validate_timestamp(at)?;
        }
        self.output.send((value.encode_to_vec(), at)).await.map_err(|_| Status::cancelled("Demand Closed").into())
    }
}

impl<T, H> Handler for Observe<T, H>
where
    T: Message,
    H: for<'a> AsyncFn(&'a Context) -> Result<T> + Send + Sync + 'static,
{
    fn validate(&self, _: &[u8]) -> result::Result<(), Status> {
        Ok(())
    }
    fn execute<'a>(&'a self, context: &'a Context, payload: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let window = Window::decode(&payload)?;
            let columns =
                self.columns.as_ref().ok_or_else(|| crate::sdk::Error::Invalid("Answer Sample Window: the row has no columns".into()))?;
            let mut sample = context.clone();
            let mut runs: Vec<(SampleBatch, Vec<Vec<u8>>)> = Vec::new();
            for index in 0..window.count {
                sample.sequence = window.sequence + index;
                let (row, failure) = match (self.handler)(&sample).await {
                    Ok(row) => (Some(row.encode_to_vec()), None),
                    Err(error) if context.strict => return Err(error),
                    Err(error) => (None, Some(error.to_string())),
                };
                match runs.last_mut() {
                    Some((run, rows)) if run.failure.is_some() == failure.is_some() => {
                        run.count += 1;
                        rows.extend(row);
                    }
                    _ => runs.push((
                        SampleBatch {
                            offset: index,
                            count: 1,
                            failure,
                            ..Default::default()
                        },
                        row.into_iter().collect(),
                    )),
                }
            }
            let mut answer = Runs::default();
            for (mut run, rows) in runs {
                if run.failure.is_none() {
                    run.columns = prost::Message::encode_to_vec(&columns.transpose(&rows)?);
                }
                answer.runs.push(run);
            }
            Ok(prost::Message::encode_to_vec(&answer))
        })
    }
}

impl<C, H> Handler for ObserveWindow<C, H>
where
    C: Message,
    H: for<'a> AsyncFn(&'a Context, &'a Window) -> Result<C> + Send + Sync + 'static,
{
    fn validate(&self, _: &[u8]) -> result::Result<(), Status> {
        Ok(())
    }
    fn execute<'a>(&'a self, context: &'a Context, payload: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let window = Window::decode(&payload)?;
            let run = match (self.handler)(context, &window).await {
                Ok(columns) => SampleBatch {
                    count: window.count,
                    columns: columns.encode_to_vec(),
                    ..Default::default()
                },
                Err(error) if context.strict => return Err(error),
                Err(error) => SampleBatch {
                    count: window.count,
                    failure: Some(error.to_string()),
                    ..Default::default()
                },
            };
            Ok(prost::Message::encode_to_vec(&Runs { runs: vec![run] }))
        })
    }
}

impl<T, H> Handler for Produce<T, H>
where
    T: Message,
    H: for<'a> AsyncFn(&'a Context, Publisher<T>) -> Result<()> + Send + Sync + 'static,
{
    fn validate(&self, _: &[u8]) -> result::Result<(), Status> {
        Ok(())
    }
    fn execute<'a>(&'a self, context: &'a Context, _: Vec<u8>) -> LocalFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let publisher = Publisher {
                output: context.samples.as_ref().expect("Publication Output").clone(),
                marker: PhantomData,
            };
            (self.handler)(context, publisher).await?;
            Ok(Vec::new())
        })
    }
}

/* === Public Functions === */

pub(crate) fn validate_timestamp(at: Timestamp) -> result::Result<(), Status> {
    if at.nanos < 0 || at.nanos >= 1_000_000_000 || !(-62_135_596_800..=253_402_300_799).contains(&at.seconds) {
        return Err(Status::invalid_argument("Invalid Timestamp"));
    }
    Ok(())
}

/* === Private Functions === */

/* === Tests === */
