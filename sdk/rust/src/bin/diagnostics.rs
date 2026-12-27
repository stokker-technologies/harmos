/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// SDK Execution Test Plugin

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{env, fs, future, num::NonZeroUsize, path::PathBuf, sync::Mutex, time::Duration};

// Third Party Imports
use prost::Message;
use prost_types::Timestamp;
use tokio::sync::Notify;
use tonic::Code;

// Local Imports
use harmos::sdk::plugin::{Context, Observer, Operation, Plugin, Producer, Publisher, Stream};
use harmos::sdk::plugin::{HostInvocationsWatch, HostOperation};
use harmos::sdk::{Error, Result, Visibility};
use harmos_protocol::model::setting_value;

/* === Constants === */

static HELD: Mutex<Vec<(Context, HostInvocationsWatch)>> = Mutex::new(Vec::new());

static READING_RELEASED: Notify = Notify::const_new();

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(harmos::sdk::Message)]
struct Input {}

#[derive(harmos::sdk::Message)]
struct Evidence {
    resource: u64,
    at: Option<Timestamp>,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "execution", file = "execution.proto")]
struct Isolation {
    absent: bool,
}

struct Reading {
    cleanup: PathBuf,
}

#[derive(harmos::sdk::Message)]
#[harmos(package = "execution", file = "execution.proto")]
pub struct SampleReading {
    pub sequence: u64,
    pub seconds: i64,
    pub setting: i64,
    pub failure: Vec<u8>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Drop for Reading {
    fn drop(&mut self) {
        fs::write(&self.cleanup, b"released").expect("Write Reading Cleanup Evidence");
        READING_RELEASED.notify_one();
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn main() -> Result<()> {
    let cleanup = env::args().nth(1).expect("Cleanup Evidence Path");
    let reading_cleanup = PathBuf::from(&cleanup).with_extension("reading");
    let reading = Stream::<Isolation>::new("execution.reading");
    let observer = Observer {
        interval: Some(prost_types::Duration { seconds: 1, nanos: 0 }),
        ..Observer::new(&reading, async move |ctx: &Context| {
            ctx.set(Reading { cleanup: reading_cleanup.clone() });
            println!("observer_reading");
            future::pending::<Result<Isolation>>().await
        })
    };
    let children = Stream::<SampleReading>::new("execution.children");
    let child_observer = Observer {
        interval: Some(prost_types::Duration { seconds: 1, nanos: 0 }),
        ..Observer::new(&children, samples_children)
    };
    let device = Stream {
        producer: Some(Producer::new(async |context: &Context, _: Publisher<Isolation>| {
            context.cancelled().await;
            Ok(())
        })),
        ..Stream::<Isolation>::new("execution.device")
    };
    Plugin {
        on_stop: vec![Box::new(move || {
            fs::write(&cleanup, b"cleaned")?;
            Ok(())
        })],
        remote: true,
        ..Plugin::new("execution", "1.0.0", |ctx| {
            ctx.register(children)?;
            ctx.register(child_observer)?;
            ctx.register(device)?;
            ctx.register(HostOperation::PluginsSettingsList)?;
            ctx.register(HostOperation::InvocationsWatch)?;
            ctx.register(Operation::new("execution.stale", Visibility::Protected, stale_context))?;
            ctx.register(Operation::new("execution.clock", Visibility::Protected, clock_and_resource))?;
            ctx.register(Operation::new("execution.isolation", Visibility::Protected, isolation))?;
            ctx.register(Operation::new("execution.reading_released", Visibility::Protected, reading_released))?;
            ctx.register(reading)?;
            ctx.register(observer)?;
            ctx.register(HostOperation::TimeSleep)?;
            ctx.register(HostOperation::TimeGet)?;
            Ok(())
        })
        .expect("Register Plugin Declarations")
    }
    .run()
}

async fn clock_and_resource(ctx: &Context, _: Input) -> Result<Evidence> {
    ctx.set(42_u64);
    ctx.sleep(Duration::from_secs(3600)).await?;
    let at = ctx.now().await?;
    Ok(Evidence {
        resource: *ctx.get::<u64>()?,
        at: Some(at),
    })
}

async fn reading_released(_: &Context, _: Input) -> Result<Isolation> {
    READING_RELEASED.notified().await;
    Ok(Isolation { absent: true })
}

async fn isolation(ctx: &Context, _: Input) -> Result<Isolation> {
    Ok(Isolation { absent: ctx.get::<u64>().is_err() })
}

async fn samples_children(context: &Context) -> Result<SampleReading> {
    let settings = context.settings();
    let (time, settings) = tokio::join!(context.now(), settings.list());
    let (seconds, failure) = match time {
        Ok(time) => (time.seconds, Vec::new()),
        Err(Error::Failure(failure)) => (-1, failure.encode_to_vec()),
        Err(error) => return Err(error),
    };
    let setting = match settings?.value.and_then(|values| values.values.get("threshold").cloned()).and_then(|value| value.value) {
        Some(setting_value::Value::Integer(value)) => value,
        _ => return Err(Error::Invalid("Read Samples: Integer Setting Required".into())),
    };
    let mut watching = context.host().invocations.watch(1, NonZeroUsize::new(4096).unwrap()).await?;
    if watching.next().await?.is_none() {
        return Err(Error::Invalid("Read Samples: Watch Ended Before Item".into()));
    }
    HELD.lock().unwrap().push((context.clone(), watching));
    Ok(SampleReading {
        sequence: context.sequence(),
        seconds,
        setting,
        failure,
    })
}

async fn stale_context(_: &Context, _: Input) -> Result<Isolation> {
    let (saved, mut watch) =
        HELD.lock().unwrap().pop().ok_or_else(|| Error::Invalid("Check Samples Context: No Retained Context".into()))?;
    let refused = matches!(saved.now().await, Err(Error::Transport(status)) if status.code() == Code::InvalidArgument);
    let watch_refused = watch.next().await.is_err();
    let settings_refused = saved.settings().list().await.is_err();
    let scope_preserved = saved.scope()? == "scope";
    Ok(Isolation {
        absent: refused && watch_refused && settings_refused && scope_preserved,
    })
}

/* === Tests === */
