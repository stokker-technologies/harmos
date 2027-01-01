/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Settings Read From the Environment, Each With a Default.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::PathBuf;

// Third Party Imports
use axum::http::HeaderName;
use harmos_usage::App;

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

const PASSWORD_LENGTH: usize = 16;

/* === Structs === */

#[derive(Clone, Debug)]
pub struct Settings {
    /// The Header in Which a Proxy on a Private Network Names the Sender; Its Last Address Counts.
    pub address_header: HeaderName,
    /// Refuse New Reports; Deletion Keeps Working.
    pub closed: bool,
    pub database: PathBuf,
    /// GitHub Repository of Each App, for the Download Counts on the Private Page.
    pub downloads: Vec<(App, String)>,
    pub limits: Limits,
    /// Address of Reports, Deletions and the Health Check.
    pub listen: SocketAddr,
    /// The Private Page Opens Its Own Port, and Only With a Password.
    pub page: Option<Page>,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Installations Seen for the First Time, per UTC Day and for All Apps Together.
    pub new_installations_per_day: u32,
    /// Reports, and Separately Deletions, per Network Address and Hour.
    pub requests_per_hour: u32,
    pub storage_bytes: u64,
}

#[derive(Clone)]
pub struct Page {
    pub listen: SocketAddr,
    pub password: String,
}

/* === Implementations === */

impl Settings {
    /// Read `HARMOS_USAGE_*` Settings; an Empty One Counts as Not Set.
    pub fn read(variable: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let setting = |name: &str| variable(name).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let page = match setting("HARMOS_USAGE_PAGE_PASSWORD") {
            None => None,
            Some(password) if password.len() < PASSWORD_LENGTH => {
                return Err(Error::Setting(format!("HARMOS_USAGE_PAGE_PASSWORD needs at least {PASSWORD_LENGTH} characters")));
            }
            Some(password) => Some(Page {
                listen: parse(setting("HARMOS_USAGE_PAGE_LISTEN"), "HARMOS_USAGE_PAGE_LISTEN", SocketAddr::from(([0, 0, 0, 0], 8081)))?,
                password,
            }),
        };
        let mut downloads = Vec::new();
        for pair in setting("HARMOS_USAGE_DOWNLOADS").iter().flat_map(|value| value.split(',')) {
            let (app, repository) = pair
                .split_once('=')
                .and_then(|(app, repository)| Some((App::ALL.into_iter().find(|known| known.id() == app.trim())?, repository.trim())))
                .filter(|(_, repository)| is_repository(repository))
                .ok_or_else(|| Error::Setting(format!("HARMOS_USAGE_DOWNLOADS: {pair:?} is not app=owner/repository")))?;
            downloads.push((app, repository.to_owned()));
        }
        let megabytes: u64 = parse(setting("HARMOS_USAGE_STORAGE_MB"), "HARMOS_USAGE_STORAGE_MB", 1024)?;
        Ok(Self {
            address_header: parse(
                setting("HARMOS_USAGE_ADDRESS_HEADER"),
                "HARMOS_USAGE_ADDRESS_HEADER",
                HeaderName::from_static("x-forwarded-for"),
            )?,
            closed: parse(setting("HARMOS_USAGE_CLOSED"), "HARMOS_USAGE_CLOSED", false)?,
            database: setting("HARMOS_USAGE_DATABASE").unwrap_or_else(|| "/data/usage.sqlite3".into()).into(),
            downloads,
            limits: Limits {
                new_installations_per_day: parse(setting("HARMOS_USAGE_NEW_PER_DAY"), "HARMOS_USAGE_NEW_PER_DAY", 500)?,
                requests_per_hour: parse(setting("HARMOS_USAGE_REQUESTS_PER_HOUR"), "HARMOS_USAGE_REQUESTS_PER_HOUR", 120)?,
                storage_bytes: megabytes.saturating_mul(1024 * 1024),
            },
            listen: parse(setting("HARMOS_USAGE_LISTEN"), "HARMOS_USAGE_LISTEN", SocketAddr::from(([0, 0, 0, 0], 8080)))?,
            page,
        })
    }
}

impl std::fmt::Debug for Page {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Page").field("listen", &self.listen).finish_non_exhaustive()
    }
}

/* === Private Functions === */

fn parse<T: std::str::FromStr>(value: Option<String>, name: &str, default: T) -> Result<T> {
    value.map_or(Ok(default), |value| value.parse().map_err(|_| Error::Setting(format!("{name}: {value:?} is not valid"))))
}

fn is_repository(name: &str) -> bool {
    let valid = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
    name.split_once('/').is_some_and(|(owner, repository)| valid(owner) && valid(repository))
}
