/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Counts Use by Day and Sends It in the Background, Only While the User Shares It. A Failure Is Logged
// and Tried Again Later; It Never Reaches the Application

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports
use crate::schema::{App, Day, Deletion, Installation, MAX_AGE, MAX_COUNT, Report, SCHEMA, UsageDay, Version};

/* === Constants === */

/// A pause between two inputs that is longer than this counts as idle.
pub const IDLE: Duration = Duration::from_secs(120);

/// How often use is saved and, when a report would say something new, sent.
const INTERVAL: Duration = Duration::from_secs(30 * 60);

/// The answer to a report once collection is over (410 Gone). A deletion never gets it.
const CLOSED: u16 = 410;

/* === Type Aliases === */

/// Posts a JSON body to an address and returns the HTTP status code of the answer, or why there was none. It runs
/// on a background thread, and should give up after some seconds, follow no redirects and add no headers that
/// identify the user.
pub type Post = Box<dyn Fn(&str, Vec<u8>) -> Result<u16, String> + Send + Sync>;

/* === Structs === */

pub struct Config {
    pub app: App,
    pub version: Version,

    /// The server's address without a path, such as `https://usage.example.com`.
    pub endpoint: String,

    /// The file that holds the installation's number and the days not sent yet. It exists only once the
    /// user has shared something. Keep it in the user's application data, where an update or a reinstall
    /// leaves it, or the same installation is counted twice. Running copies of the application share it,
    /// with the help of two empty files beside it.
    pub state: PathBuf,

    pub post: Post,
}

/// The usage of one application. It starts off, and does nothing until [`Usage::share`] turns it on.
#[derive(Clone)]
pub struct Usage {
    shared: Arc<Shared>,
    /// Wakes the background thread; the thread ends when the last clone is gone.
    wake: Sender<()>,
}

struct Shared {
    config: Config,
    /// Mirrors `State::installation`, so an input costs nothing while sharing is off.
    on: AtomicBool,
    state: Mutex<State>,
    /// Held while a request is under way, so a deletion never overtakes a report.
    sending: Mutex<()>,
    /// Taken by the background thread when it starts.
    woken: Mutex<Option<Receiver<()>>>,
}

/// What this copy of the application knows and has not written to the state file yet.
#[derive(Default)]
struct State {
    /// The installation this copy counts for; `None` while sharing is off.
    installation: Option<Installation>,
    unsaved: BTreeMap<Day, Use>,
    last_input: Option<Instant>,
}

#[derive(Default)]
struct Use {
    active: Duration,
    count: u32,
}

/// The state file.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// Turned off by one running copy, sharing ends in all of them.
    sharing: bool,
    /// The server said that collection is over.
    closed: bool,
    installation: Option<Installation>,
    days: BTreeMap<Day, Tally>,
}

#[derive(Serialize, Deserialize)]
struct Tally {
    version: Version,
    active: Duration,
    count: u32,
    /// What the server last accepted for this day.
    sent: Option<UsageDay>,
}

/* === Enums === */

/// Why the user's data could not be deleted. It is kept so that the user can try again.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the usage server did not delete the data: {0}")]
    Server(String),

    #[error("the usage file could not be changed: {0}")]
    File(#[from] io::Error),
}

/* === Implementations === */

impl Usage {
    pub fn new(config: Config) -> Self {
        let (wake, woken) = channel();
        let shared = Shared {
            config,
            on: AtomicBool::new(false),
            state: Mutex::default(),
            sending: Mutex::default(),
            woken: Mutex::new(Some(woken)),
        };
        Self { shared: Arc::new(shared), wake }
    }

    /// Follows the user's choice. Call it at start and on every change. Turning sharing off discards
    /// what was not sent yet, and ends it in every running copy of the application. Once collection is
    /// closed, turning it on does nothing.
    pub fn share(&self, on: bool) {
        self.shared.share(on, Day::today());
        if !self.shared.on.load(Ordering::Relaxed) {
            return;
        }
        if let Some(woken) = lock(&self.shared.woken).take() {
            let shared = self.shared.clone();
            let worker = std::thread::Builder::new().name("usage".into()).spawn(move || {
                loop {
                    shared.send(Day::today());
                    if woken.recv_timeout(INTERVAL) == Err(RecvTimeoutError::Disconnected) {
                        break;
                    }
                }
            });
            if let Err(error) = worker {
                tracing::warn!(%error, "Start usage reports");
            }
        } else {
            let _ = self.wake.send(());
        }
    }

