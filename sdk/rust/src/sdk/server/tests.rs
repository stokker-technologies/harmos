/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Owned Plugin Listener Contracts

/* === Modules === */

mod collections;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    future,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

// Third Party Imports
use futures_util::stream;
use tokio::sync::Notify;
use tonic::Code;

// Local Imports
use crate::sdk::{
    Message, Visibility,
    plugin::{Context, Operation, Plugin},
};
use harmos_protocol::plugin::{
    InstanceGetRequest, InstanceInvokeRequest, InstanceStopRequest, instance_client::InstanceClient, instance_invoke_request,
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Message)]
struct Echo {
    value: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[tokio::test]
async fn addressable_listener_waits_for_clean_stop() {
    let mut listener = Plugin::new("example", "1.0.0", |_| Ok(())).unwrap().start("127.0.0.1:0").await.unwrap();
    let mut client = InstanceClient::connect(format!("http://{}", listener.address())).await.unwrap();
    client.stop(InstanceStopRequest { reason: "Story Stop".into() }).await.unwrap();
    listener.wait().await.unwrap();
}

#[tokio::test]
async fn owned_listener_ends_accepted_calls_and_restarts() {
    // Hold an Accepted Invocation Open Without Depending on Scheduler Timing.
    let entered = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicUsize::new(0));
    let operation = Operation::new("example.echo", Visibility::Public, {
        let entered = entered.clone();
        async move |_: &Context, request: Echo| {
            // An Author's Future May Be Local Even When the Caller Uses No LocalSet.
            let local = Rc::new(request);
            entered.notify_one();
            future::pending::<()>().await;
            Ok((*local).clone())
        }
    });
    let plugin = Plugin {
        on_stop: vec![Box::new({
            let stopped = stopped.clone();
            move || {
                stopped.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })],
        ..Plugin::new("example", "1.0.0", |catalog| catalog.register(operation)).unwrap()
    };

    // Bind Port Zero and Invoke Through the Returned Concrete Address.
    let mut listener = plugin.start("127.0.0.1:0").await.unwrap();
    let address = listener.address();
    assert_ne!(address.port(), 0);
    let url = format!("http://{address}");
    let mut client = InstanceClient::connect(url.clone()).await.unwrap();
    let request = Echo { value: "hello".into() };
    let opening = InstanceInvokeRequest {
        frame: Some(instance_invoke_request::Frame::Request(harmos_protocol::plugin::Request {
            operation: "example.echo".into(),
            invocation: "invocation".into(),
            attempt: 1,
            payload: prost::Message::encode_to_vec(&request),
            ..Default::default()
        })),
    };
    let mut reply = client.invoke(stream::iter([opening])).await.unwrap().into_inner();
    entered.notified().await;

    // Close Runs Stop Hooks, Then Ends the Accepted Invocation Without Waiting for Its Handler.
    listener.close().await.unwrap();
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
    assert_eq!(reply.message().await.unwrap_err().code(), Code::Unavailable);

    // Closed Transports Refuse Calls, Repeated Close Does Nothing, and the Process Can Rebind.
    listener.close().await.unwrap();
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
    assert_eq!(client.get(InstanceGetRequest { revision: 1, ..Default::default() }).await.unwrap_err().code(), Code::Unavailable);
    assert!(InstanceClient::connect(url).await.is_err());
    let mut second = Plugin::new("second", "1.0.0", |_| Ok(())).unwrap().start(address.to_string()).await.unwrap();
    let mut client = InstanceClient::connect(format!("http://{}", second.address())).await.unwrap();
    assert_eq!(client.get(InstanceGetRequest { revision: 1, ..Default::default() }).await.unwrap().into_inner().id, "second");
    second.close().await.unwrap();
}

#[tokio::test]
async fn remote_stop_and_close_run_cleanup_once() {
    let stopped = Arc::new(AtomicUsize::new(0));
    let mut listener = Plugin {
        on_stop: vec![Box::new({
            let stopped = stopped.clone();
            move || {
                stopped.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })],
        remote: true,
        ..Plugin::new("remote", "1.0.0", |_| Ok(())).unwrap()
    }
    .start("127.0.0.1:0")
    .await
    .unwrap();
    let mut client = InstanceClient::connect(format!("http://{}", listener.address())).await.unwrap();
    client.stop(InstanceStopRequest::default()).await.unwrap();
    client.stop(InstanceStopRequest::default()).await.unwrap();
    assert!(client.get(InstanceGetRequest { revision: 1, ..Default::default() }).await.is_ok());
    listener.close().await.unwrap();
    listener.close().await.unwrap();
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cleanup_failure_still_releases_the_listener() {
    let stopped = Arc::new(AtomicUsize::new(0));
    let mut listener = Plugin {
        on_stop: vec![Box::new({
            let stopped = stopped.clone();
            move || {
                stopped.fetch_add(1, Ordering::SeqCst);
                Err(crate::sdk::Error::Invalid("Stop Plugin: Release the Device".into()))
            }
        })],
        ..Plugin::new("failure", "1.0.0", |_| Ok(())).unwrap()
    }
    .start("127.0.0.1:0")
    .await
    .unwrap();
    let address = listener.address();
    assert!(listener.close().await.is_err());
    listener.close().await.unwrap();
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
    let mut second = Plugin::new("second", "1.0.0", |_| Ok(())).unwrap().start(address.to_string()).await.unwrap();
    second.close().await.unwrap();
}
