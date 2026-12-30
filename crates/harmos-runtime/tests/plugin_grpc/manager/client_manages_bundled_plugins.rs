/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A Client Installs and Supervises a Bundled Plugin

/* === Imports === */

// Standard Library Imports
use std::{env, fs};

// Third Party Imports
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

// Local Imports
use super::support::{self, Backends, Host};
use crate::plugin_grpc;
use harmos_packaging::bundle::{self, Executable, Facility, Identity, Source};
use harmos_protocol::host::PluginEntry;
use harmos_protocol::host::PluginState;
use harmos_protocol::host::PluginsDeleteRequest;
use harmos_protocol::host::PluginsRestartRequest;
use harmos_protocol::host::PluginsWatchRequest;
use harmos_protocol::host::{PluginValue, PluginsSetRequest};
use harmos_runtime::plugin::manager::{Install, InstallSource};

/* === Tests === */

#[tokio::test]
async fn managed_bundle_version_survives_activation_replacement_and_reinstall() {
    // Read the Executable Once for Both Launch Modes
    let bytes = fs::read(plugin_grpc::support::binary("harmos-bundle-version-fixture")).unwrap();
    for command in [false, true] {
        // Build Two Bundles Shared by the Enabled and Disabled Entries
        let root = tempfile::tempdir().unwrap();
        let path = format!("bin/plugin{}", env::consts::EXE_SUFFIX);
        let launch = command.then(|| vec![format!("./{path}")]);
        let sources = [Source {
            path: &path,
            bytes: &bytes,
            executable: Some(Executable {
                facility: Facility::Sidecar,
                target: support::settings(root.path()).target,
                registrations: vec![],
            }),
        }];
        let identity = Identity {
            name: "frozen-plugin".into(),
            version: "8.7.6".parse().unwrap(),
            description: "Frozen Plugin".into(),
            package: Default::default(),
        };
        let original = bundle::build(identity.clone(), &sources, launch.as_deref(), Default::default()).unwrap();
        let replacement_identity = Identity {
            version: "9.8.7".parse().unwrap(),
            ..identity.clone()
        };
        let replacement = bundle::build(replacement_identity.clone(), &sources, launch.as_deref(), Default::default()).unwrap();

        // Install Each Bundle Version per Launch Mode
        let backends = Backends::new();
        let mut host = Host::start(root.path(), &backends).await;
        let original = original.bytes().to_vec();
        let reinstall = replacement.bytes().to_vec();
        let mut entries = Vec::new();
        let mut processes = Vec::new();
        for enabled in [true, false] {
            // Activation Publishes the Bundle Version While Retaining Live Metadata
            let name = if enabled { "frozen_enabled" } else { "frozen_disabled" };
            let mut watch = host.client.watch(PluginsWatchRequest { name: Some(name.into()), at: None }).await.unwrap().into_inner();
            host.manager
                .install(Install {
                    name: name.into(),
                    source: InstallSource::Bundle(original.clone()),
                    enabled: true,
                    origin: "installation".into(),
                    settings: Default::default(),
                })
                .await
                .unwrap();
            let ready = support::state(&mut watch, name, PluginState::Ready, 1).await;
            let first = support::Process::observe(ready.process.as_ref().unwrap().id).await;
            let live = host.manager.activation(name).await.unwrap();
            assert_ne!(live.description.version, identity.version.to_string());
            assert_ne!(live.description.version, replacement_identity.version.to_string());
            assert_eq!(ready.description.as_ref().unwrap().version, identity.version.to_string());
            assert_eq!(ready.description.as_ref().unwrap().id, live.description.id);

            // Disable Reaps the Child and Retains the Original Bundle Description
            let (ready, first) = if enabled {
                (ready, Some(first))
            } else {
                let stopped = host
                    .client
                    .set(PluginsSetRequest {
                        name: ready.name,
                        value: Some(PluginValue { enabled: false }),
                        expected_revision: ready.revision,
                    })
                    .await
                    .unwrap()
                    .into_inner()
                    .entry
                    .unwrap();
                first.assert_exited().await;
                assert_eq!(stopped.state, PluginState::Stopped as i32);
                assert!(stopped.process.is_none());
                assert_eq!(stopped.description.as_ref().unwrap().version, identity.version.to_string());
                (stopped, None)
            };

            // Reinstalling Under the Same Name Publishes the New Bundle Version and Reaps the Previous Child
            host.client
                .delete(PluginsDeleteRequest {
                    name: ready.name.clone(),
                    expected_revision: ready.revision,
                })
                .await
                .unwrap();
            let replaced = host
                .manager
                .install(Install {
                    name: ready.name,
                    source: InstallSource::Bundle(reinstall.clone()),
                    enabled,
                    origin: "installation".into(),
                    settings: Default::default(),
                })
                .await
                .unwrap();
            if let Some(first) = first {
                first.assert_exited().await;
            }
            assert_eq!(replaced.origin, "installation");

            // Enable the Replaced Entry When Necessary and Observe Its Live Version
            let activating = if enabled {
                replaced
            } else {
                assert_eq!(replaced.state, PluginState::Stopped as i32);
                assert!(replaced.process.is_none());
                host.client
                    .set(PluginsSetRequest {
                        name: replaced.name,
                        value: Some(PluginValue { enabled: true }),
                        expected_revision: replaced.revision,
                    })
                    .await
                    .unwrap()
                    .into_inner()
                    .entry
                    .unwrap()
            };
            let ready = support::state(&mut watch, name, PluginState::Ready, activating.activation).await;
            assert_eq!(ready.description.as_ref().unwrap().version, replacement_identity.version.to_string());
            let second = support::Process::observe(ready.process.as_ref().unwrap().id).await;
            entries.push(ready);
            processes.push(second);
        }

        // Each Entry Serves Its Own Files, and the Shared Plugin Identity Alone Is Ambiguous
        let files = tempfile::tempdir().unwrap();
        fs::write(files.path().join("a.log"), b"entry").unwrap();
        let sources = host.runtime.sources(std::sync::Arc::new(crate::plugin_grpc::sources::NoSecrets), Default::default()).unwrap();
        let source = harmos_runtime::storage::sources::Source {
            include: vec!["*.log".into()],
            ..harmos_runtime::storage::sources::Source::plugin(files.path().to_str().unwrap())
        };
        assert_eq!(sources.list("frozen_enabled", &source).await.unwrap()[0].size, 5);
        let plugin = host.manager.activation("frozen_enabled").await.unwrap().description.id;
        assert!(format!("{:?}", sources.list(&plugin, &source).await.unwrap_err()).contains("several entries"));

        // Shutdown Reaps Every Replacement Before a New Manager Starts
        host.close().await;
        for second in processes {
            second.assert_exited().await;
        }

        // A New Manager Reconstructs Both Entries From the Application's Bundle Bytes
        let mut host = Host::start(root.path(), &backends).await;
        let mut processes = Vec::new();
        for ready in entries {
            let mut watch = host.client.watch(PluginsWatchRequest { name: Some(ready.name.clone()), at: None }).await.unwrap().into_inner();
            host.manager
                .install(Install {
                    name: ready.name.clone(),
                    source: InstallSource::Bundle(reinstall.clone()),
                    enabled: true,
                    origin: "installation".into(),
                    settings: Default::default(),
                })
                .await
                .unwrap();
            let restored = support::state(&mut watch, &ready.name, PluginState::Ready, 1).await;
            assert_eq!(restored.origin, "installation");
            assert_eq!(restored.description.as_ref().unwrap().version, replacement_identity.version.to_string());
            let live = host.manager.activation(&ready.name).await.unwrap();
            assert_ne!(live.description.version, replacement_identity.version.to_string());
            let third = support::Process::observe(restored.process.as_ref().unwrap().id).await;
            processes.push(third);
        }

        // The Restored Children Are Reaped Before the Next Launch Mode
        host.close().await;
        for third in processes {
            third.assert_exited().await;
        }
    }
}