    /// Whether the server has closed collection for good. The application no longer needs to ask for
    /// consent then; [`Usage::delete`] still works.
    pub fn is_closed(&self) -> bool {
        self.shared.read().closed
    }

    /// Notes an input such as a key press or a mouse move; cheap enough to call on each one.
    pub fn input(&self) {
        if self.shared.on.load(Ordering::Relaxed) {
            self.shared.input(Instant::now(), Day::today());
        }
    }

    /// Adds one to what [`App::counts`] names.
    pub fn count(&self) {
        self.shared.count(Day::today());
    }

    /// Saves what was counted; call it when the application quits. It is sent at the next start.
    pub fn save(&self) {
        self.shared.save();
    }

    /// Turns sharing off and asks the server to delete all it holds about this installation, then forgets
    /// the installation's number. It waits for the server, so call it off the UI thread.
    pub fn delete(&self) -> Result<(), Error> {
        self.shared.delete(Day::today())
    }
}

impl Shared {
    fn share(&self, on: bool, today: Day) {
        let mut state = lock(&self.state);
        if !on {
            self.stop(&mut state);
            // Before Consent There Is No File, and This Must Not Make One.
            if self.config.state.exists() {
                let cleared = self.edit(|saved| {
                    saved.sharing = false;
                    saved.days.clear();
                });
                if let Err(error) = cleared {
                    tracing::warn!(%error, "Clear usage file");
                }
            }
            return;
        }
        if state.installation.is_some() {
            return;
        }
        let started = Installation::random().map_err(io::Error::other).and_then(|new| {
            self.edit(|saved| {
                saved.sharing = !saved.closed;
                saved.sharing.then(|| *saved.installation.get_or_insert(new))
            })
        });
        match started {
            Ok(installation) => {
                state.installation = installation;
                self.on.store(installation.is_some(), Ordering::Relaxed);
                if installation.is_some() {
                    // Starting the Application Is Use, Even Without an Input After It.
                    state.unsaved.entry(today).or_default();
                }
            }
            Err(error) => tracing::warn!(%error, "Start usage reports"),
        }
    }

    fn stop(&self, state: &mut State) {
        self.on.store(false, Ordering::Relaxed);
        *state = State::default();
    }

    fn input(&self, now: Instant, today: Day) {
        let mut state = lock(&self.state);
        if state.installation.is_none() {
            return;
        }
        let pause = state.last_input.map(|last| now.saturating_duration_since(last));
        if pause.is_some_and(|pause| pause < Duration::from_secs(1)) {
            return;
        }
        state.last_input = Some(now);
        state.unsaved.entry(today).or_default().active += pause.filter(|pause| *pause <= IDLE).unwrap_or_default();
    }

    fn count(&self, today: Day) {
        let mut state = lock(&self.state);
        if state.installation.is_some() {
            let day = state.unsaved.entry(today).or_default();
            day.count = day.count.saturating_add(1);
        }
    }

    fn save(&self) {
        self.update(&mut lock(&self.state), |_, _| ());
    }

    /// Adds what this copy counted to the state file, then lets `work` use it. Sharing that another copy turned
    /// off, deleted or found closed ends here too, and then there is no result.
    fn update<T>(&self, state: &mut State, work: impl FnOnce(&mut Saved, Installation) -> T) -> Option<T> {
        let installation = state.installation?;
        let result = self.edit(|saved| {
            if !saved.sharing || saved.installation != Some(installation) {
                return None;
            }
            for (day, used) in &state.unsaved {
                let version = &self.config.version;
                let tally = saved.days.entry(*day).or_insert_with(|| Tally::new(version));
                tally.version.clone_from(version);
                tally.active += used.active;
                tally.count = tally.count.saturating_add(used.count).min(MAX_COUNT);
            }
            Some(work(saved, installation))
        });
        match result {
            Ok(Some(result)) => {
                state.unsaved.clear();
                Some(result)
            }
            Ok(None) => {
                self.stop(state);
                None
            }
            Err(error) => {
                tracing::warn!(%error, "Save usage file");
                None
            }
        }
    }

