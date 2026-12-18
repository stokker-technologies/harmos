/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// An In-Process FTP Server on Ephemeral Ports.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

// Third Party Imports
use libunftp::ServerBuilder;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use unftp_sbe_fs::Filesystem;

// Local Imports

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// Serve `root` to Anonymous Logins; Control and Data Ports Are Bound to Port 0.
pub(super) async fn start(root: &Path) -> SocketAddr {
    start_counted(root).await.0
}

/// Serve `root` Like `start`, Counting the Control Connections Clients Open.
pub(super) async fn start_counted(root: &Path) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let root = root.to_owned();
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = connections.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let root = root.clone();
            let server = ServerBuilder::new(Box::new(move || Filesystem::new(root.clone()).unwrap())).passive_ports(0..=0).build().unwrap();
            tokio::spawn(async move { server.service(stream).await });
        }
    });
    (address, connections)
}

/// Serve `root` Like `start`, Answering MLSD and MLST as a Server Without Them Does: `500 Unknown command.`
pub(super) async fn start_without_machine_listings(root: &Path) -> SocketAddr {
    let server = start(root).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(relay(client, TcpStream::connect(server).await.unwrap()));
        }
    });
    address
}

/* === Private Functions === */

// Replies Pass Through; the Client Waits for Each Reply, So a Refusal Written Here Stays in Order.
async fn relay(client: TcpStream, server: TcpStream) {
    let (client_read, client_write) = client.into_split();
    let (mut server_read, mut server_write) = server.into_split();
    let client_write = std::sync::Arc::new(tokio::sync::Mutex::new(client_write));
    let replies = client_write.clone();
    tokio::spawn(async move {
        let mut buffer = [0_u8; 4096];
        loop {
            let read = tokio::io::AsyncReadExt::read(&mut server_read, &mut buffer).await.unwrap_or(0);
            if read == 0 || replies.lock().await.write_all(&buffer[..read]).await.is_err() {
                return;
            }
        }
    });
    let mut commands = BufReader::new(client_read);
    let mut line = String::new();
    while commands.read_line(&mut line).await.unwrap_or(0) > 0 {
        let verb = line.split_whitespace().next().unwrap_or_default().to_ascii_uppercase();
        let sent = if matches!(verb.as_str(), "MLSD" | "MLST") {
            client_write.lock().await.write_all(b"500 Unknown command.\r\n").await
        } else {
            server_write.write_all(line.as_bytes()).await
        };
        if sent.is_err() {
            return;
        }
        line.clear();
    }
}

/* === Tests === */