#[tokio::test]
async fn client_manages_bundled_plugins() {
    // Upload a Bundle Through the Library's Published File Session
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let content = support::bundle(true);
    let mut watch = host.client.watch(PluginsWatchRequest { name: Some("managed".into()), at: None }).await.unwrap().into_inner();

    // Create a Managed Entry and Observe Its Process Identity
    host.install("managed", content, true).await.unwrap();
    let ready = support::state(&mut watch, "managed", PluginState::Ready, 1).await;
    let process = ready.process.as_ref().unwrap();
    let first_id = process.id;
    let first = support::Process::observe(first_id).await;
    assert!(!process.executable_digest.is_empty());
    assert!(process.started_at.is_some());

    // Kill Only That Process and Observe the Retained Failure
    assert!(first.kill().await.success());
    let unavailable = support::state(&mut watch, "managed", PluginState::Unavailable, ready.activation).await;
    assert_eq!(unavailable.name, ready.name);
    assert_eq!(unavailable.placement, ready.placement);
    assert!(unavailable.process.is_none());
    let failure = unavailable.failure.unwrap();
    assert!(!failure.message.is_empty());
    assert!(!failure.action.is_empty());

    // The Manager Starts the Ended Plugin Again Without a Restart Request, as a New Process
    let ready = support::state(&mut watch, "managed", PluginState::Ready, unavailable.activation + 1).await;
    let second_id = ready.process.unwrap().id;
    let second = support::Process::observe(second_id).await;

    // Delete Awaits Process Exit and Removes Its Installed Files
    host.client
        .delete(PluginsDeleteRequest {
            name: "managed".into(),
            expected_revision: ready.revision,
        })
        .await
        .unwrap();
    assert!(second.exited().await.success());
    support::settled(root.path(), &[]).await;
    assert!(host.client.list(support::list()).await.unwrap().into_inner().entries.is_empty());
    drop(watch);
    host.close().await;
}

