/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reports and Deletions on the Public Address, the Numbers on a Private One.

/* === Imports === */

// Standard Library Imports
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Third Party Imports
use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use harmos_usage::{Deletion, Report, SCHEMA};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tower_http::timeout::TimeoutLayer;

// Local Imports
use crate::config::Settings;
use crate::error::{Error, Result};
use crate::limits::{Action, AddressLimits};
use crate::page;
use crate::store::{Acceptance, Store, date};

/* === Constants === */

/// The Largest Valid Report Is About Half of This.
const BODY_BYTES: usize = 8 * 1024;
const DAY_SECONDS: i64 = 24 * 60 * 60;
const MAINTENANCE: Duration = Duration::from_secs(60 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/* === Type Aliases === */

/// The Current Time in Seconds Since 1970.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/* === Structs === */

#[derive(Clone)]
pub struct Service {
    shared: Arc<Shared>,
}

pub(crate) struct Shared {
    pub(crate) settings: Settings,
    clock: Clock,
    limits: Mutex<AddressLimits>,
    store: Mutex<Store>,
}

/* === Implementations === */

impl Service {
    /// Open the Database and Bring It up to Date Before Anyone Can Read It.
    pub fn open(settings: Settings, clock: Clock) -> Result<Self> {
        let store = Store::open(&settings.database, settings.limits)?;
        let service = Self {
            shared: Arc::new(Shared {
                settings,
                clock,
                limits: Mutex::default(),
                store: Mutex::new(store),
            }),
        };
        service.maintain()?;
        Ok(service)
    }

    /// Form Totals That Are Due, Clear Old Entries and Forget Network Addresses.
    pub fn maintain(&self) -> Result<()> {
        lock(&self.shared.limits).forget((self.shared.clock)());
        self.shared.store().maintain(self.shared.today())
    }

    /// Reports, Deletions and the Health Check.
    pub fn public(&self) -> Router {
        Router::new()
            .route("/v1/reports", post(report))
            .route("/v1/delete", post(delete))
            .route("/healthz", get(health))
            .layer(DefaultBodyLimit::max(BODY_BYTES))
            .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, REQUEST_TIMEOUT))
            .with_state(self.shared.clone())
    }

    /// The Numbers, for an Address That Only Their Owner Can Reach.
    pub fn private(&self, password: String) -> Router {
        page::routes(password).with_state(self.shared.clone())
    }
}

impl Shared {
    pub(crate) fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    pub(crate) fn today(&self) -> i32 {
        (self.clock)().div_euclid(DAY_SECONDS) as i32
    }

    fn admit(&self, action: Action, address: IpAddr) -> Result<(), Response> {
        let limit = self.settings.limits.requests_per_hour;
        lock(&self.limits).admit(action, address, limit, (self.clock)()).map_err(|seconds| later(StatusCode::TOO_MANY_REQUESTS, seconds))
    }
}

/* === Public Functions === */

/// Serve Until the Process Is Asked to Stop.
pub async fn run(settings: Settings) -> Result<()> {
    let clock: Clock = Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as i64));
    let service = Service::open(settings.clone(), clock)?;
    let (stop, stopped) = watch::channel(());

    // Maintenance
    let maintained = service.clone();
    let mut interval = tokio::time::interval(MAINTENANCE);
    let maintenance = tokio::spawn(async move {
        loop {
            interval.tick().await;
            let service = maintained.clone();
            if let Ok(Err(error)) = tokio::task::spawn_blocking(move || service.maintain()).await {
                tracing::error!(%error, "Maintain the database");
            }
        }
    });

    // Private Page
    let page = match &settings.page {
        Some(page) => {
            let listener = TcpListener::bind(page.listen).await?;
            tracing::info!(address = %page.listen, "Serve the private page; Keep this port off the internet");
            Some(tokio::spawn(serve(listener, service.private(page.password.clone()), stopped.clone())))
        }
        None => {
            tracing::info!("The private page is off; Set HARMOS_USAGE_PAGE_PASSWORD to turn it on");
            None
        }
    };

    // Reports
    let listener = TcpListener::bind(settings.listen).await?;
    tracing::info!(address = %settings.listen, closed = settings.closed, "Serve usage reports");
    let public = tokio::spawn(serve(listener, service.public(), stopped));
    terminated().await?;
    drop(stop);
    for server in [Some(public), page].into_iter().flatten() {
        server.await.map_err(|_| Error::Interrupted)??;
    }
    maintenance.abort();
    Ok(())
}

