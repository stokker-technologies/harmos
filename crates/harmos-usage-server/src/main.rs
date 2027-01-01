/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Run the Server, or Ask a Running One Whether It Works (`health`, for the Container's Health Check).

/* === Imports === */

// Standard Library Imports
use std::env;
use std::process::ExitCode;

// Third Party Imports
use tracing_subscriber::EnvFilter;

// Local Imports
use harmos_usage_server::config::Settings;
use harmos_usage_server::{Error, Result, healthy, run};

/* === Private Functions === */

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_env_filter(EnvFilter::new("info")).init();
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<()> {
    let settings = Settings::read(|name| env::var(name).ok())?;
    match env::args().nth(1).as_deref() {
        None => tokio::runtime::Runtime::new()?.block_on(run(settings)),
        Some("health") => healthy(&settings),
        Some(other) => Err(Error::Setting(format!("{other:?} is not a command; Use health or none"))),
    }
}
