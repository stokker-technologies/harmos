/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Read Bytes From Plugin, Host, FTP and SSH Sources Through One Change Engine.

/* === Modules === */

#[cfg(feature = "ftp")]
mod ftp;
mod host;
#[cfg(any(feature = "ftp", feature = "ssh"))]
mod remote;
#[cfg(feature = "ssh")]
mod ssh;

/* === Re-Exports === */

pub use harmos_protocol::model::{Source, SourceFile, SshLocation, source::Location};
pub use harmos_protocol::plugin::FilesListRequest;

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(any(feature = "ftp", feature = "ssh"))]
use std::{collections::HashMap, sync::Mutex};

// Third Party Imports
use bytes::Bytes;

// Local Imports
use crate::{BackendFailure, Error, Result, StorageFuture, StorageManager};
use harmos_protocol::source::Selection;

/* === Constants === */

/// Leading Bytes That Recognize a File Whose Transport Has No File Identity.
const FINGERPRINT_BYTES: u64 = 256;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Lists and Reads Sources for the Calling Plugin; Built Once per Runtime With Credentials and Plugin Access.
///
/// SSH Sources Need a Host Built With the Opt-In `ssh` Feature; Without It They Are Refused.
pub struct Sources {
    storage: StorageManager,
    #[cfg_attr(not(any(feature = "ftp", feature = "ssh")), expect(dead_code, reason = "only remote transports resolve secrets"))]
    credentials: Arc<dyn Credentials>,
    plugins: Arc<dyn PluginFiles>,
    trust: Trust,
    /// Logged-In Remote Sessions Between Calls, by Plugin, Server and Secret: Every Reader of a Server Shares Them.
    #[cfg(any(feature = "ftp", feature = "ssh"))]
    idle: Mutex<HashMap<String, Vec<Kept>>>,
}

/// Where a File Was Read Up To: Its Identity and the Next Offset.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cursor {
    pub identity: Vec<u8>,
    pub offset: u64,
}

/// New Bytes of a File, the Cursor After Them and How the File Changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub data: Bytes,
    pub cursor: Cursor,
    pub change: Option<Change>,
}

#[derive(Clone, Debug, Default)]
struct Trust {
    known_hosts: Option<PathBuf>,
    certificates: Option<PathBuf>,
}

/// A Message Error That Names the Action.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Failure(String);

/* === Enums === */

/// How a File Changed Since a Cursor; Data Restarts at Offset 0 After Truncation or Replacement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Truncated,
    Replaced,
    Vanished,
}

/// A Secret the Product Resolves for a Plugin.
#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    Password(String),
    PrivateKey(String),
}

enum Session<'a> {
    Plugin {
        files: &'a dyn PluginFiles,
        plugin: &'a str,
        chunk: u64,
    },
    Host(&'a StorageManager),
    // Remote Sessions Are Boxed: Each Is Far Larger Than the Local Variants.
    #[cfg(feature = "ftp")]
    Ftp(Box<ftp::Session>),
    #[cfg(feature = "ssh")]
    Ssh(Box<ssh::Session>),
}

/// A Logged-In Remote Session Kept Between Calls.
#[cfg(any(feature = "ftp", feature = "ssh"))]
enum Kept {
    #[cfg(feature = "ftp")]
    Ftp(Box<ftp::Session>),
    #[cfg(feature = "ssh")]
    Ssh(Box<ssh::Session>),
}

/* === Traits === */

/// Resolves Source Secrets; the Product Scopes Them to the Calling Plugin.
pub trait Credentials: Send + Sync {
    fn resolve<'a>(&'a self, plugin: &'a str, secret: &'a str) -> StorageFuture<'a, Credential>;
}

/// The Built-In File Service of a Plugin, Reached Only by Its Host; `plugin` Names the Calling Plugin's Entry.
pub trait PluginFiles: Send + Sync {
    fn list<'a>(&'a self, plugin: &'a str, request: FilesListRequest) -> StorageFuture<'a, Vec<SourceFile>>;
    fn read<'a>(&'a self, plugin: &'a str, path: &'a str, offset: u64, length: u64) -> StorageFuture<'a, Vec<u8>>;
}

/* === Implementations === */

impl Sources {
    pub fn new(storage: StorageManager, credentials: Arc<dyn Credentials>, plugins: Arc<dyn PluginFiles>) -> Self {
        Self {
            storage,
            credentials,
            plugins,
            trust: Trust::default(),
            #[cfg(any(feature = "ftp", feature = "ssh"))]
            idle: Mutex::default(),
        }
    }

