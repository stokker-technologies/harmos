/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Managed Plugin Process Ownership

/* === Modules === */

mod spawner;
#[cfg(unix)]
mod unix;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod windows;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    collections::{BTreeMap, VecDeque},
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

// Third Party Imports
use harmos_protocol::plugin::{InstanceStopRequest, instance_client::InstanceClient};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::{self as asynchronous, MappedMutexGuard, MutexGuard, watch},
    task::JoinHandle,
    time::Instant,
};

// Local Imports
use super::{Error, Launch, Launches, OutputTail};
use crate::{clock::Clock, runtime::StopParticipant};
use spawner::Spawner;
#[cfg(unix)]
use unix::{Tree, command};
#[cfg(target_os = "windows")]
use windows::{Tree, command};

/* === Constants === */

static SPAWNER: Spawner = Spawner::new();

/// One Read From a Child's Output Pipe.
const READ_BYTES: usize = 4096;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A Program, Arguments, Working Directory and Consumer-Owned Environment.
///
/// The child inherits the host's environment; a `Some` value sets a variable and `None` removes an inherited one.
#[derive(Clone, Debug)]
pub struct Managed {
    pub executable: PathBuf,
    pub arguments: Vec<OsString>,
    pub directory: Option<PathBuf>,
    pub environment: BTreeMap<OsString, Option<OsString>>,
}

/// A Managed Plugin Started Outside the Plugin Manager, Such as a Development Server or a Bundle Inspection.
///
/// The child is owned like a manager's: one process tree, ended with the host on Linux, killed and reaped on drop.
/// Its output is forwarded to the host log like a managed plugin's.
pub struct Started {
    process: Process,
    endpoint: String,
}

/// Where One Launch Leaves Its Process, So the Launch's Owner Reaps It However the Launch Ends.
///
/// The fork holds the slot while it runs, the launch while it starts the process, and the owner
/// while it closes the slot; a slot its owner holds or closed forks nothing.
#[derive(Clone, Default)]
pub(super) struct Launched(Arc<asynchronous::Mutex<Slot>>);

#[derive(Default)]
struct Slot {
    process: Option<Process>,
    closed: bool,
}

pub(super) struct Process {
    child: Option<Child>,
    id: Option<u32>,
    output: Output,
    executable: PathBuf,
    participant: Option<StopParticipant>,
    pub(super) digest: [u8; 32],
    tree: Tree,
}

/// Drains Both Output Pipes for the Child's Whole Life So Neither Can Block It.
struct Output {
    drains: Vec<JoinHandle<()>>,
    tail: Arc<Mutex<Tail>>,
    plugin: Arc<Mutex<Arc<str>>>,
    errors: watch::Receiver<bool>,
}

/// The Bounded Standard-Error Tail Kept for the Child's Whole Life, So an Exit Reports Its Last Words.
struct Tail {
    lines: VecDeque<String>,
    bytes: usize,
    dropped: bool,
    bound: OutputTail,
}

/// Where One Pipe's Lines Come From.
struct Source {
    stream: Stream,
    process: String,
    plugin: Arc<Mutex<Arc<str>>>,
}

/* === Enums === */

#[derive(Clone, Copy)]
enum Stream {
    Output,
    Errors,
}

/* === Traits === */

/* === Implementations === */

impl Managed {
    pub(crate) fn launch(launch: &[String], root: &Path) -> Result<Self, Error> {
        crate::bundle::validate_launch(launch).map_err(|error| Error::Invalid(format!("Start Managed Plugin: {error}")))?;
        let root = root.canonicalize().map_err(|error| Error::Invalid(format!("Resolve Bundle Root: {error}; reinstall the bundle")))?;
        let program = &launch[0];
        let executable = if let Some(relative) =
            crate::bundle::relative_program(program).map_err(|error| Error::Invalid(format!("Start Managed Plugin: {error}")))?
        {
            let executable = root.join(relative).canonicalize().map_err(|error| {
                Error::Invalid(format!("Start Managed Plugin: program {program}: {error}; install program {program} in the bundle"))
            })?;
            if !executable.starts_with(&root) {
                return Err(Error::Invalid(format!(
                    "Start Managed Plugin: program {program} escapes the bundle root; reinstall the bundle"
                )));
            }
            executable
        } else {
            path_program(program, &root, &env::var_os("PATH").unwrap_or_default())?
        };
        if !executable.is_file() {
            return Err(Error::Invalid(format!("Start Managed Plugin: program {program} is not a file; install {program}")));
        }
        let batch =
            executable.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd"));
        if cfg!(target_os = "windows") && batch {
            return Err(Error::Invalid(format!(
                "Start Managed Plugin: program {program} requires a shell; install and invoke a native interpreter directly"
            )));
        }
        Ok(Self {
            executable,
            arguments: launch[1..].iter().map(OsString::from).collect(),
            directory: Some(root),
            environment: BTreeMap::new(),
        })
    }
}

