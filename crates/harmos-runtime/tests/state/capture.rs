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
use std::sync::Arc;
// Third Party Imports
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, mpsc};
// Local Imports
use harmos_runtime::{
    Application, Error, Runtime, state::CaptureError, state::CaptureLimits, state::Entry, state::FactSource, state::Focus,
    state::JournalCapture, state::Position, state::PreparationError, state::PrincipalId, state::Recorded, state::Records,
    state::SystemFact, state::Transaction,
};

/* === Type Aliases === */

type Refusal = &'static str;
type Group = (Vec<Arc<Entry<Recorded<Model>>>>, Position);

/* === Structs === */

#[derive(harmos_runtime::Described, Clone, Debug, Serialize, Deserialize)]
struct Observed(String);

#[derive(harmos_runtime::Described, Clone, Debug, Serialize, Deserialize)]
struct Add(i64);
impl Add {
    pub const ENTRY: harmos_runtime::state::TransactionEntry<i64, Self> = harmos_runtime::state::TransactionEntry {
        undo: harmos_runtime::state::Undo::inverse::<Self>(),
        ..harmos_runtime::state::TransactionEntry::new("capture.add")
    };
}

struct Model;

struct Consumer {
    offered: mpsc::UnboundedSender<Group>,
    release: Arc<Semaphore>,
    fail: bool,
}

struct Panics;

/* === Enums === */

#[derive(Clone, Debug)]
enum Changes {
    Add(Add),
}
impl From<Add> for Changes {
    fn from(value: Add) -> Self {
        Self::Add(value)
    }
}
impl harmos_runtime::state::Transaction<i64> for Changes {
    type Error = Refusal;
    fn check(&self, state: &i64) -> std::result::Result<(), Self::Error> {
        match self {
            Self::Add(value) => harmos_runtime::state::Transaction::check(value, state),
        }
    }
    fn apply(&self, state: &mut i64) {
        match self {
            Self::Add(value) => harmos_runtime::state::Transaction::apply(value, state),
        }
    }
    fn records(&self, state: &i64, records: &mut harmos_runtime::state::Records) {
        match self {
            Self::Add(value) => harmos_runtime::state::Transaction::records(value, state, records),
        }
    }
}
impl harmos_runtime::state::CatalogCodec for Changes {
    fn identify(&self) -> (harmos_runtime::DefinitionId, u32) {
        match self {
            Self::Add(_) => Add::ENTRY.definition(),
        }
    }
    fn encode<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Add(value) => serde::Serialize::serialize(value, serializer),
        }
    }
}
fn changes_state_catalog() -> harmos_runtime::state::StateCatalog<i64, Changes> {
    harmos_runtime::state::StateCatalog {
        entries: vec![harmos_runtime::state::StateEntry::of(Add::ENTRY, Changes::Add, |value| {
            let Changes::Add(value) = value;
            Some(value)
        })],
    }
}

#[derive(Clone, Debug)]
enum Facts {
    Observed(Observed),
}
impl From<Observed> for Facts {
    fn from(value: Observed) -> Self {
        Self::Observed(value)
    }
}
impl harmos_runtime::state::CatalogCodec for Facts {
    fn identify(&self) -> (harmos_runtime::DefinitionId, u32) {
        match self {
            Self::Observed(_) => <Observed as harmos_runtime::state::Record>::ENTRY.definition(),
        }
    }
    fn encode<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Observed(value) => serde::Serialize::serialize(value, serializer),
        }
    }
}
fn facts_registry() -> harmos_runtime::state::RecordRegistry<Facts> {
    harmos_runtime::state::RecordRegistry {
        entries: vec![harmos_runtime::state::RegistryEntry::of(
            <Observed as harmos_runtime::state::Record>::ENTRY,
            Facts::Observed,
            |value| {
                let Facts::Observed(value) = value;
                Some(value)
            },
        )],
    }
}

/* === Implementations === */

impl harmos_runtime::state::Record for Observed {
    const ENTRY: harmos_runtime::state::RecordEntry<Self> = harmos_runtime::state::RecordEntry::new("capture.observed");
}

impl Transaction<i64> for Add {
    type Error = &'static str;
    fn check(&self, _: &i64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn records(&self, _: &i64, records: &mut Records) {
        records.push(Observed(self.0.to_string())).unwrap();
    }
    fn apply(&self, state: &mut i64) {
        *state += self.0;
    }
}

impl harmos_runtime::state::Invertible<i64> for Add {
    type Inverse = Self;

    fn inverse(&self, _: &i64) -> Self::Inverse {
        Add(-self.0)
    }
}

impl harmos_runtime::Lifecycle for Model {
    type Config = ();
    type Error = std::convert::Infallible;
    type Context = harmos_runtime::Startup<Self>;