    /// Sends the days whose report would say something the server has not accepted yet.
    fn send(&self, today: Day) {
        let _sending = lock(&self.sending);
        if !self.on.load(Ordering::Relaxed) {
            return;
        }
        let _others = match self.exclusive("sending") {
            Ok(file) => file,
            Err(error) => return tracing::warn!(%error, "Send usage report"),
        };
        let report = self.update(&mut lock(&self.state), |saved, installation| {
            // Bounds the Queue of an Application That Stays Offline. Today Stays for Its Next Input.
            saved.days.retain(|day, tally| {
                (-1..=MAX_AGE).contains(&day.until(today)) && (*day >= today || tally.sent.as_ref() != Some(&tally.report(*day)))
            });
            let days = saved.days.iter().map(|(day, tally)| (tally.report(*day), &tally.sent));
            let days = days.filter(|(report, sent)| sent.as_ref() != Some(report)).map(|(report, _)| report).collect();
            Report {
                schema: SCHEMA,
                app: self.config.app,
                installation,
                days,
            }
        });
        let Some(report) = report.filter(|report| !report.days.is_empty()) else { return };
        match self.post("/v1/reports", &report) {
            Ok(200..=299) => {
                self.update(&mut lock(&self.state), |saved, _| {
                    for sent in report.days {
                        if let Some(tally) = saved.days.get_mut(&sent.day) {
                            tally.sent = Some(sent);
                        }
                    }
                });
            }
            Ok(CLOSED) => {
                let mut state = lock(&self.state);
                self.stop(&mut state);
                let closed = self.edit(|saved| {
                    // Another Copy May Have Deleted the Number Meanwhile; It Is Not Brought Back.
                    saved.closed = true;
                    saved.sharing = false;
                    saved.days.clear();
                });
                if let Err(error) = closed {
                    tracing::warn!(%error, "Close usage file");
                }
            }
            Ok(status) => tracing::debug!(status, "Send usage report"),
            Err(error) => tracing::debug!(%error, "Send usage report"),
        }
    }

    fn delete(&self, today: Day) -> Result<(), Error> {
        self.share(false, today);
        if !self.config.state.exists() {
            return Ok(());
        }
        let _sending = lock(&self.sending);
        let _others = self.exclusive("sending")?;
        if let Some(installation) = self.read().installation {
            let deletion = Deletion {
                schema: SCHEMA,
                app: self.config.app,
                installation,
            };
            match self.post("/v1/delete", &deletion).map_err(Error::Server)? {
                200..=299 => {}
                status => return Err(Error::Server(format!("it answered {status}"))),
            }
        }
        let _editing = self.exclusive("lock")?;
        match fs::remove_file(&self.config.state) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    fn post(&self, path: &str, body: &impl Serialize) -> Result<u16, String> {
        let body = serde_json::to_vec(body).map_err(|error| error.to_string())?;
        (self.config.post)(&format!("{}{path}", self.config.endpoint.trim_end_matches('/')), body)
    }

    /// Changes the state file while no other copy does, and replaces it whole, so a crash leaves the old one.
    fn edit<T>(&self, change: impl FnOnce(&mut Saved) -> T) -> io::Result<T> {
        let _editing = self.exclusive("lock")?;
        let mut saved = self.read();
        let before = serde_json::to_vec(&saved)?;
        let result = change(&mut saved);
        let after = serde_json::to_vec(&saved)?;
        if after != before {
            let partial = self.config.state.with_extension("part");
            fs::write(&partial, after)?;
            fs::rename(&partial, &self.config.state)?;
        }
        Ok(result)
    }

    fn read(&self) -> Saved {
        let read = fs::read(&self.config.state).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?));
        read.unwrap_or_else(|error: io::Error| {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, "Read usage file; starting a new one");
            }
            Saved::default()
        })
    }

    /// Waits for the other running copies. The empty file stays, because removing it could let two of them in.
    fn exclusive(&self, extension: &str) -> io::Result<File> {
        // Windows Locks Only a File Opened for Reading or Full Writing, Not One Opened to Append.
        let file = File::options().create(true).write(true).truncate(false).open(self.config.state.with_extension(extension))?;
        match file.lock() {
            // Some Network Folders Have No Locks; One Running Copy Is Still Correct There.
            Err(error) if error.kind() != io::ErrorKind::Unsupported => Err(error),
            _ => Ok(file),
        }
    }
}

impl Tally {
    fn new(version: &Version) -> Self {
        Self {
            version: version.clone(),
            active: Duration::ZERO,
            count: 0,
            sent: None,
        }
    }

    fn report(&self, day: Day) -> UsageDay {
        UsageDay {
            day,
            version: self.version.clone(),
            active_time: self.active.into(),
            count: self.count,
        }
    }
}

/* === Private Functions === */