impl Managed {
    /// Start the Program and Await Its Listener Announcement Within `load`; an Earlier Exit Fails With Its Diagnostics.
    ///
    /// `owner` names the plugin in errors and the launch credential; `grace` bounds reaping a start that failed.
    pub async fn start(&self, owner: &str, output: OutputTail, load: Duration, grace: Duration) -> Result<Started, Error> {
        let clock = Clock::default();
        let launches = Launches::new();
        let launched = Launched::default();
        let started = clock
            .timeout(load, async {
                let (mut process, mut launch) = Process::spawn(self, None, &launches, output, owner, &launched).await?;
                process.ready(&mut launch).await
            })
            .await
            .unwrap_or_else(|_| {
                Err(Error::LoadDeadline {
                    plugin: owner.to_owned(),
                    timeout: load,
                    configured_by: "Managed::start",
                    diagnostics: String::new(),
                })
            });
        launches.shutdown().await;
        match (started, launched.close().await) {
            (Ok(address), Some(process)) => Ok(Started {
                process,
                endpoint: format!("http://{address}"),
            }),
            (Ok(_), None) => Err(Error::Invalid(format!("Start Plugin {owner}: the launch was interrupted; start the plugin again"))),
            (Err(error), Some(mut process)) => Err(process.fail(&clock, grace, "Stop Failed Plugin Start", error).await?),
            (Err(error), None) => Err(error),
        }
    }
}

