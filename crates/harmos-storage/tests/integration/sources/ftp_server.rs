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

// Third Party Imports
use libunftp::ServerBuilder;
use tokio::net::TcpListener;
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
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let root = root.to_owned();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let root = root.clone();
            let server = ServerBuilder::new(Box::new(move || Filesystem::new(root.clone()).unwrap())).passive_ports(0..=0).build().unwrap();
            tokio::spawn(server.service(stream));
        }
    });
    address
}

/* === Private Functions === */

/* === Tests === */