#[tokio::test]
async fn cancelled_startup_is_reaped_before_immediate_delete() {
    // Hold the Managed Child Before It Announces Readiness
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let content = support::bundle_with_startup(true, Some(&listener.local_addr().unwrap().to_string()));
    let entry = host.install("starting", content, true).await.unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let mut control = BufReader::new(stream);
    let mut id = String::new();
    control.read_line(&mut id).await.unwrap();
    let process = support::Process::observe(id.trim().parse().unwrap()).await;

    // Cancel Startup and Delete Without Advancing Time or Retrying
    let stopped = host
        .client
        .set(PluginsSetRequest {
            name: entry.name.clone(),
            value: Some(PluginValue { enabled: false }),
            expected_revision: entry.revision,
        })
        .await
        .unwrap()
        .into_inner()
        .entry
        .unwrap();
    assert!(stopped.failure.is_none());
    process.assert_exited().await;
    host.client
        .delete(PluginsDeleteRequest {
            name: stopped.name,
            expected_revision: stopped.revision,
        })
        .await
        .unwrap();
    support::settled(root.path(), &[]).await;
    host.close().await;
}

#[tokio::test]
async fn failed_readiness_is_reaped_before_immediate_delete() {
    // Retain the Child That Will Announce an Invalid Address
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let content = support::bundle_with_startup(true, Some(&listener.local_addr().unwrap().to_string()));
    let mut watch = host.client.watch(PluginsWatchRequest { name: Some("failing".into()), at: None }).await.unwrap().into_inner();
    host.install("failing", content, true).await.unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let mut control = BufReader::new(stream);
    let mut id = String::new();
    control.read_line(&mut id).await.unwrap();
    let process = support::Process::observe(id.trim().parse().unwrap()).await;

    // Fail Readiness While the Native Executable Remains Open
    control.get_mut().write_all(b"fail\n").await.unwrap();
    let failed = support::state(&mut watch, "failing", PluginState::Unavailable, 1).await;
    assert!(failed.failure.is_some());
    process.assert_exited().await;

    // A Ready Wait Reports the Retained Startup Failure Without Waiting for Another Event
    let mut ready_watch = host
        .client
        .watch(PluginsWatchRequest {
            name: Some(failed.name.clone()),
            at: None,
        })
        .await
        .unwrap()
        .into_inner();
    let waiting = tokio::spawn(async move { support::state(&mut ready_watch, "failing", PluginState::Ready, 1).await });
    assert!(waiting.await.unwrap_err().is_panic());

    // Delete the Failed Entry After Its Child Has Exited
    host.client
        .delete(PluginsDeleteRequest {
            name: failed.name,
            expected_revision: failed.revision,
        })
        .await
        .unwrap();
    support::settled(root.path(), &[]).await;
    host.close().await;
}

