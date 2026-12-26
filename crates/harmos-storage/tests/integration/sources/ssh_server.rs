/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// An In-Process SSH Server Serving SFTP From a Directory.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Third Party Imports
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{Auth, ChannelOpenHandle, Config, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode};
use tokio::net::TcpListener;

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Server {
    pub(super) address: SocketAddr,
    pub(super) known_hosts: PathBuf,
}

/// Accepts `reader` With Password `secret` and Serves the `sftp` Subsystem.
struct Connection {
    root: PathBuf,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

/// Read-Only SFTP Over `root`; Remote `/a/b` Is `root/a/b`.
struct Files {
    root: PathBuf,
    handles: HashMap<Vec<u8>, Opened>,
    next: u32,
}

/* === Enums === */

enum Opened {
    File(fs::File),
    Directory(Option<Vec<File>>),
}

/* === Traits === */

/* === Implementations === */

impl russh::server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if (user, password) == ("reader", "secret") { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, name: &str, session: &mut Session) -> Result<(), Self::Error> {
        match (name, self.channels.remove(&id)) {
            ("sftp", Some(channel)) => {
                session.channel_success(id)?;
                let files = Files {
                    root: self.root.clone(),
                    handles: HashMap::new(),
                    next: 0,
                };
                russh_sftp::server::run(channel.into_stream(), files).await;
            }
            _ => session.channel_failure(id)?,
        }
        Ok(())
    }
}

impl Files {
    fn local(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    fn insert(&mut self, opened: Opened) -> SftpHandle {
        self.next += 1;
        let handle = self.next.to_string().into_bytes();
        self.handles.insert(handle.clone(), opened);
        handle.into()
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn open(&mut self, id: u32, filename: SftpString, _: OpenFlags, _: FileAttributes) -> Result<Handle, Self::Error> {
        let file = fs::File::open(self.local(&filename)).map_err(status)?;
        Ok(Handle {
            id,
            handle: self.insert(Opened::File(file)),
        })
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
        let Some(Opened::File(file)) = self.handles.get_mut(handle.as_bytes()) else { return Err(StatusCode::Failure) };
        file.seek(SeekFrom::Start(offset)).map_err(status)?;
        let mut data = vec![0; len as usize];
        let read = file.read(&mut data).map_err(status)?;
        if read == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(read);
        Ok(Data { id, data })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        self.handles.remove(handle.as_bytes());
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        let mut files = Vec::new();
        for entry in fs::read_dir(self.local(&path)).map_err(status)? {
            let entry = entry.map_err(status)?;
            let metadata = fs::symlink_metadata(entry.path()).map_err(status)?;
            files.push(File::new(entry.file_name().to_string_lossy().into_owned(), FileAttributes::from(&metadata)));
        }
        Ok(Handle {
            id,
            handle: self.insert(Opened::Directory(Some(files))),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        match self.handles.get_mut(handle.as_bytes()) {
            Some(Opened::Directory(files)) => files.take().map(|files| Name { id, files }).ok_or(StatusCode::Eof),
            _ => Err(StatusCode::Failure),
        }
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let metadata = fs::symlink_metadata(self.local(&path)).map_err(status)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes::from(&metadata),
        })
    }
}

/* === Public Functions === */

/// Serve `root` on Port 0 and Record the Server Key in `root/known_hosts`.
pub(super) async fn start(root: &Path) -> Server {
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&[7; 32]));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let known_hosts = root.join("known_hosts");
    fs::write(&known_hosts, format!("[127.0.0.1]:{} {}\n", address.port(), key.public_key().to_openssh().unwrap())).unwrap();
    let config = Arc::new(Config { keys: vec![key], ..Default::default() });
    let root = root.to_owned();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let connection = Connection {
                root: root.clone(),
                channels: HashMap::new(),
            };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = russh::server::run_stream(config, stream, connection).await {
                    let _ = session.await;
                }
            });
        }
    });
    Server { address, known_hosts }
}

/* === Private Functions === */

fn status(error: io::Error) -> StatusCode {
    if error.kind() == io::ErrorKind::NotFound { StatusCode::NoSuchFile } else { StatusCode::Failure }
}

/* === Tests === */
