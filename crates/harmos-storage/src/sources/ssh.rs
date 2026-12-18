/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The SSH Transport: SFTP Over One Authenticated Connection per Call.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

// Third Party Imports
use russh::client::{self, Handle};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, FileType, StatusCode};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

// Local Imports
use super::remote::{Entry, Kind, Remote};
use super::{Credential, Trust, refuse, unreachable};
use crate::Result;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Session {
    sftp: SftpSession,
    connection: Handle<Verifier>,
    server: String,
}

/// Accepts Only Server Keys Recorded in `known_hosts`.
struct Verifier {
    host: String,
    port: u16,
    known_hosts: Option<PathBuf>,
    refusal: Arc<Mutex<Option<String>>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Session {
    pub(super) async fn connect(address: &str, credential: Option<Credential>, trust: &Trust) -> Result<Self> {
        let (user, host, port) = parse(address)?;
        let server = format!("{host}:{port}");
        let refusal = Arc::new(Mutex::new(None));
        let verifier = Verifier {
            host: host.clone(),
            port,
            known_hosts: trust.known_hosts.clone(),
            refusal: refusal.clone(),
        };
        let config = Arc::new(client::Config::default());
        let connected = client::connect(config, (host.as_str(), port), verifier).await;
        let mut connection = connected.map_err(|error| match refusal.lock().expect("host key refusal lock is healthy").take() {
            Some(refusal) => refuse(refusal),
            None => unreachable(format!("Connect SSH Server {server}: {error}; Check the Address and That the Server Runs")),
        })?;
        let authenticated = match credential {
            None => connection.authenticate_none(user.as_str()).await,
            Some(Credential::Password(password)) => connection.authenticate_password(user.as_str(), password).await,
            Some(Credential::PrivateKey(text)) => {
                let key = russh::keys::decode_secret_key(&text, None).map_err(|error| {
                    refuse(format!("Read the SSH Private Key for {server}: {error}; Store an Unencrypted Ed25519 or ECDSA OpenSSH Key"))
                })?;
                let hash = connection.best_supported_rsa_hash().await.ok().flatten().flatten();
                connection.authenticate_publickey(user.as_str(), PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await
            }
        };
        let authenticated = authenticated.map_err(|error| unreachable(format!("Log In to SSH Server {server}: {error}")))?;
        if !authenticated.success() {
            return Err(refuse(format!("Log In to SSH Server {server} as {user}: Check the User and Its Secret")));
        }
        let failed = |error: russh::Error| unreachable(format!("Open SFTP on SSH Server {server}: {error}"));
        let channel = connection.channel_open_session().await.map_err(failed)?;
        channel.request_subsystem(true, "sftp").await.map_err(failed)?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|error| unreachable(format!("Open SFTP on SSH Server {server}: {error}; Enable Its SFTP Subsystem")))?;
        Ok(Self { sftp, connection, server })
    }

    /// Whether a Kept Session's Connection Is Still Open; a Closed One Is Discarded.
    pub(super) fn alive(&self) -> bool {
        !self.connection.is_closed()
    }

    pub(super) async fn read(&mut self, path: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
        let mut file = self.sftp.open(path).await.map_err(|error| self.failed("Read", path, error))?;
        file.seek(std::io::SeekFrom::Start(offset)).await.map_err(|error| self.failed("Read", path, error.into()))?;
        let mut data = Vec::new();
        (&mut file).take(length).read_to_end(&mut data).await.map_err(|error| self.failed("Read", path, error.into()))?;
        Ok(data)
    }

    fn failed(&self, step: &str, path: &str, error: SftpError) -> crate::Error {
        unreachable(format!("{step} {path} on SSH Server {}: {error}", self.server))
    }
}

impl Remote for Session {
    async fn entries(&mut self, directory: &str) -> Result<Option<Vec<Entry>>> {
        let entries = match self.sftp.read_dir(directory).await {
            Ok(entries) => entries,
            Err(error) if missing(&error) => return Ok(None),
            Err(error) => return Err(self.failed("List", directory, error)),
        };
        let entries = entries.map(|entry| self::entry(entry.file_name(), &entry.metadata()));
        Ok(Some(entries.collect()))
    }

    async fn stat(&mut self, path: &str) -> Result<Option<Entry>> {
        match self.sftp.symlink_metadata(path).await {
            Ok(attributes) => Ok(Some(entry(String::new(), &attributes))),
            Err(error) if missing(&error) => Ok(None),
            Err(error) => Err(self.failed("Inspect", path, error)),
        }
    }
}

impl client::Handler for Verifier {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            *self.refusal.lock().expect("host key refusal lock is healthy") =
                Some(format!("Trust SSH Server {}: Record Its Plain Host Key in known_hosts; Certificates Are Not Trusted", self.host));
            return Ok(false);
        };
        let checked = match &self.known_hosts {
            Some(path) => russh::keys::check_known_hosts_path(&self.host, self.port, key, path),
            None => russh::keys::check_known_hosts(&self.host, self.port, key),
        };
        let refusal = match checked {
            Ok(true) => return Ok(true),
            Ok(false) => format!(
                "Trust SSH Server {}:{}: Add Its Host Key to known_hosts, for Example With ssh-keyscan -p {} {}",
                self.host, self.port, self.port, self.host
            ),
            Err(error) => format!("Trust SSH Server {}:{}: {error}; Verify the Server Before Updating known_hosts", self.host, self.port),
        };
        *self.refusal.lock().expect("host key refusal lock is healthy") = Some(refusal);
        Ok(false)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn entry(name: String, attributes: &FileAttributes) -> Entry {
    let kind = match attributes.file_type() {
        FileType::File => Kind::File,
        FileType::Dir => Kind::Directory,
        FileType::Symlink | FileType::Other => Kind::Other,
    };
    Entry {
        name,
        kind,
        size: attributes.len(),
        modified: attributes.modified().ok(),
    }
}

fn missing(error: &SftpError) -> bool {
    matches!(error, SftpError::Status(status) if status.status_code == StatusCode::NoSuchFile)
}

/// `user@host` or `user@host:port`; the Port Defaults to 22.
fn parse(address: &str) -> Result<(String, String, u16)> {
    let invalid = || refuse(format!("Correct SSH Source `{address}`: Use user@host or user@host:port"));
    let (user, address) = address.rsplit_once('@').ok_or_else(invalid)?;
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(':') && !port.contains(']') => (host, port.parse().map_err(|_| invalid())?),
        _ => (address, 22),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if user.is_empty() || host.is_empty() {
        return Err(invalid());
    }
    Ok((user.to_owned(), host.to_owned(), port))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_name_the_user_and_server() {
        assert_eq!(parse("reader@lab:2222").unwrap(), ("reader".into(), "lab".into(), 2222));
        assert_eq!(parse("reader@[::1]").unwrap(), ("reader".into(), "::1".into(), 22));
        assert!(parse("lab:22").is_err() && parse("reader@lab:ssh").is_err());
    }
}