    /// OpenSSH `known_hosts` That Authenticates SSH Servers; the Default Is `~/.ssh/known_hosts`.
    pub fn known_hosts(mut self, path: impl Into<PathBuf>) -> Self {
        self.trust.known_hosts = Some(path.into());
        self
    }

    /// PEM Certificate Authorities That Authenticate FTPS Servers; FTPS Refuses Until Set.
    pub fn certificates(mut self, path: impl Into<PathBuf>) -> Self {
        self.trust.certificates = Some(path.into());
        self
    }

    /// The Selected Files in Path Order; With Newest, the Newest of Each Include, Chosen After Excludes.
    pub async fn list(&self, plugin: &str, source: &Source) -> Result<Vec<SourceFile>> {
        let selection = selection(source)?;
        let (mut session, root) = self.open(plugin, source).await?;
        let files = match selection {
            // Plugin Listings Pass Through the Same Selection: a Plugin Never Widens It.
            Some(selection) => selection.choose(session.list(&root, source, &selection).await?),
            None => session.file(&root).await?.into_iter().collect(),
        };
        self.release(plugin, source, session);
        Ok(files)
    }

    /// Up to `length` Bytes From `offset`; Fewer at the End of the File.
    pub async fn read(&self, plugin: &str, source: &Source, file: &SourceFile, offset: u64, length: u64) -> Result<Bytes> {
        selected(source, file)?;
        let (mut session, root) = self.open(plugin, source).await?;
        let data = session.read(&join(&root, &file.path), offset, length).await?;
        self.release(plugin, source, session);
        Ok(data.into())
    }

    /// The Bytes Added Since `cursor`, at Most `limit`, as of `file` From the Caller's Latest Listing; Truncation and
    /// Replacement Restart at Offset 0.
    ///
    /// A Poll Lists, Then Reads Each Listed File: a File Whose Listed Size Is Still the Cursor's Offset Costs No
    /// Connection and No Read, and No File Is Inspected Again. Where the Transport Has No File Identity (FTP, SSH), a
    /// Replacement Shows Once the File's Size Differs From the Cursor's Offset.
    pub async fn read_since(&self, plugin: &str, source: &Source, file: &SourceFile, cursor: Option<&Cursor>, limit: u64) -> Result<Chunk> {
        selected(source, file)?;
        if let Some(cursor) = cursor
            && file.size == cursor.offset
            && (file.identity.is_empty() || agree(&cursor.identity, &file.identity))
        {
            return Ok(Chunk {
                data: Bytes::new(),
                cursor: cursor.clone(),
                change: None,
            });
        }
        let (mut session, root) = self.open(plugin, source).await?;
        let path = join(&root, &file.path);
        let chunk = match session.since(&path, file, cursor, limit).await {
            Ok(chunk) => chunk,
            // Only a Failed Read Asks Whether the File Is Still There.
            Err(error) => match session.file(&path).await {
                Ok(None) => Chunk {
                    data: Bytes::new(),
                    cursor: cursor.cloned().unwrap_or_default(),
                    change: Some(Change::Vanished),
                },
                _ => return Err(error),
            },
        };
        self.release(plugin, source, session);
        Ok(chunk)
    }

    /// Keep a Session That Completed Its Call for the Next Reader of the Same Server; a Failed One Is Dropped.
    fn release(&self, plugin: &str, source: &Source, session: Session<'_>) {
        #[cfg(any(feature = "ftp", feature = "ssh"))]
        {
            let kept = match (session, source.location.as_ref()) {
                #[cfg(feature = "ftp")]
                (Session::Ftp(mut session), Some(Location::Ftp(url))) => {
                    session.finished();
                    (pool_key(plugin, url, source), Kept::Ftp(session))
                }
                #[cfg(feature = "ssh")]
                (Session::Ssh(session), Some(Location::Ssh(location))) => (pool_key(plugin, &location.host, source), Kept::Ssh(session)),
                _ => return,
            };
            if let Ok(mut idle) = self.idle.lock() {
                idle.entry(kept.0).or_default().push(kept.1);
            }
        }
        #[cfg(not(any(feature = "ftp", feature = "ssh")))]
        let _ = (plugin, source, session);
    }

