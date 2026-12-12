/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

#[path = "../../tests/support/mod.rs"]
mod support;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use gungraun::{library_benchmark, library_benchmark_group, main};
use tokio::runtime::{Builder, Runtime as Executor};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

// Local Imports
use harmos_runtime::operations::RetryPolicy;
use harmos_runtime::{Error, Refusal, Runtime};
use support::{Ledger, deposit, runtime_from};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Signals {
    running: Semaphore,
    stopped: mpsc::Sender<()>,
}

// Waiting Dispatches Hold Their Run Until Cancelled And Report Each Stop.
struct Waiting(Option<Arc<Signals>>);

struct DispatchGuard(Arc<Signals>);

/* === Enums === */

fn dispatch_operations_catalog() -> harmos_runtime::operations::Catalog {
    dispatch_operations_catalog_batch().named(concat!(module_path!(), "::DispatchOperations"))
}

fn dispatch_operations_catalog_batch() -> harmos_runtime::__private::Catalog {
    let mut batch = harmos_runtime::__private::Catalog::new();
    batch = batch.entry(dispatch_operation().expect("representable operation"));
    batch
}

#[derive(harmos_runtime::Message, Debug, Default)]
#[harmos_path(harmos_runtime)]
#[derive(harmos_runtime::Request)]
#[request(response = u64)]
#[derive(Clone)]

struct Dispatch {
    wait: bool,
}

static DISPATCH_DESCRIPTION: harmos_runtime::operations::WireDeclaration = harmos_runtime::operations::WireDeclaration::request::<Dispatch>(
    "bench.dispatch",
    harmos_runtime::OperationPolicy {
        timeout: Duration::from_secs(30),
        attempt_timeout: Duration::from_secs(30),
        cancellation_timeout: std::time::Duration::ZERO,
        retries: RetryPolicy::Never,
    },
);

const DISPATCH_OPERATION: harmos_runtime::operations::OperationSpec<Dispatch> =
    harmos_runtime::operations::OperationSpec::<Dispatch>::new(&DISPATCH_DESCRIPTION);

/* === Traits === */

/* === Implementations === */

async fn dispatch_handler(
    request: Dispatch, ctx: harmos_runtime::operations::FunctionContext<Dispatch>,
) -> Result<harmos_runtime::Response<u64>, std::convert::Infallible> {
    let waiting = ctx.resource::<Waiting>().expect("declared resource is registered");
    if let (true, Some(signals)) = (request.wait, &waiting.0) {
        let _guard = DispatchGuard(signals.clone());
        signals.running.add_permits(1);
        std::future::pending::<()>().await;
    }
    Ok(42.into())
}

fn dispatch_operation() -> ::core::result::Result<harmos_runtime::operations::OperationFactory, harmos_runtime::operations::ServingError> {
    harmos_runtime::operations::OperationFactory::function(
        DISPATCH_OPERATION,
        const { &[harmos_runtime::Resource::of::<Waiting>()] },
        dispatch_handler,
        |_| harmos_runtime::operations::FailureKind::Permanent,
    )
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        self.0.stopped.try_send(()).unwrap();
    }
}

/* === Public Functions === */

/* === Private Functions === */

struct App;
impl harmos_runtime::Lifecycle for App {
    type Config = ();
    type Error = std::convert::Infallible;
    type Context = harmos_runtime::Startup<Self>;

    async fn prepare(_: (), setup: &mut harmos_runtime::Setup<Self>) -> Result<Self, Self::Error> {
        setup.catalog(dispatch_operations_catalog(), harmos_runtime::operations::Lane::default());
        Ok(Self)
    }
}

impl harmos_runtime::Application for App {
    type State = ();
    type Transaction = harmos_runtime::state::Never;
    type Record = ();
}

async fn runtime(signals: Option<Arc<Signals>>) -> Runtime<App> {
    Runtime::<App>::start_with((), (), |setup| {
        setup.resource::<Waiting>(Waiting(signals));
    })
    .await
    .unwrap()
}

/// Operations Submitted Then Joined One After Another on a Started Runtime.
const DISPATCHES: usize = 1000;

/// State Commits Applied in Place to a One Megabyte State.
const COMMITS: usize = 200;
const WORDS: usize = 131_072;

fn started() -> (Executor, Runtime<App>) {
    let executor = executor();
    let runtime = executor.block_on(runtime(None));
    (executor, runtime)
}

/// A Runtime Whose `load` Operations Are All Running, Each Joined by a Task That Reports Its Cancellation.
///
/// Startup and Admission Stay Outside The Measurement.
fn loaded(load: u32) -> (Executor, Runtime<App>, Vec<JoinHandle<bool>>, mpsc::Receiver<()>) {
    let executor = executor();
    let (stopped, receipts) = mpsc::channel(load as usize);
    let signals = Arc::new(Signals { running: Semaphore::new(0), stopped });
    let (runtime, instances) = executor.block_on(async {
        let runtime = runtime(Some(signals.clone())).await;
        let mut instances = Vec::new();
        for _ in 0..load {
            let instance = runtime.operation(Dispatch { wait: true }).start().await.unwrap();
            instances.push(tokio::spawn(async move {
                matches!(instance.join().await, Err(Error::OperationRefused(Refusal::Cancelled { .. })))
            }));
        }
        signals.running.acquire_many(load).await.expect("all operations enter run before cancellation").forget();
        (runtime, instances)
    });
    (executor, runtime, instances, receipts)
}

#[library_benchmark]
#[bench::submit_to_join(setup = started)]
fn dispatch((executor, runtime): (Executor, Runtime<App>)) {
    executor.block_on(async {
        for _ in 0..DISPATCHES {
            let instance = runtime.operation(Dispatch { wait: false }).start().await.unwrap();
            assert_eq!(*black_box(instance.join().await.unwrap()), 42);
        }
        runtime.stop().await.unwrap();
    });
}

#[library_benchmark]
#[bench::load_1(setup = loaded, args = (1))]
#[bench::load_32(setup = loaded, args = (32))]
#[bench::load_256(setup = loaded, args = (256))]
fn runtime_cancel((executor, runtime, instances, mut receipts): (Executor, Runtime<App>, Vec<JoinHandle<bool>>, mpsc::Receiver<()>)) {
    executor.block_on(async {
        runtime.stop().await.expect("runtime cancellation settles");
        for instance in instances {
            receipts.try_recv().expect("every running owner executes stop");
            assert!(instance.await.unwrap(), "every operation is cancelled");
        }
    });
}

#[library_benchmark]
#[bench::in_place(setup = executor)]
fn state_commit(executor: Executor) {
    executor.block_on(async {
        let runtime = runtime_from(Ledger::bulky(WORDS)).await;
        for _ in 0..COMMITS {
            runtime.state.commit(deposit(1)).await.expect("accepted");
        }
        runtime.stop().await.unwrap();
    });
}

fn executor() -> Executor {
    Builder::new_current_thread().enable_all().build().unwrap()
}

library_benchmark_group!(name = operations, benchmarks = [dispatch, runtime_cancel, state_commit]);

main!(library_benchmark_groups = operations);

/* === Tests === */
