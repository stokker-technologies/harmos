/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Managed SDK Plugin Lifecycle

/* === Imports === */

// Standard Library Imports
use std::{fs, time::Duration};

// Third Party Imports

// Local Imports
use super::manager::support::Process;
use super::support;
use harmos_runtime::plugin::grpc::{Error, Managed, Placement, StartupOutput};

/* === Tests === */

#[tokio::test]
async fn managed_sdk_plugin_is_described_and_stopped_with_its_host() {
    // Launch The Host And Managed SDK Plugin
    let runtime = support::runtime(None).await;
    let evidence = tempfile::tempdir().unwrap();
    let cleaned = evidence.path().join("cleanup");
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-sdk-host-fixture"),
        directory: None,
        arguments: vec![cleaned.clone().into_os_string()],
        environment: Default::default(),
    });
    let attached = runtime.attach_grpc(placement, support::settings()).await.unwrap();

    // Inspect The Connection's Identity And Executable Evidence
    let activation = attached.activation().unwrap();
    assert_eq!(activation.description.id, "placement");
    assert!(activation.description.started_at.is_some());
    assert!(activation.executable_digest.is_some());
    assert_eq!(activation.get().await.unwrap(), activation.description);
    let process = Process::observe(activation.process_id.unwrap()).await;

    // Host Shutdown Runs Stop Hooks And Reaps The Process
    runtime.stop().await.unwrap();
    attached.stop("Already Stopped").await.unwrap();
    process.assert_exited().await;
    assert_eq!(fs::read(cleaned).unwrap(), b"stopped");
    assert!(!activation.is_connected());
    assert!(activation.get().await.is_err());
}

#[tokio::test]
async fn a_stopping_host_refuses_to_start_a_plugin() {
    // The Host Has Begun Shutting Down Before Anyone Attaches.
    let runtime = support::runtime(None).await;
    runtime.stop().await.unwrap();

    // Attaching Refuses With an Action Instead of Spawning a Process the Host Would Have to Reap.
    let placement = Placement::Managed(Managed {
        executable: support::binary("harmos-sdk-host-fixture"),
        directory: None,
        arguments: vec![tempfile::tempdir().unwrap().path().join("cleanup").into_os_string()],
        environment: Default::default(),
    });
    let refused = runtime.attach_grpc(placement, support::settings()).await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "Refuse to Start a Plugin on a Stopping Host: {:?}", refused.err());
}

#[tokio::test]
async fn a_plugin_started_without_a_manager_is_stopped_and_reaped_on_close() {
    // A Tool Starts One Plugin Outside Any Manager and Reaches It at Its Announced Endpoint.
    let evidence = tempfile::tempdir().unwrap();
    let cleaned = evidence.path().join("cleanup");
    let managed = Managed {
        executable: support::binary("harmos-sdk-host-fixture"),
        directory: None,
        arguments: vec![cleaned.clone().into_os_string()],
        environment: Default::default(),
    };
    let grace = Duration::from_secs(10);
    let started = managed.start("standalone", StartupOutput::default(), Duration::from_secs(60), grace).await.unwrap();
    assert!(started.endpoint().starts_with("http://"));
    let process = Process::observe(started.id().unwrap()).await;

    // Close Sends Stop, So the Plugin's Stop Hooks Run Before Its Process Is Reaped.
    started.close(grace, grace).await.unwrap();
    process.assert_exited().await;
    assert_eq!(fs::read(cleaned).unwrap(), b"stopped");
}
