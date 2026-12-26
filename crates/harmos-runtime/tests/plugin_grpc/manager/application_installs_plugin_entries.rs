/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Application Installs Its Plugin Entries at Every Start

/* === Imports === */

use harmos_protocol::host::PluginState;
use harmos_protocol::host::PluginsGetRequest;
use harmos_protocol::host::PluginsWatchRequest;
use harmos_protocol::model::SettingValues;

use super::support::{self, Backends, Host};
use crate::plugin_grpc::support::Remote;
use harmos_runtime::plugin::manager::{Install, InstallSource};

/* === Tests === */

#[tokio::test]
async fn application_installs_plugin_entries() {
    let root = tempfile::tempdir().unwrap();
    let backends = Backends::new();
    let remote = Remote::start().await;
    let bundle = support::bundle(true);
    let installs = [
        Install {
            name: "enabled".into(),
            source: InstallSource::Bundle(bundle.clone()),
            enabled: true,
            origin: "installation".into(),
            settings: SettingValues::default(),
        },
        Install {
            name: "disabled".into(),
            source: InstallSource::Bundle(bundle),
            enabled: false,
            origin: String::new(),
            settings: SettingValues::default(),
        },
        Install {
            name: "remote".into(),
            source: InstallSource::Remote(remote.address.clone()),
            enabled: true,
            origin: String::new(),
            settings: SettingValues::default(),
        },
    ];

    // Installed Entries Start Like Created Ones; a Name Is Installed Once
    let mut host = Host::start(root.path(), &backends).await;
    let writes = backends.data.control.writes.lock().unwrap().len();
    for install in installs.clone() {
        host.manager.install(install).await.unwrap();
    }
    assert!(host.manager.install(installs[0].clone()).await.is_err());
    let mut watch = host.client.watch(PluginsWatchRequest::default()).await.unwrap().into_inner();
    let managed = support::state(&mut watch, "enabled", PluginState::Ready, 1).await;
    assert_eq!(managed.origin, "installation");
    let process = support::Process::observe(managed.process.as_ref().unwrap().id).await;
    let disabled = host.client.get(PluginsGetRequest { name: "disabled".into(), at: None }).await.unwrap().into_inner().entry.unwrap();
    assert_eq!(disabled.state, PluginState::Stopped as i32);
    let mut remote_watch = host.client.watch(PluginsWatchRequest { name: Some("remote".into()), at: None }).await.unwrap().into_inner();
    support::state(&mut remote_watch, "remote", PluginState::Ready, 1).await;

    // The Manager Writes No Storage for Its Entries
    assert_eq!(backends.data.control.writes.lock().unwrap().len(), writes);
    drop(watch);
    drop(remote_watch);
    host.close().await;
    assert!(process.exited().await.success());

    // A Restarted Host Starts Empty and Reuses the Unpacked Bundle
    let unpacked = std::fs::read_dir(root.path().join("plugins")).unwrap().count();
    let mut host = Host::start(root.path(), &backends).await;
    assert!(host.client.list(support::list()).await.unwrap().into_inner().entries.is_empty());
    host.manager.install(installs[0].clone()).await.unwrap();
    assert_eq!(std::fs::read_dir(root.path().join("plugins")).unwrap().count(), unpacked);
    let mut watch = host.client.watch(PluginsWatchRequest::default()).await.unwrap().into_inner();
    let restored = support::state(&mut watch, "enabled", PluginState::Ready, 1).await;
    let process = support::Process::observe(restored.process.as_ref().unwrap().id).await;
    drop(watch);
    host.close().await;
    assert!(process.exited().await.success());
}