/// Usage must not fail the application, so a panic elsewhere does not close the lock.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ActiveTime;
    use std::sync::atomic::AtomicU16;

    const OFFLINE: u16 = 0;

    type Sent = Arc<Mutex<Vec<(String, String)>>>;

    struct Fixture {
        folder: tempfile::TempDir,
        sent: Sent,
        status: Arc<AtomicU16>,
        usage: Usage,
    }

    impl Fixture {
        fn new() -> Self {
            Self::at(tempfile::tempdir().unwrap())
        }

        fn at(folder: tempfile::TempDir) -> Self {
            let (sent, status) = (Sent::default(), Arc::new(AtomicU16::new(204)));
            let usage = Self::copy(&folder, &sent, &status);
            Self { folder, sent, status, usage }
        }

        /// One more running copy of the application.
        fn copy(folder: &tempfile::TempDir, sent: &Sent, status: &Arc<AtomicU16>) -> Usage {
            let (log, status) = (sent.clone(), status.clone());
            Usage::new(Config {
                app: App::Dokime,
                version: "0.1.30-dev".parse().unwrap(),
                endpoint: "https://usage.example.com/".into(),
                state: folder.path().join("usage.json"),
                post: Box::new(move |url, body| {
                    lock(&log).push((url.to_owned(), String::from_utf8(body).unwrap()));
                    match status.load(Ordering::Relaxed) {
                        OFFLINE => Err("offline".into()),
                        status => Ok(status),
                    }
                }),
            })
        }

        fn restart(self) -> Self {
            self.usage.save();
            Self::at(self.folder)
        }

        fn answer(&self, status: u16) {
            self.status.store(status, Ordering::Relaxed);
        }

        fn requests(&self) -> usize {
            lock(&self.sent).len()
        }

        fn last(&self) -> Report {
            serde_json::from_str(&lock(&self.sent).last().unwrap().1).unwrap()
        }

        fn shared(&self) -> &Shared {
            &self.usage.shared
        }
    }

    fn day(offset: i64) -> Day {
        "2027-01-10".parse::<Day>().unwrap().plus(offset)
    }

    #[test]
    fn nothing_is_sent_or_saved_before_consent() {
        let f = Fixture::new();
        f.usage.share(false);
        f.usage.input();
        f.usage.count();
        f.usage.save();
        f.shared().send(day(0));
        f.usage.delete().unwrap();
        assert_eq!(f.requests(), 0);
        assert_eq!(std::fs::read_dir(f.folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn consent_starts_the_background_report() {
        let f = Fixture::new();
        f.usage.share(true);
        let start = Instant::now();
        while f.requests() == 0 {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(lock(&f.sent)[0].0, "https://usage.example.com/v1/reports");
        f.last().validate(Day::today()).unwrap();
        assert_eq!(f.last().days[0].version.as_str(), "0.1.30");
    }

    #[test]
    fn opting_out_discards_the_queue_and_stops_sending() {
        let f = Fixture::new();
        f.answer(OFFLINE);
        f.shared().share(true, day(0));
        f.shared().count(day(0));
        f.shared().send(day(0));
        assert_eq!(f.requests(), 1);
        f.answer(204);
        f.shared().share(false, day(0));
        f.shared().count(day(0));
        f.shared().input(Instant::now(), day(0));
        f.shared().send(day(0));
        assert_eq!(f.requests(), 1);
        let saved = std::fs::read_to_string(f.folder.path().join("usage.json")).unwrap();
        assert!(saved.contains(r#""days":{}"#), "{saved}");
        let f = f.restart();
        f.shared().share(true, day(1));
        f.shared().send(day(1));
        assert_eq!(f.last().days.iter().map(|d| (d.day, d.count)).collect::<Vec<_>>(), [(day(1), 0)]);
    }

    #[test]
    fn an_opt_out_during_a_request_keeps_nothing() {
        let f = Fixture::new();
        f.shared().share(true, day(0));
        // The Choice Was Saved as Off, but the Application Ended Before the Queue Was Cleared.
        let f = f.restart();
        f.shared().share(false, day(0));
        f.shared().send(day(0));
        assert_eq!(f.requests(), 0);
        assert!(f.shared().read().days.is_empty());
    }

    #[test]
    fn a_long_outage_keeps_a_bounded_queue() {
        let f = Fixture::new();
        f.answer(OFFLINE);
        f.shared().share(true, day(0));
        for offset in 0..100 {
            f.shared().count(day(offset));
            f.shared().send(day(offset));
        }
        let f = f.restart();
        f.shared().share(true, day(99));
        f.shared().send(day(99));
        let report = f.last();
        report.validate(day(99)).unwrap();
        assert_eq!(report.days.len() as i64, MAX_AGE + 1);
        assert_eq!(report.days[0].day, day(99 - MAX_AGE));
        f.shared().send(day(100));
        assert_eq!(f.requests(), 1, "what the server has is not sent again");
    }

    #[test]
    fn a_day_is_sent_again_only_when_its_report_changes() {
        let f = Fixture::new();
        f.shared().share(true, day(0));
        f.shared().send(day(0));
        let start = Instant::now();
        let input = |seconds| f.shared().input(start + Duration::from_secs(seconds), day(0));
        for seconds in (0..=240).step_by(60) {
            input(seconds);
        }
        f.shared().send(day(0));
        assert_eq!(f.requests(), 1, "four minutes are still under five");
        input(300);
        input(4000);
        input(4060);
        f.shared().send(day(0));
        assert_eq!((f.requests(), f.last().days[0].active_time), (2, ActiveTime::Under30Minutes), "the idle hour is left out");
        f.shared().count(day(0));
        f.shared().send(day(0));
        assert_eq!((f.requests(), f.last().days[0].count), (3, 1));
    }

    #[test]
    fn deletion_names_the_installation_and_then_forgets_it() {
        let f = Fixture::new();
        f.shared().share(true, day(0));
        f.shared().send(day(0));
        let first = f.last().installation;
        f.answer(OFFLINE);
        assert!(f.shared().delete(day(0)).is_err());
        f.answer(204);
        f.shared().delete(day(0)).unwrap();
        let (url, body) = lock(&f.sent).last().unwrap().clone();
        assert_eq!(url, "https://usage.example.com/v1/delete");
        assert_eq!(serde_json::from_str::<Deletion>(&body).unwrap().installation, first);
        for entry in std::fs::read_dir(f.folder.path()).unwrap() {
            assert_eq!(entry.unwrap().metadata().unwrap().len(), 0, "only the empty lock files stay");
        }
        f.shared().send(day(0));
        assert_eq!(f.requests(), 3);
        f.shared().share(true, day(0));
        f.shared().send(day(0));
        assert_ne!(f.last().installation, first);
    }

    #[test]
    fn a_damaged_or_unwritable_file_never_fails_the_application() {
        let f = Fixture::new();
        std::fs::write(f.folder.path().join("usage.json"), "{").unwrap();
        f.shared().share(true, day(0));
        f.shared().send(day(0));
        assert_eq!(f.requests(), 1);
        let Fixture { folder, usage, .. } = f;
        folder.close().unwrap();
        usage.count();
        usage.save();
    }

    #[test]
    fn a_closed_collection_stops_for_good_but_still_deletes() {
        let f = Fixture::new();
        f.shared().share(true, day(0));
        f.shared().send(day(0));
        let installation = f.last().installation;
        f.answer(CLOSED);
        f.shared().send(day(1));
        assert!(!f.usage.is_closed(), "nothing new was sent, so nothing was answered");
        f.shared().count(day(1));
        f.shared().send(day(1));
        assert!(f.usage.is_closed());
        assert!(f.shared().read().days.is_empty());

        let f = f.restart();
        assert!(f.usage.is_closed());
        f.usage.share(true);
        f.usage.count();
        f.shared().send(day(2));
        assert_eq!(f.requests(), 0);
        f.usage.delete().unwrap();
        assert!(lock(&f.sent)[0].1.contains(&installation.to_string()));
    }

    #[test]
    fn running_copies_add_up_and_stop_together() {
        let f = Fixture::new();
        let other = Fixture::copy(&f.folder, &f.sent, &f.status);
        f.shared().share(true, day(0));
        other.shared.share(true, day(0));
        for _ in 0..2 {
            f.shared().count(day(0));
            other.shared.count(day(0));
        }
        other.save();
        f.shared().send(day(0));
        assert_eq!(f.last().days[0].count, 4);
        let installation = f.last().installation;
        other.shared.count(day(0));
        other.shared.send(day(0));
        assert_eq!((f.last().days[0].count, f.last().installation), (5, installation));

        other.shared.count(day(0));
        f.shared().share(false, day(0));
        other.shared.send(day(0));
        other.shared.count(day(0));
        other.save();
        assert_eq!(f.requests(), 2);
        assert!(f.shared().read().days.is_empty());

        f.shared().share(true, day(0));
        other.shared.share(true, day(0));
        other.shared.count(day(0));
        f.shared().delete(day(0)).unwrap();
        other.shared.send(day(0));
        assert_eq!(f.requests(), 3, "a deleted installation does not come back");
        assert!(!f.folder.path().join("usage.json").exists());
    }
}
