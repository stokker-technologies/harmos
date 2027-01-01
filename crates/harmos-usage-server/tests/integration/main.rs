/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Usage Server Stories: Reports Arrive, Are Counted, Deleted and Cleared, and Only the Owner Reads the Numbers.

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

// Third Party Imports
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode, header};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use harmos_usage::{ActiveTime, App, Day, Deletion, Installation, Report, SCHEMA, UsageDay};
use tempfile::TempDir;
use tower::ServiceExt;

// Local Imports
use harmos_usage_server::config::Settings;
use harmos_usage_server::{KEPT_DAYS, Service};

/* === Constants === */

const PASSWORD: &str = "made-up password";
/// A Monday.
const START: &str = "2027-02-01";

/* === Structs === */

struct Fixture {
    folder: TempDir,
    now: Arc<AtomicI64>,
    service: Service,
}

/* === Implementations === */

impl Fixture {
    fn new(settings: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicI64::new(0));
        let service = open(&folder, &now, settings);
        let fixture = Self { folder, now, service };
        fixture.travel(0);
        fixture
    }

    /// Start the Server Again on the Same File.
    fn restart(self, settings: &[(&str, &str)]) -> Self {
        let Self { folder, now, service } = self;
        drop(service);
        let service = open(&folder, &now, settings);
        Self { folder, now, service }
    }

    /// Noon of a Day, Counted From `START`.
    fn travel(&self, offset: i64) {
        let days = "1970-01-01".parse::<Day>().unwrap().until(day(offset));
        self.now.store(days * 86400 + 43200, Ordering::Relaxed);
    }

    async fn post(&self, path: &str, body: impl Into<Body>, forwarded: &str) -> StatusCode {
        let request = Request::post(path).header("x-forwarded-for", forwarded).body(body.into()).unwrap();
        peer(self.service.public()).oneshot(request).await.unwrap().status()
    }

    async fn report(&self, installation: u8, offsets: &[i64], count: u32) -> StatusCode {
        let body = serde_json::to_vec(&report(installation, offsets, count)).unwrap();
        // Every Installation Has Its Own Address, as Limits Have Their Own Story.
        self.post("/v1/reports", body, &format!("203.0.113.{installation}")).await
    }

    async fn delete(&self, installation: u8) -> StatusCode {
        let deletion = Deletion {
            schema: SCHEMA,
            app: App::Dokime,
            installation: number(installation),
        };
        self.post("/v1/delete", serde_json::to_vec(&deletion).unwrap(), "203.0.113.250").await
    }

    async fn page(&self) -> String {
        let credentials = STANDARD.encode(format!("owner:{PASSWORD}"));
        let request = Request::get("/").header(header::AUTHORIZATION, format!("Basic {credentials}")).body(Body::empty()).unwrap();
        let response = peer(self.service.private(PASSWORD.into())).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        String::from_utf8(to_bytes(response.into_body(), usize::MAX).await.unwrap().into()).unwrap()
    }

    /// The Cells After the Date in One Row of the Table of Weeks.
    async fn week(&self, offset: i64) -> Option<Vec<String>> {
        let page = self.page().await;
        let row = page.split(&format!("<tr><th scope=\"row\">{}<td>", day(offset))).nth(1)?;
        let row = row.split("<tr>").next()?.split("</tbody>").next()?;
        Some(row.split("<td>").map(str::to_owned).collect())
    }

    fn file(&self) -> Vec<u8> {
        fs::read(self.folder.path().join("usage.sqlite3")).unwrap()
    }
}

/* === Private Functions === */

fn open(folder: &TempDir, now: &Arc<AtomicI64>, settings: &[(&str, &str)]) -> Service {
    let database = folder.path().join("usage.sqlite3");
    let settings = Settings::read(|name| match name {
        "HARMOS_USAGE_DATABASE" => Some(database.to_str().unwrap().to_owned()),
        _ => settings.iter().find(|(other, _)| *other == name).map(|(_, value)| (*value).to_owned()),
    });
    let now = now.clone();
    Service::open(settings.unwrap(), Arc::new(move || now.load(Ordering::Relaxed))).unwrap()
}