#[tokio::test]
async fn shutdown_reaps_a_managed_child_during_startup() {
    // Observe a Native Child Held Before Readiness
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let host = Host::start(root.path(), &backends).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let content = support::bundle_with_startup(true, Some(&listener.local_addr().unwrap().to_string()));
    host.install("starting", content, true).await.unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let mut control = BufReader::new(stream);
    let mut id = String::new();
    control.read_line(&mut id).await.unwrap();
    let process = support::Process::observe(id.trim().parse().unwrap()).await;

    // Shutdown Completes Only After the Retained Native Process Has Exited
    host.close().await;
    process.assert_exited().await;
}

#[tokio::test]
async fn restart_during_startup_reaps_before_reusing_the_installation() {
    // Retain the First Child Before It Announces Readiness
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let content = support::bundle_with_startup(true, Some(&listener.local_addr().unwrap().to_string()));
    let first = host.install("starting", content, true).await.unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let mut control = BufReader::new(stream);
    let mut id = String::new();
    control.read_line(&mut id).await.unwrap();
    let process = support::Process::observe(id.trim().parse().unwrap()).await;

    // Restart Reaps the First Child Before Starting the Same Executable Again
    let next = host
        .client
        .restart(PluginsRestartRequest {
            name: first.name,
            expected_revision: first.revision,
        })
        .await
        .unwrap()
        .into_inner()
        .entry
        .unwrap();
    process.assert_exited().await;
    let (stream, _) = listener.accept().await.unwrap();
    let mut control = BufReader::new(stream);
    let mut id = String::new();
    control.read_line(&mut id).await.unwrap();
    let process = support::Process::observe(id.trim().parse().unwrap()).await;

    // Delete Directly During the Replacement Child's Startup
    host.client
        .delete(PluginsDeleteRequest {
            name: next.name,
            expected_revision: next.revision,
        })
        .await
        .unwrap();
    process.assert_exited().await;
    support::settled(root.path(), &[]).await;
    host.close().await;
}

#[tokio::test]
async fn command_bundle_installs_starts_restarts_and_deletes() {
    // Install an Interpreter and Script Without Native Executable Metadata.
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let program = format!("./bin/interpreter{}", env::consts::EXE_SUFFIX);
    let content = support::launch_bundle(&program, "serve conformance");
    let mut watch = host.client.watch(PluginsWatchRequest { name: Some("command".into()), at: None }).await.unwrap().into_inner();
    host.install("command", content, true).await.unwrap();
    let ready = support::state(&mut watch, "command", PluginState::Ready, 1).await;
    let first = support::Process::observe(ready.process.as_ref().unwrap().id).await;

    // Restart Uses the Same Command and the Existing Process Contract.
    let restarted = host
        .client
        .restart(PluginsRestartRequest {
            name: ready.name.clone(),
            expected_revision: ready.revision,
        })
        .await
        .unwrap()
        .into_inner()
        .entry
        .unwrap();
    first.assert_exited().await;
    let ready = support::state(&mut watch, "command", PluginState::Ready, restarted.activation).await;
    let second = support::Process::observe(ready.process.unwrap().id).await;

    // Command Entries Delete Through the Same Manager.
    host.client
        .delete(PluginsDeleteRequest {
            name: ready.name,
            expected_revision: ready.revision,
        })
        .await
        .unwrap();
    second.assert_exited().await;
    support::settled(root.path(), &[]).await;
    drop(watch);
    host.close().await;
}