impl Started {
    /// The Announced Plain-HTTP Endpoint Clients Connect To.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn id(&self) -> Option<u32> {
        self.process.id()
    }

    /// Ask the Plugin to Stop, Await Its Exit for `exit`, Then Kill and Reap Its Process Tree Within `grace`.
    ///
    /// A plugin serving remote placements may keep listening after Stop; a zero `exit` kills it once Stop returns.
    pub async fn close(mut self, exit: Duration, grace: Duration) -> Result<(), Error> {
        let clock = Clock::default();
        let stop = async {
            let mut client = InstanceClient::connect(self.endpoint.clone()).await.map_err(|error| Error::Transport(error.to_string()))?;
            client
                .stop(InstanceStopRequest { reason: "Host Closed the Plugin".into() })
                .await
                .map_err(|error| Error::Transport(error.to_string()))
        };
        // A Plugin That Cannot Take Stop Is Killed: Its Exit Wait Starts Once Stop Has Ended or Spent Its Grace.
        let _ = clock.timeout(grace, stop).await;
        match self.process.stop(&clock, clock.now() + exit, grace, "Close Plugin").await {
            Ok(_) | Err(Error::Deadline { .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

impl Launched {
    /// Fork Into This Slot Unless Its Owner Holds or Closed It.
    fn fork(&self, fork: impl FnOnce() -> std::io::Result<Process>) -> std::io::Result<()> {
        let mut slot = self
            .0
            .try_lock()
            .ok()
            .filter(|slot| !slot.closed)
            .ok_or_else(|| std::io::Error::other("the launch was interrupted before its process started; start the plugin again"))?;
        slot.process = Some(fork()?);
        Ok(())
    }

    /// Hold the Launched Process; Its Owner Waits Until the Launch Releases It.
    async fn held(&self) -> Result<MappedMutexGuard<'_, Process>, Error> {
        MutexGuard::try_map(self.0.lock().await, |slot| slot.process.as_mut())
            .map_err(|_| Error::Invalid("Start Managed Plugin: the launch was interrupted; start the plugin again".into()))
    }

    /// Await the Launch and Any Fork in Flight, Then Take the Process to Settle; Nothing Forks Afterwards.
    pub(super) async fn close(&self) -> Option<Process> {
        let mut slot = self.0.lock().await;
        slot.closed = true;
        slot.process.take()
    }
}

impl Process {
    /// Reserve a Launch Credential for `owner`, Then Start the Child With It Into `launched`.
    ///
    /// The returned [`Launch`] belongs inside the load's work, so the load's end revokes it; the
    /// process stays in `launched`, whose owner settles it however the work ends.
    pub(super) async fn spawn<'a>(
        placement: &Managed, participant: Option<StopParticipant>, launches: &Launches, output: OutputTail, owner: &str,
        launched: &'a Launched,
    ) -> Result<(MappedMutexGuard<'a, Self>, Launch), Error> {
        let bytes = tokio::fs::read(&placement.executable)
            .await
            .map_err(|error| Error::Invalid(format!("Start Managed Plugin: read {}: {error}", placement.executable.display())))?;
        let digest = Sha256::digest(bytes).into();
        let launch = launches.reserve(owner).await?;
        let mut command = command(&placement.executable);
        if let Some(directory) = &placement.directory {
            command.current_dir(directory);
        }
        for (name, value) in &placement.environment {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        // The Launch Credential Follows the Placement's Environment, Which Cannot Replace It.
        command
            .args(&placement.arguments)
            .envs(launch.environment())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let executable = placement.executable.clone();
        let slot = launched.clone();
        SPAWNER
            .spawn(command, {
                let owner = owner.to_owned();
                move |command| slot.fork(|| Self::own(command, executable, &owner, participant, digest, output))
            })
            .await
            .map_err(|error| Error::Invalid(format!("Start Managed Plugin: spawn {}: {error}", placement.executable.display())))?;
        Ok((launched.held().await?, launch))
    }

    /// Start `command` and Own the Child, Its Process Tree and Its Output, Which Names `owner` Until [`Self::named`].
    fn own(
        mut command: Command, executable: PathBuf, owner: &str, participant: Option<StopParticipant>, digest: [u8; 32], output: OutputTail,
    ) -> std::io::Result<Self> {
        let mut child = command.spawn()?;
        let tree = Tree::own(&child)?;
        let id = child.id();
        let output = Output::drain(&mut child, &description(&executable, id), owner, output);
        Ok(Self {
            child: Some(child),
            id,
            output,
            executable,
            participant,
            digest,
            tree,
        })
    }

    /// Await the Announcement; the Child's Own Exit Wins Over Waiting for It.
    pub(super) async fn ready(&mut self, launch: &mut Launch) -> Result<String, Error> {
        let process = self.description();
        let child = self.child.as_mut().expect("managed child is owned until reaped");
        tracing::debug!(%process, "waiting for managed plugin announcement");
        let announced = tokio::select! {
            biased;
            exit = child.wait() => Err(exit),
            announced = launch.announced() => Ok(announced),
        };
        match announced {
            Ok(Ok(address)) => Ok(address.to_string()),
            Ok(Err(error)) => Err(Error::Invalid(format!("{error} (process {process})"))),
            Err(exit) => {
                let status = exit.map_err(|error| {
                    self.reap_failure(format!("Reap Managed Plugin: process {process}: {error}; retain its installation"))
                })?;
                self.end_tree(&process).await?;
                // The Child and Its Descendants Have Exited, So Its Standard Error Ends.
                self.output.closed().await;
                let diagnostics = self.diagnostics(Some(status));
                Err(Error::Exited { process, status, diagnostics })
            }
        }
    }

    /// The Plugin Described Itself: Its Forwarded Output Names Its Plugin Identifier From Now On.
    pub(super) fn named(&self, plugin: &str) {
        *self.output.plugin.lock().expect("managed output lock is healthy") = plugin.into();
    }

    /// Describe an Exit the Host Did Not Ask For, Once Standard Error Has Drained or `grace` Has Passed.
    pub(super) async fn exit_diagnostics(&mut self, clock: &Clock, grace: Duration, status: ExitStatus) -> String {
        let _ = clock.timeout(grace, self.output.closed()).await;
        self.diagnostics(Some(status))
    }

    /// Terminate a Child Whose Startup Failed; a Missed Deadline Gains Its Exit Status and Output Tail.
    pub(super) async fn fail(&mut self, clock: &Clock, grace: Duration, action: &str, error: Error) -> Result<Error, Error> {
        self.terminate(clock, grace, action).await?;
        let Error::LoadDeadline { plugin, timeout, configured_by, .. } = error else {
            return Ok(error);
        };
        let _ = clock.timeout(grace, self.output.closed()).await;
        let status = self.child.as_mut().and_then(|child| child.try_wait().ok().flatten());
        let diagnostics = self.diagnostics(status);
        Ok(Error::LoadDeadline {
            plugin,
            timeout,
            configured_by,
            diagnostics,
        })
    }

    pub(super) fn id(&self) -> Option<u32> {
        self.id
    }

    /// Kill the Child, Then Reap It and Its Descendants Within a Fresh `grace` Measured From the Kill.
    pub(super) async fn terminate(&mut self, clock: &Clock, grace: Duration, action: &str) -> Result<(), Error> {
        let process = self.description();
        let exit = self
            .child
            .as_mut()
            .expect("managed child is owned until reaped")
            .try_wait()
            .map_err(|error| self.reap_failure(format!("{action}: inspect process {process}: {error}; retain its installation")))?;
        // A Child That Already Exited May Have Left Descendants, Which Its Reap Still Ends.
        if exit.is_none() {
            self.child
                .as_mut()
                .expect("managed child is owned until reaped")
                .start_kill()
                .map_err(|error| self.reap_failure(format!("{action}: terminate process {process}: {error}; retain its installation")))?;
        }
        clock.timeout_at(clock.now() + grace, self.exited()).await.map_err(|_| {
            self.reap_failure(format!(
                "{action}: process {process} outlived its stop grace period after it was killed; retain its installation"
            ))
        })??;
        Ok(())
    }

    /// Await the Exit a Stop Request Asked For Until `deadline`, Then Terminate the Child.
    pub(super) async fn stop(
        &mut self, clock: &Clock, deadline: Instant, grace: Duration, action: &'static str,
    ) -> Result<ExitStatus, Error> {
        match clock.timeout_at(deadline, self.exited()).await {
            Ok(exit) => exit,
            Err(_) => {
                self.terminate(clock, grace, action).await?;
                Err(Error::Deadline { action })
            }
        }
    }

    fn description(&self) -> String {
        description(&self.executable, self.id)
    }

    /// Describe the Process and Its Exit, Then Its Retained Standard-Error Tail.
    pub(super) fn diagnostics(&self, status: Option<ExitStatus>) -> String {
        let status = status.map_or_else(|| "unknown".to_owned(), |status| status.to_string());
        let mut diagnostics = format!("process {}; exit status {status}", self.description());
        let tail = self.output.tail.lock().expect("managed output lock is healthy");
        if !tail.lines.is_empty() {
            let omitted = if tail.dropped { ", earlier output omitted" } else { "" };
            diagnostics.push_str(&format!("; standard error tail ({} lines{omitted}):", tail.lines.len()));
            for line in &tail.lines {
                diagnostics.push('\n');
                diagnostics.push_str(line);
            }
        }
        diagnostics
    }

    fn reap_failure(&self, message: String) -> Error {
        if let Some(participant) = &self.participant {
            participant.fail(Arc::new(crate::Error::TaskFailed {
                domain: "managed plugin process",
                source: Arc::new(Error::Reap(message.clone())),
            }));
        }
        Error::Reap(message)
    }

    /// Await the Child's Exit, Then End Its Descendants, So a Reaped Plugin Holds None of Its Files.
    pub(super) async fn exited(&mut self) -> Result<ExitStatus, Error> {
        let process = self.description();
        let status = self
            .child
            .as_mut()
            .expect("managed child is owned until reaped")
            .wait()
            .await
            .map_err(|error| self.reap_failure(format!("Reap Managed Plugin: process {process}: {error}; retain its installation")))?;
        self.end_tree(&process).await?;
        Ok(status)
    }

    async fn end_tree(&self, process: &str) -> Result<(), Error> {
        self.tree.end().await.map_err(|error| {
            self.reap_failure(format!("Reap Managed Plugin: descendants of process {process}: {error}; retain its installation"))
        })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        for drain in self.output.drains.drain(..) {
            drain.abort();
        }
        if let Some(mut child) = self.child.take() {
            // Dropping the Tree Ends Any Descendants Either Way.
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            let participant = self.participant.take();
            let process = description(&self.executable, self.id);
            // Cancellation Cannot Discard the Native Exit Obligation.
            let _ = child.start_kill();
            tokio::spawn(async move {
                if let Err(error) = child.wait().await {
                    tracing::error!(%process, %error, "Reap Managed Plugin Process");
                    if let Some(participant) = &participant {
                        participant.fail(Arc::new(crate::Error::TaskFailed {
                            domain: "managed plugin process",
                            source: Arc::new(Error::Reap(format!(
                                "Reap Managed Plugin: process {process}: {error}; retain its installation"
                            ))),
                        }));
                    }
                }
                drop(participant);
            });
        }
    }
}

impl Output {
    /// Take Both Pipes of `child` and Drain Them Until End of File, Naming `plugin` on Every Line.
    fn drain(child: &mut Child, process: &str, plugin: &str, bound: OutputTail) -> Self {
        let tail = Arc::new(Mutex::new(Tail {
            lines: VecDeque::new(),
            bytes: 0,
            dropped: false,
            bound,
        }));
        let plugin = Arc::new(Mutex::new(Arc::from(plugin)));
        let (closed, errors) = watch::channel(false);
        let mut drains = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            let source = Source {
                stream: Stream::Output,
                process: process.to_owned(),
                plugin: plugin.clone(),
            };
            drains.push(tokio::spawn(forward(stdout, source, None, bound.bytes.get())));
        }
        match child.stderr.take() {
            Some(stderr) => {
                let tail = tail.clone();
                let source = Source {
                    stream: Stream::Errors,
                    process: process.to_owned(),
                    plugin: plugin.clone(),
                };
                drains.push(tokio::spawn(async move {
                    forward(stderr, source, Some(tail), bound.bytes.get()).await;
                    closed.send_replace(true);
                }));
            }
            None => {
                closed.send_replace(true);
            }
        }
        Self { drains, tail, plugin, errors }
    }

    async fn closed(&mut self) {
        let _ = self.errors.wait_for(|closed| *closed).await;
    }
}

impl Tail {
    fn push(&mut self, line: String) {
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.lines.len() > self.bound.lines.get() || self.bytes > self.bound.bytes.get() {
            let removed = self.lines.pop_front().expect("an over-bound tail holds a line");
            self.bytes -= removed.len();
            self.dropped = true;
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The One Description of a Managed Process: Its Executable and, When Known, Its Process Identifier.
fn description(executable: &Path, id: Option<u32>) -> String {
    match id {
        Some(id) => format!("{} (pid {id})", executable.display()),
        None => executable.display().to_string(),
    }
}

/// Forward Each Line of One Pipe to the Host Log at Info, Naming the Plugin; Standard Error Also Fills the Tail.
///
/// Plugins write their own diagnostics and logging to these pipes, so the host's default level keeps them.
/// A line longer than `line_bytes` is cut there, so a child writing without newlines cannot grow host memory.
async fn forward(mut pipe: impl AsyncRead + Unpin, source: Source, tail: Option<Arc<Mutex<Tail>>>, line_bytes: usize) {
    let Source { stream, process, plugin } = source;
    let emit = |line: &[u8]| {
        let text = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)).into_owned();
        let plugin = plugin.lock().expect("managed output lock is healthy").clone();
        match stream {
            Stream::Output => tracing::info!(target: "harmos::plugin::stdout", plugin = %plugin, %process, "{text}"),
            Stream::Errors => tracing::info!(target: "harmos::plugin::stderr", plugin = %plugin, %process, "{text}"),
        }
        if let Some(tail) = &tail {
            tail.lock().expect("managed output lock is healthy").push(text);
        }
    };
    let mut buffer = vec![0; READ_BYTES];
    let mut line = Vec::new();
    while let Ok(read) = pipe.read(&mut buffer).await {
        if read == 0 {
            break;
        }
        for &byte in &buffer[..read] {
            if byte == b'\n' {
                emit(&line);
                line.clear();
            } else if line.len() < line_bytes {
                line.push(byte);
            }
        }
    }
    if !line.is_empty() {
        emit(&line);
    }
}

fn path_program(program: &str, root: &Path, path: &OsStr) -> Result<PathBuf, Error> {
    for directory in env::split_paths(path) {
        let mut candidate = root.join(directory).join(program);
        if cfg!(target_os = "windows") && candidate.extension().is_none() {
            candidate.set_extension("exe");
        }
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(Error::Invalid(format!("Start Managed Plugin: program {program} is missing; install {program} and make it available on PATH")))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use std::{
        env, fs,
        num::NonZeroUsize,
        path::Path,
        process::Stdio,
        sync::mpsc,
        time::{Duration, SystemTime},
    };

    use tokio::{runtime::Handle, sync::oneshot};

    use super::{Launched, OutputTail, Process, Tail, command, path_program};
    use crate::clock::Clock;

    #[tokio::test]
    async fn an_interrupted_launch_hands_a_forking_process_to_its_owner_who_reaps_it() {
        // Fork a Child That Runs in a Folder Until Killed, and Hold the Fork Open on the Spawner Side.
        let folder = tempfile::tempdir().unwrap();
        let launched = Launched::default();
        let (forking, forked) = oneshot::channel();
        let (release, released) = mpsc::channel::<()>();
        let (runtime, slot, directory) = (Handle::current(), launched.clone(), folder.path().to_owned());
        let spawner = std::thread::spawn(move || {
            let _entered = runtime.enter();
            slot.fork(|| {
                forking.send(()).unwrap();
                released.recv().unwrap();
                let program = if cfg!(windows) { "cmd" } else { "cat" };
                let mut command = command(Path::new(program));
                command.current_dir(directory).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
                let output = OutputTail {
                    lines: NonZeroUsize::new(8).unwrap(),
                    bytes: NonZeroUsize::new(1024).unwrap(),
                };
                Process::own(command, program.into(), "interrupted", None, [0; 32], output)
            })
        });
        forked.await.unwrap();

        // The Launch Was Dropped; Its Owner Closes the Slot and Waits for the Fork in Flight.
        let mut closing = Box::pin(launched.close());
        assert!(futures_util::poll!(closing.as_mut()).is_pending(), "Wait for the Fork in Flight");
        release.send(()).unwrap();
        let mut process = closing.await.expect("the forked process reaches the owner");
        spawner.join().unwrap().unwrap();

        // Settling Returns Only After the Child Has Exited, So Its Folder Can Be Removed.
        let (clock, _controller) = Clock::virtual_at(SystemTime::UNIX_EPOCH);
        process.terminate(&clock, Duration::from_secs(1), "Settle Interrupted Launch").await.unwrap();
        assert!(process.child.as_mut().unwrap().try_wait().unwrap().is_some());
        drop(process);
        folder.close().unwrap();

        // A Closed Slot Forks Nothing.
        assert!(launched.fork(|| unreachable!("a closed slot never forks")).is_err());
    }

    #[test]
    fn path_resolution_and_missing_program() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("programs");
        fs::create_dir(&directory).unwrap();
        let program = directory.join(format!("interpreter{}", env::consts::EXE_SUFFIX));
        fs::write(&program, b"program").unwrap();
        let path = env::join_paths([root.path().join("absent"), directory]).unwrap();
        assert_eq!(path_program("interpreter", root.path(), &path).unwrap(), program);
        let error = path_program("missing-interpreter", root.path(), &path).unwrap_err();
        assert!(error.to_string().contains("install missing-interpreter"));
    }

    #[test]
    fn the_tail_keeps_the_newest_lines_within_both_bounds() {
        // Bound the Tail to Three Lines and Eleven Bytes.
        let mut tail = Tail {
            lines: Default::default(),
            bytes: 0,
            dropped: false,
            bound: OutputTail {
                lines: NonZeroUsize::new(3).unwrap(),
                bytes: NonZeroUsize::new(11).unwrap(),
            },
        };
        for line in ["one", "two", "three"] {
            tail.push(line.into());
        }
        assert!(!tail.dropped);

        // The Line Bound and Then the Byte Bound Push Out the Oldest Lines.
        tail.push("four".into());
        assert_eq!(tail.lines, ["three", "four"]);
        tail.push("abcdefghij".into());
        assert_eq!(tail.lines, ["abcdefghij"]);
        assert!(tail.dropped);
    }
}