/// Ask the Server on This Machine for Its Health.
pub fn healthy(settings: &Settings) -> Result<()> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, settings.listen.port()));
    let mut stream = TcpStream::connect_timeout(&address, REQUEST_TIMEOUT)?;
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    stream.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    if answer.starts_with("HTTP/1.1 200 ") { Ok(()) } else { Err(Error::Interrupted) }
}

/// Run Database Work Off the Network Threads; a Failure Is Logged Here and Not Explained to the Caller.
pub(crate) async fn blocking<T: Send + 'static>(
    shared: &Arc<Shared>, work: impl FnOnce(&Shared) -> Result<T> + Send + 'static,
) -> Result<T, StatusCode> {
    let shared = shared.clone();
    tokio::task::spawn_blocking(move || work(&shared)).await.unwrap_or(Err(Error::Interrupted)).map_err(|error| {
        tracing::error!(%error, "Answer a request");
        StatusCode::INTERNAL_SERVER_ERROR
    })
}

/* === Private Functions === */

async fn report(
    State(shared): State<Arc<Shared>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, body: Bytes,
) -> Result<Response, Response> {
    shared.admit(Action::Report, client(peer.ip(), &headers, &shared.settings.address_header))?;
    if shared.settings.closed {
        return Ok(StatusCode::GONE.into_response());
    }
    let today = shared.today();
    let report: Report = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST.into_response())?;
    report.validate(date(today)).map_err(|_| StatusCode::BAD_REQUEST.into_response())?;
    let acceptance = blocking(&shared, move |shared| shared.store().accept(&report, today)).await.map_err(IntoResponse::into_response)?;
    Ok(match acceptance {
        Acceptance::Saved => StatusCode::NO_CONTENT.into_response(),
        Acceptance::TooManyNew => later(StatusCode::TOO_MANY_REQUESTS, DAY_SECONDS - (shared.clock)().rem_euclid(DAY_SECONDS)),
        Acceptance::StorageFull => later(StatusCode::SERVICE_UNAVAILABLE, DAY_SECONDS),
    })
}

/// Answers the Same Whether or Not the Installation Was Known.
async fn delete(
    State(shared): State<Arc<Shared>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, body: Bytes,
) -> Result<StatusCode, Response> {
    shared.admit(Action::Delete, client(peer.ip(), &headers, &shared.settings.address_header))?;
    let deletion: Deletion = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST.into_response())?;
    if deletion.schema != SCHEMA {
        return Err(StatusCode::BAD_REQUEST.into_response());
    }
    blocking(&shared, move |shared| shared.store().delete(&deletion)).await.map_err(IntoResponse::into_response)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn health(State(shared): State<Arc<Shared>>) -> Result<&'static str, StatusCode> {
    blocking(&shared, |shared| shared.store().used_bytes()).await?;
    Ok("ok\n")
}

fn later(status: StatusCode, seconds: i64) -> Response {
    (status, [(header::RETRY_AFTER, seconds.to_string())]).into_response()
}

/// The Sender's Address: a Proxy on a Private Network Is Believed, and It Adds the Address It Saw Last.
fn client(peer: IpAddr, headers: &HeaderMap, name: &HeaderName) -> IpAddr {
    if !is_private(peer) {
        return peer;
    }
    let forwarded = headers.get_all(name).iter().next_back().and_then(|value| value.to_str().ok());
    forwarded.and_then(|value| value.rsplit(',').next()?.trim().parse().ok()).unwrap_or(peer)
}

fn is_private(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => {
            // 100.64.0.0/10 Is Used by Carriers and Private Overlay Networks.
            let shared = address.to_bits() & 0xffc0_0000 == Ipv4Addr::new(100, 64, 0, 0).to_bits();
            address.is_loopback() || address.is_private() || address.is_link_local() || shared
        }
        IpAddr::V6(address) => address == Ipv6Addr::LOCALHOST || address.is_unique_local() || address.is_unicast_link_local(),
    }
}

async fn serve(listener: TcpListener, router: Router, mut stopped: watch::Receiver<()>) -> std::io::Result<()> {
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            // The Sender Sends Nothing; Dropping It Is the Signal.
            let _ = stopped.changed().await;
        })
        .await
}

async fn terminated() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

/// A Panic Elsewhere Leaves No Half-Done Work Behind: the Store Changes Only in Transactions.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
