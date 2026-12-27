/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// WebAssembly Component Adapter

#![allow(dead_code, reason = "Each Guest Story Selects Its Own Fixture Messages")]

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct Echoed {
    pub said: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct Value {
    pub value: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct Stage {
    pub id: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct RetryChoice {
    pub retries: u32,
    pub delay_millis: u64,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct EchoOperation {
    pub say: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct ProviderEchoOperation {
    pub say: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "example.host.v1", file = "example/host/v1/client.proto")]
pub struct ClientEchoOperation {
    pub say: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.local", file = "harmos/sandbox/local.proto")]
pub struct LocalEcho {
    pub say: String,
}

impl harmos::sdk::OperationRequest for LocalEcho {
    type Response = Echoed;
    const ID: &'static str = "probe.local";
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct ReadOperation {
    pub value: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct CountsOperation {
    pub value: String,
}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct DeclineOperation {}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct FailOperation {}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct SpinOperation {}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct WaitOperation {}

#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "harmos.sandbox.v1", file = "harmos/sandbox/v1/probes.proto")]
pub struct FinishOperation {
    pub mode: u32,
}

/// Product-owned publication request; the SDK supplies no library publication wire operation.
#[derive(harmos::sdk::Message, Debug, Clone, PartialEq)]
#[harmos(package = "example.host.v1", file = "example/host/v1/progress.proto")]
pub struct PublishProgress {
    pub stream: String,
    pub payload: Vec<u8>,
}

impl harmos::sdk::OperationRequest for PublishProgress {
    type Response = ();
    const ID: &'static str = "example.host.v1.Progress/Publish";
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl harmos::sdk::OperationRequest for EchoOperation {
    type Response = Echoed;
    const ID: &'static str = "probe.echo";
}
impl harmos::sdk::OperationRequest for ProviderEchoOperation {
    type Response = Echoed;
    const ID: &'static str = "provider.echo";
}
impl harmos::sdk::OperationRequest for ClientEchoOperation {
    type Response = Echoed;
    const ID: &'static str = "example.host.v1.Client/Echo";
}
impl harmos::sdk::OperationRequest for ReadOperation {
    type Response = Value;
    const ID: &'static str = "fixture.read";
}
impl harmos::sdk::OperationRequest for CountsOperation {
    type Response = Value;
    const ID: &'static str = "fixture.counts";
}
impl harmos::sdk::OperationRequest for DeclineOperation {
    type Response = Echoed;
    const ID: &'static str = "probe.decline";
}
impl harmos::sdk::OperationRequest for FailOperation {
    type Response = Echoed;
    const ID: &'static str = "probe.fail";
}
impl harmos::sdk::OperationRequest for SpinOperation {
    type Response = Echoed;
    const ID: &'static str = "probe.spin";
}
impl harmos::sdk::OperationRequest for WaitOperation {
    type Response = Echoed;
    const ID: &'static str = "probe.wait";
}
impl harmos::sdk::OperationRequest for FinishOperation {
    type Response = Value;
    const ID: &'static str = "fixture.finish";
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