/// Requests Come Through a Proxy on a Private Network.
fn peer(router: Router) -> Router {
    router.layer(MockConnectInfo(SocketAddr::from(([172, 17, 0, 1], 1234))))
}

fn day(offset: i64) -> Day {
    START.parse::<Day>().unwrap().plus(offset)
}

fn number(installation: u8) -> Installation {
    [installation; 16].into()
}

fn report(installation: u8, offsets: &[i64], count: u32) -> Report {
    let entry = |offset: &i64| UsageDay {
        day: day(*offset),
        version: "0.1.30".parse().unwrap(),
        active_time: ActiveTime::Under2Hours,
        count,
    };
    Report {
        schema: SCHEMA,
        app: App::Dokime,
        installation: number(installation),
        days: offsets.iter().map(entry).collect(),
    }
}

fn contains(file: &[u8], bytes: &[u8]) -> bool {
    file.windows(bytes.len()).any(|window| window == bytes)
}

/* === Tests === */

#[tokio::test]
async fn a_day_counts_once_and_a_later_report_replaces_it() {
    let f = Fixture::new(&[]);
    for installation in 1..=6 {
        assert_eq!(f.report(installation, &[0], 1).await, StatusCode::NO_CONTENT);
        assert_eq!(f.report(installation, &[0], 3).await, StatusCode::NO_CONTENT);
    }
    let week = f.week(0).await.unwrap();
    assert_eq!(week[..2], ["6", "6"]);
    assert_eq!(week[5..7], ["18", "6"], "counts of the later reports only");
}