#[tokio::test]
async fn command_bundle_reports_missing_program_at_install_and_activation() {
    // A Missing Relative Program Refuses Even a Disabled Installation.
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let content = support::launch_bundle("./bin/missing-interpreter", "serve conformance");
    let failure = *host.install("missing-program", content, false).await.unwrap_err().0;
    assert!(failure.message.contains("missing-interpreter"), "{failure:?}");
    assert!(failure.action.contains("install ./bin/missing-interpreter"), "{failure:?}");
    support::settled(root.path(), &[]).await;

    // Removing an Installed Program Produces the Same Actionable Activation Error.
    let program = format!("./bin/interpreter{}", env::consts::EXE_SUFFIX);
    let content = support::launch_bundle(&program, "serve conformance");
    let entry = host.install("removed-program", content, false).await.unwrap();
    let directory = fs::read_dir(root.path().join("plugins")).unwrap().next().unwrap().unwrap().path();
    fs::remove_file(directory.join(program)).unwrap();
    let mut watch = host.client.watch(PluginsWatchRequest { name: Some(entry.name.clone()), at: None }).await.unwrap().into_inner();
    host.client
        .set(PluginsSetRequest {
            name: entry.name.clone(),
            expected_revision: entry.revision,
            value: Some(PluginValue { enabled: true }),
        })
        .await
        .unwrap();
    let failed = support::state(&mut watch, &entry.name, PluginState::Unavailable, 1).await;
    let failure = failed.failure.unwrap();
    assert!(failure.message.contains("interpreter"), "{failure:?}");
    assert!(failure.message.contains("install"), "{failure:?}");
    host.client
        .delete(PluginsDeleteRequest {
            name: failed.name,
            expected_revision: failed.revision,
        })
        .await
        .unwrap();
    drop(watch);
    host.close().await;
}

#[tokio::test]
async fn a_plugin_is_deleted_and_reinstalled_while_its_files_are_in_use() {
    // Serve a Managed Plugin Whose Files Another Program Holds
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let content = support::bundle(true);
    let mut watch = support::watch(&host, "example_plugin").await;
    host.install("example_plugin", content.clone(), true).await.unwrap();
    let ready = support::state(&mut watch, "example_plugin", PluginState::Ready, 1).await;
    let installation = support::installations(root.path()).pop().unwrap();
    let held = support::Held::hold(&installation);

    // Delete Removes the Entry at Once and Leaves the Files That Cannot Go Yet
    delete(&mut host, ready).await;
    assert!(host.client.list(support::list()).await.unwrap().into_inner().entries.is_empty());
    assert!(installation.exists());

    // The Same Bundle Installs, Serves and Deletes Again Meanwhile, Without the Held Files
    for _ in 0..2 {
        let mut watch = support::watch(&host, "example_plugin").await;
        host.install("example_plugin", content.clone(), true).await.unwrap();
        let ready = support::state(&mut watch, "example_plugin", PluginState::Ready, 1).await;
        assert_eq!(support::installations(root.path()).len(), 2);
        delete(&mut host, ready).await;
        support::settled(root.path(), &[&installation]).await;
    }

    // Once the Program Lets Go, the Running Manager Removes the Old Files and Nothing Else
    let mut watch = support::watch(&host, "example_plugin").await;
    host.install("example_plugin", content, true).await.unwrap();
    let ready = support::state(&mut watch, "example_plugin", PluginState::Ready, 1).await;
    let current = support::installations(root.path()).into_iter().find(|path| *path != installation).unwrap();
    held.release();
    support::settled(root.path(), &[&current]).await;
    let restarted = host
        .client
        .restart(PluginsRestartRequest {
            name: ready.name,
            expected_revision: ready.revision,
        })
        .await
        .unwrap()
        .into_inner()
        .entry
        .unwrap();
    let ready = support::state(&mut watch, "example_plugin", PluginState::Ready, restarted.activation).await;
    delete(&mut host, ready).await;
    support::settled(root.path(), &[]).await;
    drop(watch);
    host.close().await;
}

