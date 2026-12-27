/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Listener Close Ends Host-Held Calls

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

// Third Party Imports
use tokio::sync::Notify;
use tonic::Code;

// Local Imports
use super::support;
use harmos::sdk::plugin::{Context, Plugin, Producer, Publisher, Stream};
use harmos_protocol::plugin::instance_client::InstanceClient;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos::sdk::Message)]
#[harmos(package = "listener", file = "listener.proto")]
struct Reading {
    value: u64,
}

struct Released(Arc<AtomicBool>);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Drop for Released {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[tokio::test]
async fn close_ends_host_held_samples() {
    // A Device Produces Until Its Call Ends, and the Host Never Ends That Call.
    let producing = Arc::new(Notify::new());
    let released = Arc::new(AtomicBool::new(false));
    let hooked = Arc::new(AtomicBool::new(false));
    let device = Stream {
        producer: Some(Producer::new({
            let producing = producing.clone();
            let released = released.clone();
            async move |context: &Context, _: Publisher<Reading>| {
                let _released = Released(released.clone());
                producing.notify_one();
                context.cancelled().await;
                Ok(())
            }
        })),
        ..Stream::<Reading>::new("listener.device")
    };
    let mut listener = Plugin {
        on_stop: vec![Box::new({
            let released = released.clone();
            let hooked = hooked.clone();
            move || {
                hooked.store(!released.load(Ordering::SeqCst), Ordering::SeqCst);
                Ok(())
            }
        })],
        ..Plugin::new("listener", "1.0.0", |ctx| ctx.register(device)).unwrap()
    }
    .start("127.0.0.1:0")
    .await
    .unwrap();
    let mut client = InstanceClient::connect(format!("http://{}", listener.address())).await.unwrap();
    let (_demand, mut samples) = support::publish(&mut client, "listener.device").await.unwrap();
    producing.notified().await;

    // Close Runs Stop Hooks While the Call Is Live, Then Ends It Without Waiting for the Host.
    listener.close().await.unwrap();
    assert!(hooked.load(Ordering::SeqCst));
    assert!(released.load(Ordering::SeqCst));
    assert_eq!(samples.message().await.unwrap_err().code(), Code::Unavailable);
}