#[tokio::test]
async fn anything_outside_the_format_is_refused_and_not_saved() {
    let f = Fixture::new(&[]);
    let valid = serde_json::to_string(&report(1, &[0], 1)).unwrap();
    for body in [
        String::new(),
        valid.replace("\"count\":1", "\"count\":1,\"path\":\"C:/work\""),
        valid.replace("\"count\":1", "\"count\":1001"),
        serde_json::to_string(&report(1, &[-31], 1)).unwrap(),
        serde_json::to_string(&report(1, &[2], 1)).unwrap(),
        serde_json::to_string(&report(1, &[0, 0], 1)).unwrap(),
    ] {
        assert_eq!(f.post("/v1/reports", body, "203.0.113.1").await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(f.post("/v1/reports", vec![b' '; 9000], "203.0.113.1").await, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(!contains(&f.file(), number(1).as_bytes()));
    assert_eq!(f.report(1, &[-30, 1], 1).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn deletion_leaves_no_trace_of_the_installation() {
    let f = Fixture::new(&[]);
    for installation in 1..=6 {
        f.report(installation, &[-3, -2, 0], 1).await;
    }
    assert!(contains(&f.file(), number(1).as_bytes()));
    assert_eq!(f.delete(1).await, StatusCode::NO_CONTENT);
    assert!(!contains(&f.file(), number(1).as_bytes()));
    assert!(!contains(&f.file(), b"203.0.113"), "network addresses are never stored");
    assert_eq!(f.week(0).await.unwrap()[0], "5");
    assert_eq!(f.delete(99).await, StatusCode::NO_CONTENT, "the answer does not tell who is known");
}

#[tokio::test]
async fn totals_outlive_the_entries_but_not_small_groups() {
    let f = Fixture::new(&[]);
    for installation in 1..=12 {
        // Twelve Start in the First Week; Seven Return the Next Day, and Six After a Month.
        f.report(installation, if installation <= 7 { &[0, 1] } else { &[0] }, 2).await;
    }
    f.travel(33);
    for installation in 1..=6 {
        f.report(installation, &[33], 0).await;
    }
    // A Later Week With Four Installations Only.
    f.travel(40);
    for installation in 21..=24 {
        f.report(installation, &[40], 1).await;
    }
    f.travel(72);
    f.service.maintain().unwrap();
    assert_eq!(f.week(0).await.unwrap().last().unwrap(), "open");
    f.travel(73);
    f.service.maintain().unwrap();
    let week = f.week(0).await.unwrap();
    assert_eq!(week[..7], ["12", "12", "7 (58%)", "left out", "6 (50%)", "38", "12"].map(str::to_owned));
    assert_eq!(week.last().unwrap(), "final");

    // A Deletion Now Removes the Entries and Leaves the Totals.
    f.delete(1).await;
    f.travel(i64::from(KEPT_DAYS) - 1);
    f.service.maintain().unwrap();
    assert!(contains(&f.file(), number(9).as_bytes()));
    f.travel(i64::from(KEPT_DAYS));
    f.service.maintain().unwrap();
    assert!(!contains(&f.file(), number(9).as_bytes()), "cleared 90 days after its day");
    f.travel(300);
    f.service.maintain().unwrap();
    assert!((1..=24).all(|installation| !contains(&f.file(), number(installation).as_bytes())));
    assert_eq!(f.week(0).await.unwrap(), week);
    assert!(f.week(35).await.is_none_or(|week| week.iter().all(|cell| cell == "left out" || cell == "final")));
}

#[tokio::test]
async fn a_server_that_was_off_forms_totals_before_it_clears_entries() {
    let f = Fixture::new(&[]);
    for installation in 1..=5 {
        f.report(installation, &[0], 1).await;
    }
    f.travel(200);
    let f = f.restart(&[]);
    assert!(!contains(&f.file(), number(1).as_bytes()));
    assert_eq!(f.week(0).await.unwrap()[0], "5");
}

#[tokio::test]
async fn regular_users_are_new_only_once() {
    let f = Fixture::new(&[]);
    for offset in (0..=119).step_by(7) {
        f.travel(offset);
        f.service.maintain().unwrap();
        for installation in 1..=5 {
            f.report(installation, &[offset], 1).await;
        }
    }
    assert_eq!(f.week(0).await.unwrap()[1], "5");
    assert_eq!(f.week(7).await.unwrap()[..2], ["5", "left out"]);
    assert_eq!(f.week(119).await.unwrap()[..2], ["5", "left out"], "known although the first entry is cleared");

    // A Day That Arrives Late Moves the Start.
    for installation in 11..=15 {
        f.report(installation, &[118], 1).await;
        f.report(installation, &[110], 1).await;
    }
    assert_eq!(f.week(105).await.unwrap()[1], "5");
    assert_eq!(f.week(112).await.unwrap()[1], "left out");
}

#[tokio::test]
async fn a_closed_collection_refuses_reports_and_still_deletes() {
    let f = Fixture::new(&[]);
    f.report(1, &[0], 1).await;
    let f = f.restart(&[("HARMOS_USAGE_CLOSED", "true")]);
    assert_eq!(f.report(1, &[0], 2).await, StatusCode::GONE);
    assert_eq!(f.delete(1).await, StatusCode::NO_CONTENT);
    assert!(!contains(&f.file(), number(1).as_bytes()));
}

#[tokio::test]
async fn floods_are_refused_without_blocking_deletions() {
    let f = Fixture::new(&[("HARMOS_USAGE_NEW_PER_DAY", "3"), ("HARMOS_USAGE_REQUESTS_PER_HOUR", "2")]);
    for installation in 1..=3 {
        assert_eq!(f.report(installation, &[0], 1).await, StatusCode::NO_CONTENT);
    }
    assert_eq!(f.report(4, &[0], 1).await, StatusCode::TOO_MANY_REQUESTS, "too many new installations");
    assert!(f.page().await.contains("reached the daily limit"));
    assert_eq!(f.report(1, &[0], 1).await, StatusCode::NO_CONTENT, "known ones go on");
    assert_eq!(f.report(1, &[0], 1).await, StatusCode::TOO_MANY_REQUESTS, "too many from one address");
    // Only the Last Address Comes From the Proxy; a Sender Can Write Anything Before It.
    let body = serde_json::to_vec(&report(1, &[0], 1)).unwrap();
    assert_eq!(f.post("/v1/reports", body, "198.51.100.9, 203.0.113.1").await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(f.delete(1).await, StatusCode::NO_CONTENT);
    f.now.fetch_add(3600, Ordering::Relaxed);
    assert_eq!(f.report(2, &[0], 1).await, StatusCode::NO_CONTENT);
    f.travel(1);
    assert_eq!(f.report(4, &[1], 1).await, StatusCode::NO_CONTENT);

    let f = f.restart(&[("HARMOS_USAGE_STORAGE_MB", "0")]);
    assert_eq!(f.report(2, &[1], 1).await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.delete(2).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn senders_behind_a_host_with_its_own_header_have_their_own_limits() {
    let send = async |f: &Fixture, sender: &str| {
        let request = Request::post("/v1/reports").header("x-forwarded-for", format!("{sender}, 198.51.100.1")).header("x-real-ip", sender);
        let request = request.body(Body::from(serde_json::to_vec(&report(1, &[0], 1)).unwrap())).unwrap();
        peer(f.service.public()).oneshot(request).await.unwrap().status()
    };
    let shared = Fixture::new(&[("HARMOS_USAGE_REQUESTS_PER_HOUR", "1")]);
    assert_eq!(send(&shared, "203.0.113.1").await, StatusCode::NO_CONTENT);
    assert_eq!(send(&shared, "203.0.113.2").await, StatusCode::TOO_MANY_REQUESTS, "the last address is the host's own");

    let f = Fixture::new(&[("HARMOS_USAGE_REQUESTS_PER_HOUR", "1"), ("HARMOS_USAGE_ADDRESS_HEADER", "X-Real-IP")]);
    assert_eq!(send(&f, "203.0.113.1").await, StatusCode::NO_CONTENT);
    assert_eq!(send(&f, "203.0.113.2").await, StatusCode::NO_CONTENT);
    assert_eq!(send(&f, "203.0.113.1").await, StatusCode::TOO_MANY_REQUESTS);
    // The Header That Was Not Named Is Not Believed.
    let body = serde_json::to_vec(&report(1, &[0], 1)).unwrap();
    assert_eq!(f.post("/v1/reports", body.clone(), "203.0.113.3").await, StatusCode::NO_CONTENT);
    assert_eq!(f.post("/v1/reports", body, "203.0.113.4").await, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn only_the_owner_reads_the_numbers() {
    let f = Fixture::new(&[]);
    let wrong = format!("Basic {}", STANDARD.encode("owner:made-up passwore"));
    for path in ["/", "/page.js"] {
        for credentials in [None, Some(wrong.as_str())] {
            let mut request = Request::get(path);
            if let Some(credentials) = credentials {
                request = request.header(header::AUTHORIZATION, credentials);
            }
            let response = peer(f.service.private(PASSWORD.into())).oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
    }
    let request = Request::get("/").body(Body::empty()).unwrap();
    assert_eq!(peer(f.service.public()).oneshot(request).await.unwrap().status(), StatusCode::NOT_FOUND);
    assert!(f.page().await.contains("No reports yet."));
}

#[test]
fn unsafe_settings_stop_the_start() {
    let read = |name: &str, value: &str| Settings::read(|other| (other == name).then(|| value.to_owned()));
    assert!(read("HARMOS_USAGE_PAGE_PASSWORD", "short").is_err());
    assert!(read("HARMOS_USAGE_CLOSED", "yes").is_err());
    assert!(read("HARMOS_USAGE_ADDRESS_HEADER", "X Real IP").is_err());
    assert!(read("HARMOS_USAGE_DOWNLOADS", "dokime=\"><script>").is_err());
    assert!(read("HARMOS_USAGE_DOWNLOADS", "other=owner/repository").is_err());
    assert!(read("", "").unwrap().page.is_none());
    assert_eq!(read("HARMOS_USAGE_DOWNLOADS", "dokime=owner/repository").unwrap().downloads, [(App::Dokime, "owner/repository".into())]);
}