#[tokio::test]
async fn a_restarted_manager_finishes_what_the_last_one_left() {
    // Stop the Host While a Deleted Plugin's Files Are Still Held
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let content = support::bundle(true);
    let mut watch = support::watch(&host, "example_plugin").await;
    host.install("example_plugin", content.clone(), true).await.unwrap();
    let ready = support::state(&mut watch, "example_plugin", PluginState::Ready, 1).await;
    let installation = support::installations(root.path()).pop().unwrap();
    let held = support::Held::hold(&installation);
    delete(&mut host, ready).await;
    drop(watch);
    host.close().await;

    // The Next Host Installs the Same Bundle Beside the Held Files
    let host = Host::start(root.path(), &backends).await;
    let mut watch = support::watch(&host, "example_plugin").await;
    host.install("example_plugin", content.clone(), true).await.unwrap();
    support::state(&mut watch, "example_plugin", PluginState::Ready, 1).await;
    let current = support::installations(root.path()).into_iter().find(|path| *path != installation).unwrap();
    drop(watch);
    host.close().await;

    // An Interrupted Install and a Folder Renamed by an Earlier Release Are Cleaned Up Too
    held.release();
    let plugins = root.path().join("plugins");
    for folder in ["partial", "renamed.deleted"] {
        fs::create_dir_all(plugins.join(folder)).unwrap();
        fs::write(plugins.join(folder).join("manifest.json"), b"{").unwrap();
    }
    fs::write(plugins.join("partial.deleted"), b"").unwrap();
    let mut host = Host::start(root.path(), &backends).await;
    support::settled(root.path(), &[&current]).await;

    // The Remaining Installation Is Reused Rather Than Unpacked Again
    let mut watch = support::watch(&host, "example_plugin").await;
    host.install("example_plugin", content, true).await.unwrap();
    let ready = support::state(&mut watch, "example_plugin", PluginState::Ready, 1).await;
    assert_eq!(support::installations(root.path()), [current]);
    delete(&mut host, ready).await;
    support::settled(root.path(), &[]).await;
    drop(watch);
    host.close().await;
}

#[cfg(target_os = "windows")]
#[tokio::test]
async fn a_killed_launcher_takes_its_serving_child_and_delete_frees_the_installation() {
    // A Launcher Serves Through a Child Interpreter Running From the Installation
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let mut host = Host::start(root.path(), &backends).await;
    let program = format!("./bin/interpreter{}", env::consts::EXE_SUFFIX);
    let content = support::launch_bundle(&program, "launch conformance");
    let mut watch = host
        .client
        .watch(PluginsWatchRequest {
            name: Some("example_plugin".into()),
            at: None,
        })
        .await
        .unwrap()
        .into_inner();
    host.install("example_plugin", content, true).await.unwrap();
    let ready = support::state(&mut watch, "example_plugin", PluginState::Ready, 1).await;

    // Killing Only the Launcher Ends the Activation and Its Child
    let launcher = support::Process::observe(ready.process.as_ref().unwrap().id).await;
    assert!(launcher.kill().await.success());
    let unavailable = support::state(&mut watch, "example_plugin", PluginState::Unavailable, ready.activation).await;

    // No Process Holds the Installation, So Delete Removes It
    host.client
        .delete(PluginsDeleteRequest {
            name: unavailable.name,
            expected_revision: unavailable.revision,
        })
        .await
        .unwrap();
    support::settled(root.path(), &[]).await;
    drop(watch);
    host.close().await;
}

/* === Private Functions === */

async fn delete(host: &mut Host, entry: PluginEntry) {
    let request = PluginsDeleteRequest {
        name: entry.name,
        expected_revision: entry.revision,
    };
    host.client.delete(request).await.unwrap();
}