    async fn prepare(_: (), _: &mut harmos_runtime::Setup<Self>) -> std::result::Result<Self, Self::Error> {
        Ok(Self)
    }
}

impl Application for Model {
    type State = i64;
    type Transaction = Changes;
    type Record = Facts;
}

impl JournalCapture<Model> for Consumer {
    async fn capture(&mut self, entries: Vec<Arc<Entry<Recorded<Model>>>>, frontier: Position) -> Result<(), CaptureError> {
        self.offered.send((entries, frontier)).unwrap();
        self.release.acquire().await.unwrap().forget();
        if self.fail { Err(CaptureError::Failed) } else { Ok(()) }
    }
}

impl JournalCapture<Model> for Panics {
    async fn capture(&mut self, _: Vec<Arc<Entry<Recorded<Model>>>>, _: Position) -> Result<(), CaptureError> {
        panic!("capture worker failed");
    }
}

/* === Private Functions === */

async fn open(pending: u32, max: u32, fail: bool, tail: usize) -> (Runtime<Model>, mpsc::UnboundedReceiver<Group>, Arc<Semaphore>) {
    let (offered, observed) = mpsc::unbounded_channel();
    let release = Arc::new(Semaphore::new(0));
    let runtime = crate::support::app::start::<Model>(0, (), |setup| {
        setup.settings().register(changes_state_catalog());
        setup.settings().register(facts_registry());
        setup.settings().tail(tail);
        setup.settings().require_capture(
            CaptureLimits {
                pending_bytes: pending,
                max_group_bytes: max,
            },
            Consumer { offered, release: release.clone(), fail },
        );
    })
    .await
    .unwrap();
    (runtime, observed, release)
}

async fn group(observed: &mut mpsc::UnboundedReceiver<Group>) -> Group {
    observed.recv().await.unwrap()
}

#[tokio::test]
async fn owned_transaction_survives_capture_after_tail_eviction() {
    let (runtime, mut observed, release) = open(4096, 4096, false, 1).await;
    let owner = Arc::new(Changes::Add(Add(1)));
    let retained = Arc::downgrade(&owner);
    let transaction = harmos_runtime::operations::Response::from_owner(owner);
    runtime.state.commit_owned(transaction).await.unwrap();
    let (first, _) = group(&mut observed).await;

    runtime.state.commit(Add(2)).await.unwrap();
    release.add_permits(1);
    let (second, _) = group(&mut observed).await;
    assert!(retained.upgrade().is_some());
    let Recorded::Transaction(transaction) = &first[0].value else {
        panic!("expected transaction");
    };
    let original = retained.upgrade().unwrap();
    assert!(std::ptr::eq(transaction.as_ref(), original.as_ref()));
    drop(original);

    drop(first);
    assert!(retained.upgrade().is_none());
    release.add_permits(1);
    drop(second);
    crate::support::app::stop(&runtime).await.unwrap();
}

#[tokio::test]
async fn capture_preserves_evicted() {
    // Each 600-byte record charges >600 bytes; two cannot fit in 1,400.
    let (runtime, mut observed, release) = open(1400, 1400, false, 1).await;
    let first = runtime.records.publish(Observed("x".repeat(600))).await.unwrap();
    let (held, frontier) = group(&mut observed).await;
    assert_eq!(frontier, first.frontier);
    let journal = runtime.state.clone();
    let second =
        tokio::spawn(async move { harmos_runtime::records::RecordManager::new(journal.clone()).publish(Observed("y".repeat(600))).await });
    tokio::task::yield_now().await;
    assert!(!second.is_finished(), "admission waits for capture capacity");
    assert_eq!(runtime.state.applied(), Position(1));
    // Reads remain available while admission is awaiting capacity.
    assert_eq!(runtime.state.state().read(|state| *state).await.unwrap().value, 0);
    assert_eq!(held[0].position, Position(1));
    release.add_permits(1);
    assert_eq!(second.await.unwrap().unwrap().position, Position(2));
    let (next, _) = group(&mut observed).await;
    assert_eq!(next[0].position, Position(2));
    assert_eq!(held[0].position, Position(1), "direct ownership survives tail eviction");
    assert!(runtime.state.query::<Facts>(Position::ORIGIN).await.next().unwrap().is_err());
    release.add_permits(1);
    runtime.state.wait_until_captured(Position(2)).await.unwrap();
    assert_eq!(crate::support::app::stop(&runtime).await.unwrap(), Position(2));
}

#[tokio::test]
async fn stop_awaits_groups() {
    let (runtime, mut observed, release) = open(32_000, 8000, false, 1).await;
    let principal = PrincipalId::new("capture");
    let journal = runtime.state.as_principal(principal.clone());
    let commit = journal.commit(Add(5)).await.unwrap();
    assert_eq!((commit.position, commit.frontier), (Position(1), Position(2)));
    harmos_runtime::records::RecordManager::new(journal.clone()).publish(Observed("typed".into())).await.unwrap();
    harmos_runtime::records::RecordManager::new(journal.clone())
        .publish_system(SystemFact::new(FactSource::Sidecar("probe".into()), "sample".into(), vec![1, 2, 3]))
        .await
        .unwrap();
    journal.undo(principal.clone(), Focus::all()).await.unwrap();
    journal.redo(principal, Focus::all()).await.unwrap();
    drop(journal);
    let runtime = Arc::new(runtime);
    let stopping = tokio::spawn({
        let runtime = Arc::clone(&runtime);

        async move { crate::support::app::stop(&runtime).await.unwrap() }
    });
    let mut positions = Vec::new();
    for expected in [2, 3, 4, 6, 8] {
        let (entries, frontier) = group(&mut observed).await;
        assert_eq!(frontier, Position(expected));
        if entries.len() == 2 {
            assert_eq!(entries[0].metadata.commit, Some((entries[0].position, frontier)));
            assert_eq!(entries[1].metadata.causation, Some(harmos_runtime::state::CausationId(entries[0].position)));
        }
        if expected == 4 {
            let Recorded::System(fact) = &entries[0].value else { panic!("system fact lost") };
            assert_eq!(fact.identify().0.as_str(), "harmos:sidecar/probe/sample");
            assert_eq!(fact.payload, vec![1, 2, 3]);
        }
        positions.extend(entries.iter().map(|entry| entry.position.0));
        assert!(!stopping.is_finished(), "stop waits for every group");
        release.add_permits(1);
    }
    assert_eq!(positions, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(stopping.await.unwrap(), Position(8));
}

#[tokio::test]
async fn failure_wakes_waiters() {
    let (runtime, mut observed, release) = open(1400, 1400, true, 1).await;
    runtime.records.publish(Observed("x".repeat(600))).await.unwrap();
    group(&mut observed).await;
    let journal = runtime.state.clone();
    let pending =
        tokio::spawn(async move { harmos_runtime::records::RecordManager::new(journal.clone()).publish(Observed("y".repeat(600))).await });
    tokio::task::yield_now().await;
    assert!(!pending.is_finished(), "admission waits for capture capacity");
    release.add_permits(1);
    assert!(matches!(pending.await.unwrap(), Err(Error::CaptureFailed)));
    assert_eq!(runtime.state.applied(), Position(1));
    assert_eq!(runtime.state.wait_until_captured(Position(1)).await, Err(CaptureError::Failed));
    assert_eq!(runtime.state.capture_status(), Err(CaptureError::Failed));
    assert!(matches!(runtime.records.publish(Observed("later".into())).await, Err(Error::CaptureFailed)));
    crate::support::app::stop(&runtime).await.unwrap();

    assert_eq!(
        runtime.state.capture_status(),
        Err(CaptureError::Failed),
        "a stop reports the frontier; capture health stays answerable after it"
    );
}

#[tokio::test]
async fn oversize_never_applies() {
    let (runtime, mut observed, _) = open(1, 1, false, 1).await;
    assert!(matches!(runtime.state.commit(Add(9)).await, Err(Error::Preparation(PreparationError::Limit))));
    assert_eq!(runtime.state.state().read(|state| *state).await.unwrap().value, 0);
    assert_eq!(runtime.state.applied(), Position::ORIGIN);
    assert!(observed.try_recv().is_err());
    assert_eq!(crate::support::app::stop(&runtime).await.unwrap(), Position::ORIGIN);
}

#[tokio::test]
async fn queued_groups_outlive() {
    let (runtime, mut observed, release) = open(2_000_000, 4000, false, 1024).await;
    // More independent publications than the normal 1,024-entry tail, with
    // the first callback stalled and every later accepted group still pending.
    for index in 0..1100 {
        runtime.records.publish(Observed(index.to_string())).await.unwrap();
    }
    assert_eq!(runtime.state.applied(), Position(1100));
    release.add_permits(1100);
    for expected in 1..=1100 {
        let (entries, frontier) = group(&mut observed).await;
        assert_eq!(frontier, Position(expected));
        assert_eq!(entries[0].position, Position(expected));
        let Recorded::Record(Facts::Observed(Observed(value))) = &entries[0].value else { panic!("typed record lost") };
        assert_eq!(value, &(expected - 1).to_string());
    }
    assert_eq!(crate::support::app::stop(&runtime).await.unwrap(), Position(1100));
}

#[tokio::test]
async fn panic_fails_capture() {
    let runtime = crate::support::app::start::<Model>(0, (), |setup| {
        setup.settings().register(facts_registry());
        setup.settings().require_capture(
            CaptureLimits {
                pending_bytes: 4096,
                max_group_bytes: 4096,
            },
            Panics,
        );
    })
    .await
    .unwrap();
    runtime.records.publish(Observed("accepted".into())).await.unwrap();
    assert_eq!(runtime.state.wait_until_captured(Position(1)).await, Err(CaptureError::Failed));
    crate::support::app::stop(&runtime).await.unwrap();

    assert_eq!(
        runtime.state.capture_status(),
        Err(CaptureError::Failed),
        "a panicking capture worker is a capture failure the journal keeps"
    );
}
