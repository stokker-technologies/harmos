---
sidebar: { order: 1 }
---

# Rust SDK

The `harmos` crate supplies reusable connection plumbing and native or WebAssembly plugin carrier helpers. Products own their authoring SDKs and generated client roots.
Import shared values from `harmos`, client facilities from `harmos::client`, and plugin
facilities from `harmos::plugin`. Wire modules remain private implementation details.

## Plugin Context

```rust
use harmos::plugin::{Context, HostOperation, Plugin, Registrar};

fn register(ctx: &mut Registrar<'_>) -> harmos::Result<()> {
    ctx.register(HostOperation::PluginsSettingsList)?;
    ctx.register(HostOperation::TimeGet)?;
    Ok(())
}

let plugin = Plugin::new("example", "1.0.0").register(register)?;

async fn observe(context: &Context) -> harmos::Result<()> {
    let settings = context.settings().list().await?;
    let now = context.now().await?;
    Ok(())
}
```

`context.settings().list()` and `context.host().plugins.settings.list()` invoke the
plugin carrier's own-settings facility. Its result includes effective values,
revision, declarations and cut. The host defaults a missing selector to the trusted
calling plugin and refuses another plugin's name. Settings Set is absent from the
plugin surface. Time, discovery and own invocation lookup, cancellation and watching use plugin
facilities. Host operations have no wire services; product wrappers own client actions.

Client generation selects operations callable by clients; context generation selects
operations callable by plugins. Descriptor generation also emits `plugin.rs` with
`PluginContext::new(context)` and its product-specific `host` root. Both generated
surfaces read the declared audience. The host enforces that declaration independently
of generated methods; runtime assembly has no audience overrides.

## Application and Dynamic Calls

Application typed calls belong to the application's generated SDK; see the
[Schematic walkthrough](../../examples/schematic/cli/src/walkthrough.rs). The reference
client example uses the fixture product's generated wrapper root.

[The separate dynamic example](../../tools/conformance/examples/dynamic.rs) discovers
`conformance.step.0`, an echo operation using `Value` from the
[shared conformance fixture](../../sdk/tests/fixtures/conformance/proto/conformance/model/v1/fixture.proto).
It passes an encoded payload and the discovered fingerprint to
`client.invocations.create(operation, fingerprint, payload)`. Use this path when
choosing a contract at runtime rather than binding generated application messages.

## Host Applications and Generated Clients

Products own their author-facing SDKs and generated clients. Harmos supplies the
plugin carriers, shared messages and connection helpers those SDKs build on, and
each SDK includes an importable fixture for
[layered SDK conformance](../project/tooling.md#conformance-for-a-layered-sdk).

Plugin carriers and generated product clients use `harmos::sdk` for shared messages,
connection plumbing and internal authoring helpers. Products generate client resources
from their own descriptors; Harmos has no host-client resource root. See the
[Schematic client](../../examples/schematic/protocol/examples/client.rs) and the
[reference product fixture](../../tools/conformance/src/product.rs). Plugin contexts keep
time, own settings, own invocation controls and admitted discovery on the plugin carrier.
The [served plugin example](../../sdk/rust/examples/plugin.rs) declares a typed setting default
and reads its calling entry through `Context::settings`. With managed recovery storage,
`Context::state()` supplies a typed protobuf handle: declare `PluginsStateGet` and
`PluginsStatePut`, call `get::<T>()`, then `put(&intent)` before an external effect.
Put compares the observed revision and returns only after durable journal flush.
After undoing the effect, `clear()` removes its stored intent while retaining the
revision; entry removal retires the state. The host configures `PluginManagerSettings.state.max_bytes`.
Host applications use the runtime at the root of `harmos` for state, storage,
managed or remote gRPC placement and optional guest hosting.
Assemble with `Builder::new(origin)`, register catalogs, then call `start()` and
end with `Runtime::stop()`. `builder.run(stop_request)` starts, waits for the
product's stop-request future and stops.
See the [product guide](../index.md#cargo-features) for crate boundaries.
Native calls bind `runtime.for_call(&ctx)`, then select `storage()`, `streams()`,
`plugins()`, `time()`, `settings()`, `status()` or `invocations()`. Each call uses its registered
operation policy and retains typed payloads without encoding. See the
[product guide](../index.md) for call contexts and storage-only assembly.

Host operations, state catalogs and record registries are values; data shapes use
field-reading derives. See [Native Operation Values](../index.md#native-operation-values).

Portable messages support standard Rust maps with deterministic key ordering
and bounded decoding, plus root optional payloads that preserve value presence. The [message guide](../index.md)
describes their repeated key/value entry representation.

`harmos-storage` ships a process-lifetime memory backend, manager and backend contracts.
A runtime selects memory storage automatically unless setup registers a product backend.
`harmos-query` executes Arrow scans, transforms, time merges and reductions below storage;
products register their own durable primary and recovery backends.
See [Storage Interfaces](../guides/storage.md) for native APIs, backend obligations, bounded pages and retained-cut query examples.
Applications expose their own wire operations over private native storage.
Applications can expose resumable unary file productions and bounded content ranges through product operations.
Hosts can register [application-owned immutable content](../guides/storage.md#application-owned-content)
for those ranged reads without copying it into library persistence.

Structured operation and storage tracing supports performance investigation;
applications control collection. See [Performance](../index.md#performance).

The [Schematic walkthrough](../../examples/schematic/cli/src/walkthrough.rs) covers
editing, plugin validation, undo/redo and save/reopen. Its
[document Save/Open](../../examples/schematic/app/src/document.rs) shows application-owned serialization,
while its runtime stories use the public memory adapter.
Its native plugin serves unary advice over gRPC; analysis and transfer streams run
in the host. The guest uses SDK builders with `harmos/wasm` and exposes unary transfer endpoints under its `benchmark` feature
for the [performance suites](../index.md#performance).

## Validation

Select the `harmos` and `harmos-sdk-derive` packages through the repository's build
and test tasks. The SDK supports native plugin carriers and the wasm target with
the `wasm` feature. Integration stories preserve child-call correlation, controlled
host time, settings, streaming and cancellation. Hosted CI and Nightly provide full
platform validation.
