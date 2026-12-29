# Report Status and Diagnostics

Answer two questions: is it working, and what happened? Harmos collects the health of the parts, the latest log lines and a
diagnostics archive to send to support.

## 1. Turn It On

```rust
use harmos::services::status::StatusSettings;

let status = runtime.services().configure_status(StatusSettings {
    application_name: "Bench".into(),
    application_version: env!("CARGO_PKG_VERSION").into(),
    host_id: "bench-1".into(),
    history_items: count(1024),
    history_bytes: count(1024 * 1024),
    read_leases: count(16),
    archive_bytes: count(16 * 1024 * 1024),
    range_bytes: count(1024 * 1024),
    read_timeout: Duration::from_secs(30),
    redaction_bytes: count(4096),
    contributions: count(8),
})?;
```

`host_id` names this installation and should stay the same over restarts. The rest are limits for the history and the archive.

## 2. Add Your Own Parts

```rust
use harmos::services::status::{Contribution, Entry};
use harmos_protocol::host::{ComponentState, HealthComponent};

impl Contribution for MeterLink {
    fn health(&self) -> Result<Vec<HealthComponent>, Box<dyn std::error::Error + Send + Sync>> {
        let (state, reason) = match self.last_error() {
            None => (ComponentState::Healthy, String::new()),
            Some(error) => (ComponentState::Unavailable, error),
        };
        Ok(vec![HealthComponent { name: "meter".into(), state: state as i32, reason }])
    }

    fn diagnostics(&self) -> Result<Vec<Entry>, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Vec::new())
    }
}

let registration = status.contribute(Arc::new(meter_link))?;
```

Call `registration.changed()` when the health changes. The part stays listed for as long as you keep `registration`.

A part is `Healthy`, `Degraded` or `Unavailable`. One unavailable part makes the whole application unavailable. The services of
the runtime are listed already.

## 3. Collect the Log

Add the layer to your `tracing` subscriber:

```rust
use tracing_subscriber::prelude::*;

tracing_subscriber::registry().with(status.layer()).init();
```

The latest lines are kept in memory, within the limits above, and are gone after a restart.

## 4. Keep Secrets Out

```rust
status.redaction.register(token.clone())?;
```

Register a secret before anything can log it. It is then replaced everywhere: in the history, in the live view and in the
archive. Fields with names such as `password` are covered already.

## 5. Read It

```rust
let answer = runtime.for_call(&CallContext::default()).status().get(StatusGetRequest {}).await?;
```

| Method | Returns |
| --- | --- |
| `get`, `watch` | The health, once or with every change |
| `logs_list`, `logs_watch` | Log lines |
| `trace_events_list`, `trace_events_watch` | Trace events |
| `diagnostics_get` | The archive, one part at a time |

The first `diagnostics_get` builds a tar file and returns its name, length and SHA-256. Ask for the rest with that name and an
offset, then check the sum. Building a new archive replaces the old one.

To show this in another program, put it behind [an operation of your own](serve-clients.md).
