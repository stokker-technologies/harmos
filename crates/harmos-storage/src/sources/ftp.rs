/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The FTP Transport: One Logged-In Control Connection per Call, FTPS Through rustls.
//
// Listings Use MLSD and MLST; a Server Without Them Is Listed With LIST, Whose Lines Are Parsed as POSIX or DOS.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

// Third Party Imports
use suppaftp::list::{File, ListParser};
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::tokio_rustls::{TlsConnector, rustls};
use suppaftp::types::FileType;
use suppaftp::{FtpError, Status};
use tokio::io::AsyncReadExt;

// Local Imports
use super::remote::{Entry, Kind, Remote};
use super::{Credential, Trust, refuse, unreachable};
use crate::Result;

/* === Constants === */

/// The Longest One FTP Step May Take; a Stalled Server Then Fails the Call Instead of Holding Its Caller.
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// A Session Used This Recently Is Reused Without Asking the Server Whether It Is Still Open.
const FRESH: Duration = Duration::from_secs(5);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A Partial Read Drops the Control Connection Instead of Racing ABOR Replies; the Next Command Logs In Again.
pub(super) struct Session {
    stream: Option<AsyncRustlsFtpStream>,
    location: Location,
    password: String,
    trust: Trust,
    server: String,
    /// The Server Refused MLSD or MLST, So This Session Lists With LIST.
    legacy: bool,
    /// When the Session Last Finished a Call; One Kept Briefly Is Reused Without a NOOP.
    used: Instant,
}

struct Location {
    secure: bool,
    user: String,
    host: String,
    port: u16,
    root: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Session {
    pub(super) async fn connect(url: &str, credential: Option<Credential>, trust: &Trust) -> Result<(Self, String)> {
        let location = parse(url)?;
        let server = format!("{}:{}", location.host, location.port);
        let password = match credential {
            None => String::new(),
            Some(Credential::Password(password)) => password,
            Some(Credential::PrivateKey(_)) => {
                return Err(refuse(format!("Log In to FTP Server {server}: Give the Source a Password Secret")));
            }
        };
        let root = location.root.clone();
        let mut session = Self {
            stream: None,
            location,
            password,
            trust: trust.clone(),
            server,
            legacy: false,
            used: Instant::now(),
        };
        session.stream().await?;
        Ok((session, root))
    }

    pub(super) async fn read(&mut self, path: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
        let offset = usize::try_from(offset).map_err(|_| refuse("Read FTP Source: Choose an Offset This Host Can Address"))?;
        let stream = self.stream().await?;
        let started = bounded(async {
            stream.resume_transfer(offset).await?;
            stream.retr_as_stream(path).await
        })
        .await;
        let mut transfer = match started {
            Ok(transfer) => transfer,
            Err(error) => return Err(self.failed("Read", path, error)),
        };
        // One Byte Past the Range Tells Whether the File Continues.
        let mut data = Vec::new();
        let read = bounded(async {
            (&mut transfer).take(length.saturating_add(1)).read_to_end(&mut data).await.map_err(FtpError::ConnectionError)
        });
        if let Err(error) = read.await {
            return Err(self.failed("Read", path, error));
        }
        if data.len() as u64 > length {
            data.truncate(length as usize);
            // Closing the Data Connection Early Ends the Transfer; Its Reply (226, or 426 for the Unread Rest)
            // Keeps the Control Connection in Step, So the Logged-In Session Serves the Next Read.
            match bounded(transfer.finish()).await {
                Ok(()) | Err(FtpError::UnexpectedResponse(_)) => {}
                Err(_) => self.stream = None,
            }
            return Ok(data);
        }
        let finished = bounded(transfer.finish()).await;
        finished.map_err(|error| self.failed("Read", path, error))?;
        Ok(data)
    }

    /// The Directory the URL Names, Which Every Path of This Session Is Under.
    pub(super) fn root(&self) -> &str {
        &self.location.root
    }

    /// Whether a Kept Session Still Answers; One Idle Past FRESH Is Checked With NOOP, and One the Server Closed Is Discarded.
    pub(super) async fn alive(&mut self) -> bool {
        let Some(stream) = self.stream.as_mut() else { return false };
        self.used.elapsed() < FRESH || bounded(stream.noop()).await.is_ok()
    }

    /// Mark a Finished Call, So the Next Reader Within FRESH Skips the NOOP.
    pub(super) fn finished(&mut self) {
        self.used = Instant::now();
    }

    async fn stream(&mut self) -> Result<&mut AsyncRustlsFtpStream> {
        if self.stream.is_none() {
            let Location { secure, user, host, port, .. } = &self.location;
            let failed = |step: &str, error: FtpError| {
                unreachable(format!("{step} FTP Server {}: {error}; Check the URL and That the Server Runs", self.server))
            };
            let mut stream =
                bounded(AsyncRustlsFtpStream::connect((host.as_str(), *port))).await.map_err(|error| failed("Connect", error))?;
            if *secure {
                stream = bounded(stream.into_secure(connector(&self.trust)?, host)).await.map_err(|error| failed("Secure", error))?;
            }
            bounded(stream.login(user.as_str(), self.password.as_str())).await.map_err(|error| failed("Log In to", error))?;
            bounded(stream.transfer_type(FileType::Binary)).await.map_err(|error| failed("Select Binary Transfers on", error))?;
            self.stream = Some(stream);
        }
        Ok(self.stream.as_mut().expect("FTP session holds a logged-in stream"))
    }

    fn failed(&self, step: &str, path: &str, error: FtpError) -> crate::Error {
        unreachable(format!("{step} {path} on FTP Server {}: {error}", self.server))
    }
}

impl Remote for Session {
    async fn entries(&mut self, directory: &str) -> Result<Option<Vec<Entry>>> {
        if !self.legacy {
            match bounded(self.stream().await?.mlsd(Some(directory))).await {
                Ok(lines) => return Ok(Some(machine(&lines))),
                Err(error) if missing(&error) => return Ok(None),
                Err(error) if unsupported(&error) => self.legacy = true,
                Err(error) => return Err(self.failed("List", directory, error)),
            }
        }
        match bounded(self.stream().await?.list(Some(directory))).await {
            Ok(lines) => Ok(Some(listed(&lines))),
            Err(error) if missing(&error) => Ok(None),
            Err(error) => Err(self.failed("List", directory, error)),
        }
    }