    /// A Kept Session of the Server Under `key`, if One Still Answers.
    #[cfg(any(feature = "ftp", feature = "ssh"))]
    async fn kept(&self, key: &str) -> Option<Kept> {
        loop {
            let mut kept = self.idle.lock().ok().and_then(|mut idle| idle.get_mut(key)?.pop())?;
            let alive = match &mut kept {
                #[cfg(feature = "ftp")]
                Kept::Ftp(session) => session.alive().await,
                #[cfg(feature = "ssh")]
                Kept::Ssh(session) => session.alive(),
            };
            if alive {
                return Some(kept);
            }
        }
    }

    async fn open<'a>(&'a self, plugin: &'a str, source: &'a Source) -> Result<(Session<'a>, String)> {
        let location = source.location.as_ref().ok_or_else(|| refuse("Choose Where the Source Reads: plugin, host, ftp or ssh"))?;
        match location {
            Location::Plugin(root) => Ok((
                Session::Plugin {
                    files: self.plugins.as_ref(),
                    plugin,
                    chunk: self.storage.settings().transfer_chunk_bytes().get() as u64,
                },
                root.clone(),
            )),
            #[cfg(feature = "fs")]
            Location::Host(root) => Ok((Session::Host(&self.storage), root.clone())),
            #[cfg(feature = "ftp")]
            Location::Ftp(url) => {
                if let Some(Kept::Ftp(session)) = self.kept(&pool_key(plugin, url, source)).await {
                    let root = session.root().to_owned();
                    return Ok((Session::Ftp(session), root));
                }
                let (session, root) = ftp::Session::connect(url, self.credential(plugin, source).await?, &self.trust).await?;
                Ok((Session::Ftp(Box::new(session)), root))
            }
            #[cfg(feature = "ssh")]
            Location::Ssh(location) => {
                if let Some(Kept::Ssh(session)) = self.kept(&pool_key(plugin, &location.host, source)).await {
                    return Ok((Session::Ssh(session), location.path.clone()));
                }
                let session = ssh::Session::connect(&location.host, self.credential(plugin, source).await?, &self.trust).await?;
                Ok((Session::Ssh(Box::new(session)), location.path.clone()))
            }
            #[cfg(not(feature = "fs"))]
            Location::Host(_) => Err(unsupported("Host", "fs")),
            #[cfg(not(feature = "ftp"))]
            Location::Ftp(_) => Err(unsupported("FTP", "ftp")),
            #[cfg(not(feature = "ssh"))]
            Location::Ssh(_) => Err(unsupported("SSH", "ssh")),
        }
    }

    #[cfg(any(feature = "ftp", feature = "ssh"))]
    async fn credential(&self, plugin: &str, source: &Source) -> Result<Option<Credential>> {
        if source.secret.is_empty() {
            return Ok(None);
        }
        self.credentials.resolve(plugin, &source.secret).await.map(Some)
    }
}

impl Session<'_> {
    /// The Files Under `root` the Selection Picks, in Any Order and Before Newest.
    async fn list(&mut self, root: &str, source: &Source, selection: &Selection) -> Result<Vec<SourceFile>> {
        Ok(match self {
            Self::Plugin { files, plugin, .. } => {
                let request = FilesListRequest {
                    root: root.into(),
                    include: source.include.clone(),
                    exclude: source.exclude.clone(),
                    newest: source.newest,
                };
                files.list(plugin, request).await?
            }
            Self::Host(storage) => host::list(storage, root, &source.include, selection).await?,
            #[cfg(feature = "ftp")]
            Self::Ftp(session) => remote::select(session.as_mut(), root, selection).await?,
            #[cfg(feature = "ssh")]
            Self::Ssh(session) => remote::select(session.as_mut(), root, selection).await?,
        })
    }

    /// One Regular File's Row, or None When It Is Missing or Not a File.
    async fn file(&mut self, path: &str) -> Result<Option<SourceFile>> {
        match self {
            Self::Plugin { files, plugin, .. } => {
                let request = FilesListRequest { root: path.into(), ..Default::default() };
                Ok(files.list(plugin, request).await?.pop())
            }
            Self::Host(_) => host::file(path).await,
            #[cfg(feature = "ftp")]
            Self::Ftp(session) => remote::file(session.as_mut(), path).await,
            #[cfg(feature = "ssh")]
            Self::Ssh(session) => remote::file(session.as_mut(), path).await,
        }
    }

    /// The One Change Detector: New Bytes Since `cursor` in the Listed `current` File.
    async fn since(&mut self, path: &str, current: &SourceFile, cursor: Option<&Cursor>, limit: u64) -> Result<Chunk> {
        let mut identity = current.identity.clone();
        if identity.is_empty() {
            identity = self.read(path, 0, FINGERPRINT_BYTES.min(current.size)).await?;
        }
        let (offset, change) = match cursor {
            None => (0, None),
            Some(cursor) if !agree(&cursor.identity, &identity) => (0, Some(Change::Replaced)),
            Some(cursor) if current.size < cursor.offset => (0, Some(Change::Truncated)),
            Some(cursor) => (cursor.offset, None),
        };
        let length = (current.size - offset).min(limit);
        let data = if length == 0 { Vec::new() } else { self.read(path, offset, length).await? };
        let cursor = Cursor {
            identity,
            offset: offset + data.len() as u64,
        };
        Ok(Chunk { data: data.into(), cursor, change })
    }

    async fn read(&mut self, path: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
        match self {
            // Plugin Replies Stay Within One Transfer Chunk.
            Self::Plugin { files, plugin, chunk } => {
                let mut data = Vec::new();
                while (data.len() as u64) < length {
                    let remaining = length - data.len() as u64;
                    let bytes = files.read(plugin, path, offset + data.len() as u64, remaining.min(*chunk)).await?;
                    if bytes.is_empty() {
                        break;
                    }
                    data.extend_from_slice(&bytes);
                }
                Ok(data)
            }
            Self::Host(storage) => host::read(storage, path, offset, length).await,
            #[cfg(feature = "ftp")]
            Self::Ftp(session) => session.read(path, offset, length).await,
            #[cfg(feature = "ssh")]
            Self::Ssh(session) => session.read(path, offset, length).await,
        }
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Password(_) => "Password(..)",
            Self::PrivateKey(_) => "PrivateKey(..)",
        })
    }
}

