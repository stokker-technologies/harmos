/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Show the Private Page With Made-Up Data: `cargo run -p harmos-usage-server --example demo`, Then Open
// http://127.0.0.1:8081 With Any User Name and the Password Below.

/* === Imports === */

// Standard Library Imports
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

// Third Party Imports
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::Request;
use harmos_usage::{ActiveTime, App, Day, Report, SCHEMA, UsageDay};
use tower::ServiceExt;

// Local Imports
use harmos_usage_server::Service;
use harmos_usage_server::config::Settings;

/* === Constants === */

const PASSWORD: &str = "made-up password";
const DAYS: i64 = 150;

/* === Private Functions === */

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let folder = tempfile::tempdir()?;
    let database = folder.path().join("usage.sqlite3").to_string_lossy().into_owned();
    let settings = Settings::read(|name| match name {
        "HARMOS_USAGE_DATABASE" => Some(database.clone()),
        "HARMOS_USAGE_DOWNLOADS" => Some("dokime=stokker-technologies/harmos".into()),
        "HARMOS_USAGE_REQUESTS_PER_HOUR" => Some(u32::MAX.to_string()),
        _ => None,
    })?;
    let today = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64 / 86400;
    let now = Arc::new(AtomicI64::new((today - DAYS) * 86400));
    let clock = now.clone();
    let service = Service::open(settings, Arc::new(move || clock.load(Ordering::Relaxed)))?;

    // Live Through Every Day; Each Installation Starts Once and Is Used Less Often Later
    let epoch: Day = "1970-01-01".parse()?;
    let mut random = 7_u32;
    let mut chance = move |percent: u32| {
        random = random.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (random >> 16) % 100 < percent
    };
    for day in today - DAYS..=today {
        now.store(day * 86400 + 43200, Ordering::Relaxed);
        service.maintain()?;
        let age = day - today + DAYS;
        for (app, most) in [(App::Dokime, age * 2 / 3), (App::Kastalia, age / 12)] {
            for installation in 0..=most {
                let used = if installation == most { 100 } else { 45 - (installation % 40) as u32 };
                if !chance(used) {
                    continue;
                }
                let mut bytes = [app as u8; 16];
                bytes[..8].copy_from_slice(&installation.to_le_bytes());
                let report = Report {
                    schema: SCHEMA,
                    app,
                    installation: bytes.into(),
                    days: vec![UsageDay {
                        day: epoch.plus(day),
                        version: (if chance(70) { "0.2.1" } else { "0.2.0" }).parse()?,
                        active_time: ActiveTime::ALL[(installation % 5) as usize],
                        count: (installation % 4) as u32,
                    }],
                };
                let request = Request::post("/v1/reports").body(Body::from(serde_json::to_vec(&report)?))?;
                let router = service.public().layer(MockConnectInfo(SocketAddr::from(([192, 0, 2, 1], 1))));
                assert!(router.oneshot(request).await?.status().is_success());
            }
        }
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8081").await?;
    println!("http://127.0.0.1:8081, password: {PASSWORD}");
    axum::serve(listener, service.private(PASSWORD.into())).await?;
    Ok(())
}