    async fn stat(&mut self, path: &str) -> Result<Option<Entry>> {
        if !self.legacy {
            match bounded(self.stream().await?.mlst(Some(path))).await {
                Ok(line) => {
                    let file = ListParser::parse_mlst(&line)
                        .map_err(|error| refuse(format!("Inspect {path} on FTP Server {}: {error}", self.server)))?;
                    return Ok(Some(entry(&file)));
                }
                Err(error) if missing(&error) => return Ok(None),
                Err(error) if unsupported(&error) => self.legacy = true,
                Err(error) => return Err(self.failed("Inspect", path, error)),
            }
        }
        // Without MLST, a Path's Entry Is Its Line in the Parent's Listing.
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = if parent.is_empty() && path.starts_with('/') { "/" } else { parent };
        let entries = self.entries(parent).await?;
        Ok(entries.and_then(|entries| entries.into_iter().find(|entry| entry.name == name)))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn entry(file: &File) -> Entry {
    let kind = if file.is_symlink() {
        Kind::Other
    } else if file.is_directory() {
        Kind::Directory
    } else if file.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    Entry {
        name: file.name().to_owned(),
        kind,
        size: file.size() as u64,
        modified: Some(file.modified()),
    }
}

/// MLSD Lines, Without the Listed Directory, Its Parent and Entries Lacking Standard Facts.
fn machine(lines: &[String]) -> Vec<Entry> {
    let listed = |line: &&String| {
        let facts = line.split_once("; ").map_or(line.as_str(), |(facts, _)| facts).to_ascii_lowercase();
        !facts.split(';').any(|fact| matches!(fact, "type=cdir" | "type=pdir"))
    };
    let files = lines.iter().filter(listed).filter_map(|line| ListParser::parse_mlsd(line).ok());
    children(files)
}

/// LIST Lines in POSIX or DOS Form; a Summary Line Such as `total 8` Parses as Neither.
fn listed(lines: &[String]) -> Vec<Entry> {
    children(lines.iter().filter_map(|line| ListParser::parse_posix(line).or_else(|_| ListParser::parse_dos(line)).ok()))
}

fn children(files: impl Iterator<Item = File>) -> Vec<Entry> {
    files.filter(|file| !matches!(file.name(), "." | "..") && !file.name().contains('/')).map(|file| entry(&file)).collect()
}

fn missing(error: &FtpError) -> bool {
    matches!(error, FtpError::UnexpectedResponse(response) if response.status == Status::FileUnavailable)
}

/// The Server Does Not Know the Command, as Servers Without MLSD and MLST Answer.
fn unsupported(error: &FtpError) -> bool {
    matches!(
        error,
        FtpError::UnexpectedResponse(response)
            if matches!(response.status, Status::BadCommand | Status::NotImplemented | Status::NotImplementedParameter)
    )
}

/// Fails a Step the Server Did Not Finish Within `STEP_TIMEOUT`.
async fn bounded<T>(step: impl Future<Output = std::result::Result<T, FtpError>>) -> std::result::Result<T, FtpError> {
    tokio::time::timeout(STEP_TIMEOUT, step).await.unwrap_or_else(|_| {
        Err(FtpError::ConnectionError(io::Error::new(io::ErrorKind::TimedOut, format!("no answer within {STEP_TIMEOUT:?}"))))
    })
}

/// FTPS Trusts Only the Certificate Authorities the Product Supplies.
fn connector(trust: &Trust) -> Result<AsyncRustlsConnector> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};