/* === Public Functions === */

/// Follow a Local Path on the Host Transport's Change Detector.
pub(crate) async fn follow_local(
    storage: &StorageManager, path: &str, cursor: Option<&Cursor>, limit: u64,
) -> Result<Option<(Chunk, u64)>> {
    let mut session = Session::Host(storage);
    let Some(current) = session.file(path).await? else { return Ok(None) };
    let chunk = session.since(path, &current, cursor, limit).await?;
    Ok(Some((chunk, current.size)))
}

/* === Private Functions === */

#[cfg(any(feature = "ftp", feature = "ssh"))]
fn pool_key(plugin: &str, url: &str, source: &Source) -> String {
    format!("{plugin}\n{url}\n{}", source.secret)
}

/// Identities Agree When One Is a Prefix of the Other: Fingerprints Grow With Their File.
fn agree(left: &[u8], right: &[u8]) -> bool {
    let shared = left.len().min(right.len());
    left[..shared] == right[..shared]
}

fn join(root: &str, path: &str) -> String {
    if path.is_empty() { root.to_owned() } else { format!("{}/{path}", root.trim_end_matches(['/', '\\'])) }
}

/// The Source's Compiled Selection, Refused Before Any Transport Connects; None When the Root Is One File.
fn selection(source: &Source) -> Result<Option<Selection>> {
    Selection::new(&source.include, &source.exclude, source.newest).map_err(|error| refuse(error.to_string()))
}

/// Refuse a File the Source Does Not Select, So an Excluded File Is Never Read.
fn selected(source: &Source, file: &SourceFile) -> Result<()> {
    let selected = match selection(source)? {
        Some(selection) => selection.selects(&file.path),
        None => file.path.is_empty(),
    };
    if selected { Ok(()) } else { Err(refuse(format!("Read Only Files the Source Lists: It Does Not Select `{}`", file.path))) }
}

fn refuse(action: impl Into<String>) -> Error {
    Error::backend("source", BackendFailure::Permanent, Failure(action.into()))
}

#[cfg(any(feature = "ftp", feature = "ssh"))]
fn unreachable(action: impl Into<String>) -> Error {
    Error::backend("source", BackendFailure::Transient, Failure(action.into()))
}

#[cfg(not(all(feature = "fs", feature = "ftp", feature = "ssh")))]
fn unsupported(kind: &str, feature: &str) -> Error {
    let action = format!("Read {kind} Sources: Build the Host With the `{feature}` Feature");
    Error::backend("source", BackendFailure::Unsupported, Failure(action))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_agree_while_the_file_grows() {
        assert!(agree(b"head", b"head and tail"));
        assert!(agree(b"", b"anything"));
        assert!(!agree(b"head", b"heap and tail"));
        assert_eq!(
            (join("/logs/", "a/b.log"), join("C:\\logs\\", "b.log"), join("/logs", "")),
            ("/logs/a/b.log".into(), "C:\\logs/b.log".into(), "/logs".into())
        );
    }
}
