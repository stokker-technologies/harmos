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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

// Third Party Imports
use futures_core::Stream;
use tokio::sync::{RwLock, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tracing::Instrument;

// Local Imports
use super::ManagedState;
use super::plugin;
use super::transaction::TransactionError;
use super::writer::{Admission, Direction, Refusal, Request};
use super::{
    At, CausationId, CorrelationId, DecodeError, DefinitionId, Entry, Error, Focus, Inverting, Position, PreparationError, Prepared,
    PrincipalId, ReadRequest, Reads, Receipt, Recorded, RequestKey, Reversals, Tail, Transaction, Undos, capture, dispatch, history,
    writer,
};
use crate::Application;
use crate::supervision::executor::InContext;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Answer<T, E> = oneshot::Receiver<Result<T, E>>;

/* === Structs === */

pub(crate) struct TrackedState<A: Application> {
    pub(crate) state: RwLock<At<A::State>>,
    pub(crate) plugins: RwLock<plugin::Values>,
    pub(crate) plugin_storage: Option<crate::storage::StorageManager>,
    pub(crate) tail: RwLock<Tail<A>>,
    pub(super) applied: watch::Sender<Position>,
    pub(super) stored: watch::Receiver<Position>,
    pub(super) poisoned: AtomicBool,
    pub(crate) sealing: watch::Sender<bool>,
    pub(super) capture_failed: Arc<AtomicBool>,
    pub(super) capture_progress: Option<watch::Receiver<Result<Position, crate::state::CaptureError>>>,
    pub(super) catalog: Arc<dispatch::Dispatch<A, crate::storage::Payload<A>>>,
    pub(super) reads: Reads<A>,
    pub(super) record_preparation: Arc<tokio::sync::Semaphore>,
    pub(super) clock: crate::clock::Clock,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Context {
    pub(super) principal: Option<PrincipalId>,
    pub(super) correlation: Option<CorrelationId>,
    pub(super) causation: Option<CausationId>,
}

pub struct StateManager<A: Application> {
    handles: Arc<()>,
    record_schemas: Arc<crate::records::Registry>,
    pub(super) writer: mpsc::Sender<writer::QueuedRequest<A>>,
    pub(super) context: Context,
    pub(super) tracked: Arc<TrackedState<A>>,
}

pub(crate) struct Feed<A: Application> {
    pub(super) tracked: Arc<TrackedState<A>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl<A: Application> TrackedState<A> {
    pub(super) fn unavailable<E>(&self) -> Error<E> {
        if self.capture_failed.load(Ordering::Acquire) { Error::CaptureFailed } else { Error::Unavailable }
    }

    pub(super) fn poison(&self) {
        self.poisoned.store(true, Ordering::Release);
    }

    pub(crate) fn poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }
}

impl<A: Application> StateManager<A> {
    pub fn state(&self) -> ManagedState<A> {
        ManagedState::new(Arc::clone(&self.tracked))
    }

    pub(crate) fn handle_probe(&self) -> Weak<()> {
        Arc::downgrade(&self.handles)
    }

    pub(crate) fn record_schemas(&self) -> Arc<crate::records::Registry> {
        Arc::clone(&self.record_schemas)
    }

    // The private boot boundary receives already-owned journal components.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start(
        origin: At<A::State>, plugins: plugin::Values, inverses: Inverting<A>, undos: Undos<A>, requests: usize, tail: Tail<A>,
        durability: Option<watch::Receiver<Position>>, catalog: Arc<dispatch::Dispatch<A, crate::storage::Payload<A>>>,
        capture: Option<capture::Declaration<A>>, storage: Option<crate::storage::StorageManager>,
        schema_settings: Arc<crate::config::SchemaSettings>, clock: crate::clock::Clock,
    ) -> (Self, JoinHandle<()>, mpsc::Receiver<ReadRequest<A>>) {
        let position = origin.position;
        let (sender, receiver) = mpsc::channel(requests.max(1));
        let (reads, history) = Reads::channel(requests);
        let (applied, _) = watch::channel(position);
        let (durable, bridged) = watch::channel(position);
        let stored = durability.unwrap_or(bridged);
        let capture_failed = Arc::new(AtomicBool::new(false));
        let capture = capture.map(|capture| capture.start(capture_failed.clone(), position));
        let plugin_storage = matches!(capture.as_ref(), Some(capture::Capture::Managed { .. })).then(|| storage.clone()).flatten();
        let tracked = Arc::new(TrackedState {
            plugins: RwLock::new(plugins),
            plugin_storage,
            state: RwLock::new(origin),
            tail: RwLock::new(tail),
            applied,
            stored,
            poisoned: AtomicBool::new(false),
            sealing: watch::channel(false).0,
            capture_failed,
            capture_progress: capture.as_ref().map(capture::Capture::progress),
            record_preparation: Arc::new(tokio::sync::Semaphore::new(1)),
            catalog,
            reads,
            clock,
        });
        let running = tokio::spawn(writer::run(receiver, Arc::clone(&tracked), durable, inverses, undos, capture).in_current_context());

        (
            Self {
                handles: Arc::new(()),
                record_schemas: Arc::new(crate::records::Registry::new(storage, schema_settings)),
                writer: sender,
                context: Context::default(),
                tracked,
            },
            running,
            history,
        )
    }

    #[tracing::instrument(target = "harmos::state", name = "state.commit", level = "debug", skip_all)]
    pub async fn commit<T>(&self, transaction: T) -> Result<Receipt, Error<T::Error>>
    where
        T: Transaction<A::State> + Into<A::Transaction>,
        T::Error: From<TransactionError<A>>,
    {
        self.request(None, crate::operations::Response::new(transaction.into())).await
    }

    #[tracing::instrument(target = "harmos::state", name = "state.commit_keyed", level = "debug", skip_all)]
    pub async fn commit_keyed<T>(&self, key: RequestKey, transaction: T) -> Result<Receipt, Error<T::Error>>
    where
        T: Transaction<A::State> + Into<A::Transaction>,
        T::Error: From<TransactionError<A>>,
    {
        self.request(Some(key), crate::operations::Response::new(transaction.into())).await
    }

    // Commits a transaction projected from an external owner without copying its payload.
    //
    // After queue acceptance, cancelling this caller does not release the owner:
    // writer, capture and history references retain it until their last transaction
    // handle drops. Allocations made while applying the transaction remain separate.
    pub async fn commit_owned(
        &self, transaction: crate::operations::Response<A::Transaction>,
    ) -> Result<Receipt, Error<<A::Transaction as Transaction<A::State>>::Error>> {
        self.request(None, transaction).await
    }

    // Commits an externally owned transaction with the existing request-key deduplication.
    //
    // Accepted work retains its owner through writer, capture and history references
    // despite caller cancellation. A duplicate key releases the unused supplied owner;
    // this does not account for allocations made while applying a transaction.
    pub async fn commit_keyed_owned(
        &self, key: RequestKey, transaction: crate::operations::Response<A::Transaction>,
    ) -> Result<Receipt, Error<<A::Transaction as Transaction<A::State>>::Error>> {
        self.request(Some(key), transaction).await
    }

    pub(crate) fn record_resources(&self) -> (Arc<dispatch::Dispatch<A, crate::storage::Payload<A>>>, Arc<tokio::sync::Semaphore>) {
        (Arc::clone(&self.tracked.catalog), Arc::clone(&self.tracked.record_preparation))
    }

    #[tracing::instrument(target = "harmos::state", name = "state.append_prepared", level = "debug", skip_all)]
    pub(crate) async fn append_prepared(
        &self, value: Recorded<A>, prepared: Prepared, permit: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<Receipt, Error> {
        let (reply, answer) = oneshot::channel();
        let request = Request::Record {
            value: Box::new(value),
            prepared,
            plugin: None,
            preparation: permit,
            context: self.context.clone(),
            reply,
        };

        let waiting = self.writer.reserve().instrument(tracing::debug_span!(target: "harmos::state", "state.admission_wait"));
        let permit = match waiting.await {
            Ok(permit) => permit,
            Err(_) => return Err(self.unavailable()),
        };
        let queued = tracing::debug_span!(target: "harmos::state", "state.queue");
        permit.send((request, crate::supervision::executor::SpanContext::new(tracing::Span::current(), queued)));
        answer.await.map_err(|_| self.unavailable())?.map_err(|error| match error {
            writer::RecordRefusal::Preparation(error) => preparation(error),
            writer::RecordRefusal::Plugin(_) => unreachable!("ordinary records do not compare plugin revisions"),
        })
    }

    pub fn decode_transaction(&self, id: &DefinitionId, version: u32, bytes: &[u8]) -> Result<A::Transaction, DecodeError> {
        self.tracked.catalog.decode_transaction(id, version, bytes)
    }

    pub async fn query<X>(&self, after: Position) -> impl Iterator<Item = Result<Entry<X>, Error>>
    where
        X: Clone + Send + 'static,
    {
        self.query_through(after, self.applied()).await
    }

    #[tracing::instrument(target = "harmos::state", name = "state.query_through", level = "debug", skip_all)]
    pub async fn query_through<X>(&self, after: Position, through: Position) -> impl Iterator<Item = Result<Entry<X>, Error>>
    where
        X: Clone + Send + 'static,
    {
        if let Some(refused) = self.refuse_query(through) {
            return refused;
        }
        let scanned = self.tracked.tail.read().await.scan_through::<X>(after, through);
        match scanned {
            Err(Error::BeyondTail) => selected(self.tracked.reads.entries(after, through).await),
            scanned => found(scanned),
        }
    }

    // What `query` answers, for a thread outside any async context: the entries
    // committed after `after`, undo and redo included, so an application can
    // follow every change from the revision it last saw.
    pub fn blocking_query<X>(&self, after: Position) -> impl Iterator<Item = Result<Entry<X>, Error>>
    where
        X: Clone + Send + 'static,
    {
        self.blocking_query_through(after, self.applied())
    }

    pub fn blocking_query_through<X>(&self, after: Position, through: Position) -> impl Iterator<Item = Result<Entry<X>, Error>>
    where
        X: Clone + Send + 'static,
    {
        if let Some(refused) = self.refuse_query(through) {
            return refused;
        }
        let scanned = self.tracked.tail.blocking_read().scan_through::<X>(after, through);
        match scanned {
            Err(Error::BeyondTail) => selected(self.tracked.reads.blocking_entries(after, through)),
            scanned => found(scanned),
        }
    }

    fn refuse_query<X>(&self, through: Position) -> Option<std::vec::IntoIter<Result<Entry<X>, Error>>> {
        if self.tracked.poisoned() {
            return Some(vec![Err(self.unavailable())].into_iter());
        }
        if through > self.applied() {
            return Some(vec![Err(Error::FrontierAhead)].into_iter());
        }
        None
    }

    #[tracing::instrument(target = "harmos::state", name = "state.watch", level = "debug", skip_all)]
    pub fn watch<X>(&self, after: Position) -> impl Stream<Item = Result<Entry<X>, Error>>
    where
        X: Clone + Send + 'static,
    {
        history::watching(Arc::clone(&self.tracked), after)
    }

    pub fn applied(&self) -> Position {
        *self.tracked.applied.borrow()
    }

    pub(crate) fn progress(&self) -> watch::Receiver<Position> {
        self.tracked.applied.subscribe()
    }

    pub(crate) fn seal(&self) {
        self.tracked.sealing.send_replace(true);
    }

    pub(crate) fn feed(&self) -> Feed<A> {
        Feed { tracked: Arc::clone(&self.tracked) }
    }

    pub fn stored(&self) -> Position {
        *self.tracked.stored.borrow()
    }

    #[tracing::instrument(target = "harmos::state", name = "state.wait_until_stored", level = "debug", skip_all)]
    pub async fn wait_until_stored(&self, at: Position) {
        let mut stored = self.tracked.stored.clone();

        while *stored.borrow_and_update() < at {
            if stored.changed().await.is_err() {
                return;
            }
        }
    }

    #[tracing::instrument(target = "harmos::state", name = "state.undo", level = "debug", skip_all)]
    pub async fn undo(&self, principal: PrincipalId, focus: Focus<A>) -> Result<Receipt, Error<TransactionError<A>>> {
        self.revert(principal, focus, Direction::Undo).await
    }

    // Redo re-applies the principal's original transaction, not the inverse of
    // its undo, and captures a fresh inverse against the state it leaves, so the
    // next undo reverts what the redo applied. The original runs its ordinary
    // check against the current state; a refusal is a `RedoConflict` and appends
    // nothing. A new forward commit by the principal discards its redo branch.
    #[tracing::instrument(target = "harmos::state", name = "state.redo", level = "debug", skip_all)]
    pub async fn redo(&self, principal: PrincipalId, focus: Focus<A>) -> Result<Receipt, Error<TransactionError<A>>> {
        self.revert(principal, focus, Direction::Redo).await
    }

    // The blocking twins below serve a caller that owns no async context, such as
    // an application's UI thread: each waits on the same writer, in the same order,
    // as its async form. Calling one from inside an async task panics, as parking
    // an executor thread would stall the writer it waits on.

    pub fn blocking_commit<T>(&self, transaction: T) -> Result<Receipt, Error<T::Error>>
    where
        T: Transaction<A::State> + Into<A::Transaction>,
        T::Error: From<TransactionError<A>>,
    {
        self.request_blocking(None, crate::operations::Response::new(transaction.into()))
    }

    pub fn blocking_commit_owned(
        &self, transaction: crate::operations::Response<A::Transaction>,
    ) -> Result<Receipt, Error<TransactionError<A>>> {
        self.request_blocking(None, transaction)
    }

    pub fn blocking_undo(&self, principal: PrincipalId, focus: Focus<A>) -> Result<Receipt, Error<TransactionError<A>>> {
        self.revert_blocking(principal, focus, Direction::Undo)
    }

    pub fn blocking_redo(&self, principal: PrincipalId, focus: Focus<A>) -> Result<Receipt, Error<TransactionError<A>>> {
        self.revert_blocking(principal, focus, Direction::Redo)
    }

    #[tracing::instrument(target = "harmos::state", name = "state.reversals", level = "debug", skip_all)]
    pub async fn reversals(&self, principal: PrincipalId, focus: Focus<A>) -> Result<At<Reversals>, Error> {
        if self.tracked.poisoned() {
            return Err(self.unavailable());
        }
        let (reply, answer) = oneshot::channel();
        if self.enqueue(Request::Reversals { principal, focus, reply }).await.is_err() {
            return Err(self.unavailable());
        }
        answer.await.map_err(|_| self.unavailable())
    }

    pub fn blocking_reversals(&self, principal: PrincipalId, focus: Focus<A>) -> Result<At<Reversals>, Error> {
        if self.tracked.poisoned() {
            return Err(self.unavailable());
        }
        let (reply, answer) = oneshot::channel();
        if self.enqueue_blocking(Request::Reversals { principal, focus, reply }).is_err() {
            return Err(self.unavailable());
        }
        answer.blocking_recv().map_err(|_| self.unavailable())
    }

    pub fn as_principal(&self, principal: PrincipalId) -> Self {
        let mut scoped = self.clone();
        scoped.context.principal = Some(principal);
        scoped
    }

    pub fn caused_by(&self, cause: Position) -> Self {
        let mut scoped = self.clone();
        scoped.context.correlation = Some(CorrelationId(cause));
        scoped.context.causation = Some(CausationId(cause));
        scoped
    }

    #[tracing::instrument(target = "harmos::state", name = "state.revert", level = "debug", skip_all)]
    async fn revert(&self, principal: PrincipalId, focus: Focus<A>, direction: Direction) -> Result<Receipt, Error<TransactionError<A>>> {
        let (request, answer) = self.revert_request(principal, focus, direction);
        if self.enqueue(request).await.is_err() {
            return Err(self.unavailable());
        }
        self.reverted(direction, answer.await)
    }

    fn revert_blocking(
        &self, principal: PrincipalId, focus: Focus<A>, direction: Direction,
    ) -> Result<Receipt, Error<TransactionError<A>>> {
        let (request, answer) = self.revert_request(principal, focus, direction);
        if self.enqueue_blocking(request).is_err() {
            return Err(self.unavailable());
        }
        self.reverted(direction, answer.blocking_recv())
    }

    fn revert_request(&self, principal: PrincipalId, focus: Focus<A>, direction: Direction) -> (Request<A>, Answer<Receipt, Refusal<A>>) {
        let (reply, answer) = oneshot::channel();
        let request = Request::Revert {
            principal,
            focus,
            direction,
            context: self.context.clone(),
            reply,
        };
        (request, answer)
    }

    fn reverted(
        &self, direction: Direction, answer: Result<Result<Receipt, Refusal<A>>, oneshot::error::RecvError>,
    ) -> Result<Receipt, Error<TransactionError<A>>> {
        match answer {
            Ok(Ok(receipt)) => Ok(receipt),
            Ok(Err(Refusal::Preparation(refusal))) => Err(preparation(refusal)),
            Ok(Err(Refusal::Conflict(refusal))) => Err(match direction {
                Direction::Undo => Error::UndoConflict(refusal),
                Direction::Redo => Error::RedoConflict(refusal),
            }),
            Ok(Err(Refusal::Nothing)) => Err(match direction {
                Direction::Undo => Error::NothingToUndo,
                Direction::Redo => Error::NothingToRedo,
            }),
            Err(_) => Err(self.unavailable()),
        }
    }

    // Hands a request to the writer, waiting for queue capacity without blocking the executor.
    async fn enqueue(&self, request: Request<A>) -> Result<(), ()> {
        let waiting = self.writer.reserve().instrument(tracing::debug_span!(target: "harmos::state", "state.admission_wait"));
        let permit = waiting.await.map_err(|_| ())?;
        let queued = tracing::debug_span!(target: "harmos::state", "state.queue");
        permit.send((request, crate::supervision::executor::SpanContext::new(tracing::Span::current(), queued)));
        Ok(())
    }

    // Hands a request to the writer from a thread outside any async context,
    // parking that thread while the queue is full.
    fn enqueue_blocking(&self, request: Request<A>) -> Result<(), ()> {
        let queued = tracing::debug_span!(target: "harmos::state", "state.queue");
        let traced = crate::supervision::executor::SpanContext::new(tracing::Span::current(), queued);
        self.writer.blocking_send((request, traced)).map_err(|_| ())
    }

    #[tracing::instrument(target = "harmos::state", name = "state.wait_until_captured", level = "debug", skip_all)]
    pub async fn wait_until_captured(&self, through: Position) -> Result<(), crate::state::CaptureError> {
        let Some(mut progress) = self.tracked.capture_progress.clone() else {
            return Ok(());
        };
        loop {
            if (*progress.borrow_and_update())? >= through {
                return Ok(());
            }
            if progress.changed().await.is_err() {
                return Err(crate::state::CaptureError::Failed);
            }
        }
    }

    pub fn capture_status(&self) -> Result<(), crate::state::CaptureError> {
        if self.tracked.capture_failed.load(Ordering::Acquire) { Err(crate::state::CaptureError::Failed) } else { Ok(()) }
    }

    fn unavailable<E>(&self) -> Error<E> {
        if self.capture_status().is_err() { Error::CaptureFailed } else { Error::Unavailable }
    }

    pub(crate) async fn request<E>(
        &self, key: Option<RequestKey>, transaction: crate::operations::Response<A::Transaction>,
    ) -> Result<Receipt, Error<E>>
    where
        E: From<TransactionError<A>>,
    {
        let (request, answer) = self.commit_request(key, transaction);
        if self.enqueue(request).await.is_err() {
            return Err(self.unavailable());
        }
        self.admitted(answer.await)
    }

    fn request_blocking<E>(
        &self, key: Option<RequestKey>, transaction: crate::operations::Response<A::Transaction>,
    ) -> Result<Receipt, Error<E>>
    where
        E: From<TransactionError<A>>,
    {
        let (request, answer) = self.commit_request(key, transaction);
        if self.enqueue_blocking(request).is_err() {
            return Err(self.unavailable());
        }
        self.admitted(answer.blocking_recv())
    }

    fn commit_request(
        &self, key: Option<RequestKey>, transaction: crate::operations::Response<A::Transaction>,
    ) -> (Request<A>, Answer<Receipt, Admission<A>>) {
        let (reply, answer) = oneshot::channel();
        let request = Request::Commit {
            transaction,
            key,
            context: self.context.clone(),
            reply,
        };
        (request, answer)
    }

    fn admitted<E>(&self, answer: Result<Result<Receipt, Admission<A>>, oneshot::error::RecvError>) -> Result<Receipt, Error<E>>
    where
        E: From<TransactionError<A>>,
    {
        match answer {
            Ok(Ok(receipt)) => Ok(receipt),
            Ok(Err(Admission::Rejected(refusal))) => Err(Error::Rejected(E::from(refusal))),
            Ok(Err(Admission::Preparation(refusal))) => Err(preparation(refusal)),
            Err(_) => Err(self.unavailable()),
        }
    }
}

impl<A: Application> Feed<A> {
    #[cfg(feature = "plugin-guest")]
    #[tracing::instrument(target = "harmos::state", name = "state.shared_page", level = "debug", skip_all)]
    pub(crate) async fn shared_page(
        &self, after: Position, through: Position, max_rows: std::num::NonZeroUsize, bytes: impl Fn(&A::Record) -> usize,
    ) -> Result<history::SharedPage<A>, Error> {
        self.tracked.tail.read().await.shared_page_sized(after, through, max_rows, bytes)
    }

    #[tracing::instrument(target = "harmos::state", name = "state.since", level = "debug", skip_all)]
    pub(crate) async fn since(&self, after: Position) -> Result<Vec<Arc<Entry<Recorded<A>>>>, Error> {
        let tail = self.tracked.tail.read().await;

        tail.since(after)
    }
}

impl<A: Application> Clone for StateManager<A> {
    fn clone(&self) -> Self {
        Self {
            handles: Arc::clone(&self.handles),
            record_schemas: Arc::clone(&self.record_schemas),
            writer: self.writer.clone(),
            context: self.context.clone(),
            tracked: Arc::clone(&self.tracked),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn found<X>(scanned: Result<(Vec<Entry<X>>, Position), Error>) -> std::vec::IntoIter<Result<Entry<X>, Error>> {
    match scanned {
        Ok((found, _)) => found.into_iter().map(Ok).collect::<Vec<_>>().into_iter(),
        Err(refusal) => vec![Err(refusal)].into_iter(),
    }
}

// Selects the entries of one type from history read beyond the in-memory tail.
fn selected<A: Application, X: Clone + 'static>(
    read: Result<Vec<Entry<Recorded<A>>>, Error>,
) -> std::vec::IntoIter<Result<Entry<X>, Error>> {
    match read {
        Ok(entries) => entries
            .into_iter()
            .filter_map(|entry| {
                entry.value.select::<X>().map(|value| {
                    Ok(Entry {
                        prepared: None,
                        position: entry.position,
                        metadata: entry.metadata,
                        value,
                    })
                })
            })
            .collect::<Vec<_>>()
            .into_iter(),
        Err(refusal) => vec![Err(refusal)].into_iter(),
    }
}

fn preparation<E>(error: PreparationError) -> Error<E> {
    match error {
        PreparationError::CaptureFailed => Error::CaptureFailed,
        error => Error::Preparation(error),
    }
}

/* === Tests === */