    let path = trust
        .certificates
        .as_ref()
        .ok_or_else(|| refuse("Trust FTPS Servers: Give Sources Their PEM Certificate Authorities (Sources::certificates)"))?;
    let mut roots = rustls::RootCertStore::empty();
    for certificate in
        CertificateDer::pem_file_iter(path).map_err(|error| refuse(format!("Read FTPS Certificates {}: {error}", path.display())))?
    {
        let certificate = certificate.map_err(|error| refuse(format!("Read FTPS Certificates {}: {error}", path.display())))?;
        roots.add(certificate).map_err(|error| refuse(format!("Trust FTPS Certificate From {}: {error}", path.display())))?;
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| refuse(format!("Configure FTPS: {error}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(AsyncRustlsConnector::from(TlsConnector::from(Arc::new(config))))
}

/// `ftp://user@host:port/path` or `ftps://`; the User Defaults to `anonymous`.
fn parse(url: &str) -> Result<Location> {
    let invalid = || refuse(format!("Correct FTP Source `{url}`: Use ftp://user@host:port/path or ftps://"));
    let (secure, rest) = match url.split_once("://") {
        Some(("ftp", rest)) => (false, rest),
        Some(("ftps", rest)) => (true, rest),
        _ => return Err(invalid()),
    };
    let (authority, path) = rest.find('/').map_or((rest, "/"), |slash| rest.split_at(slash));
    let (user, address) = authority.rsplit_once('@').map_or(("anonymous", authority), |(user, address)| (user, address));
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(':') && !port.contains(']') => (host, port.parse().map_err(|_| invalid())?),
        _ => (address, 21),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || user.is_empty() {
        return Err(invalid());
    }
    Ok(Location {
        secure,
        user: decode(user).ok_or_else(invalid)?,
        host: host.to_owned(),
        port,
        root: decode(path).ok_or_else(invalid)?,
    })
}

fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let digits = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_name_the_user_server_and_root() {
        let location = parse("ftps://lab%40site@[::1]:2121/var/log%20files").unwrap();
        assert_eq!(
            (location.secure, location.user.as_str(), location.host.as_str(), location.port, location.root.as_str()),
            (true, "lab@site", "::1", 2121, "/var/log files")
        );
        let location = parse("ftp://server").unwrap();
        assert_eq!((location.user.as_str(), location.port, location.root.as_str()), ("anonymous", 21, "/"));
        assert!(parse("sftp://server/").is_err() && parse("ftp://server:port/").is_err());
    }
}
