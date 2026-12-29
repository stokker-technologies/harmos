# Write Your First Plugin

Write a thermometer plugin and a small application that starts it. The plugin answers a question (what is 21.5 °C in
Fahrenheit?) and sends a reading ten times a second.

A plugin is a program of its own. The application, called the **host**, starts it and talks to it. You can write the plugin in
any of four languages; pick yours in the tabs and the page follows.

## 1. Create the Plugin

Make a folder for both programs, and the plugin's project inside it:

| Language | Commands |
| --- | --- |
| Rust | `cargo new thermometer`, then in it `cargo add harmos --no-default-features` |
| Python | `uv init thermometer --python 3.13`, then in it `uv add harmos-sdk` |
| C# | `dotnet new console -o thermometer`, then [reference Harmos](../getting-started/installation.md#c-and-c) |
| C++ | A CMake project that [links Harmos](../getting-started/installation.md#c-and-c) |

Then write the plugin. Put it in `src/main.rs`, `thermometer.py`, `Program.cs` or `main.cpp`:

```rust
use harmos::sdk::encoding::Duration;
use harmos::sdk::plugin::{Context, Observer, Operation, Plugin, Stream};
use harmos::sdk::{Message, Result, Visibility};

#[derive(Message)]
struct ConvertRequest {
    celsius: f64,
}

#[derive(Message)]
struct ConvertResponse {
    fahrenheit: f64,
}

#[derive(Message)]
struct Reading {
    celsius: f64,
}

async fn convert(_: &Context, request: ConvertRequest) -> Result<ConvertResponse> {
    Ok(ConvertResponse { fahrenheit: request.celsius * 9.0 / 5.0 + 32.0 })
}

async fn read(_: &Context) -> Result<Reading> {
    Ok(Reading { celsius: 20.5 })
}

fn main() -> Result<()> {
    let convert = Operation::new("thermometer.convert", Visibility::Public, convert);
    let readings = Stream::<Reading>::new("thermometer.reading");
    let sampler = Observer {
        interval: Some(Duration { seconds: 0, nanos: 100_000_000 }),
        ..Observer::new(&readings, read)
    };
    let plugin = Plugin::new("thermometer", "0.1.0", |ctx| {
        ctx.register(convert)?;
        ctx.register(readings)?;
        ctx.register(sampler)
    })?;
    plugin.run()
}
```

```python
import asyncio

from google.protobuf.duration_pb2 import Duration
from google.protobuf.wrappers_pb2 import DoubleValue

from harmos import VISIBILITY_PUBLIC
from harmos.plugin import Catalog, Context, Model, Plugin, Request, observer, operation


class ConvertResponse(Model):
    fahrenheit: float


class ConvertRequest(Request[ConvertResponse]):
    celsius: float


class Thermometer:
    @operation("thermometer.convert", request=ConvertRequest, visibility=VISIBILITY_PUBLIC)
    async def convert(self, context: Context, request: ConvertRequest) -> ConvertResponse:
        return ConvertResponse(fahrenheit=request.celsius * 9 / 5 + 32)

    @observer("thermometer.reading", row=DoubleValue, interval=Duration(nanos=100_000_000))
    async def read(self, context: Context) -> DoubleValue:
        return DoubleValue(value=20.5)


catalog = Catalog(Thermometer())
plugin = Plugin(id="thermometer", version="0.1.0", register=lambda ctx: ctx.register(catalog))

if __name__ == "__main__":
    asyncio.run(plugin.run())
```

```csharp
using System.Threading.Tasks;
using Google.Protobuf.WellKnownTypes;
using Harmos;
using Harmos.Plugins;

var convert = new Operation<DoubleValue, DoubleValue>("thermometer.convert", Visibility.Public);
var interval = new Duration { Nanos = 100_000_000 };

var plugin = new Plugin("thermometer", "0.1.0", ctx =>
{
  ctx.Register(convert, (context, celsius) => Task.FromResult(new DoubleValue { Value = celsius.Value * 9 / 5 + 32 }));
  ctx.Register("thermometer.reading", interval, context => Task.FromResult(new DoubleValue { Value = 20.5 }));
});
await plugin.RunAsync();
```

```cpp
#include <google/protobuf/wrappers.pb.h>

#include "harmos/harmos.hpp"

using google::protobuf::DoubleValue;
using harmos::plugin::Context;
using harmos::plugin::Observer;
using harmos::plugin::Operation;
using harmos::plugin::Plugin;
using harmos::plugin::Registrar;
using harmos::plugin::Stream;

int main() {
  Operation<DoubleValue, DoubleValue> convert("thermometer.convert", harmos::VISIBILITY_PUBLIC,
                                              [](Context &, DoubleValue celsius) {
                                                DoubleValue fahrenheit;
                                                fahrenheit.set_value(celsius.value() * 9 / 5 + 32);
                                                return fahrenheit;
                                              });

  Stream<DoubleValue> readings{.id = "thermometer.reading"};
  google::protobuf::Duration interval;
  interval.set_nanos(100'000'000);
  Observer<DoubleValue> sampler{
      .stream = readings,
      .sample =
          [](Context &) {
            DoubleValue celsius;
            celsius.set_value(20.5);
            return celsius;
          },
      .interval = interval,
  };

  Plugin("thermometer", "0.1.0", [&](Registrar &ctx) {
    ctx.add(convert);
    ctx.add(readings);
    ctx.add(sampler);
  }).run();
}
```

Three things are registered:

- **`thermometer.convert`** is an **operation**: one request, one answer. It is *public*, so the host, its clients and other
  plugins may call it.
- **`thermometer.reading`** is a **stream**: rows that keep coming.
- The **observer** fills that stream. The host calls it every 100 ms, and only while somebody is watching.

Requests, answers and rows are Protobuf messages. Rust and Python can declare a message as a class, as `ConvertRequest` shows.
C# and C++ use generated classes; `DoubleValue` comes with Protobuf and has the same layout as a message with one number.

## 2. Create the Host

Back in the outer folder, create the application:

```sh
cargo new station
cd station
cargo add harmos futures-util prost
cargo add tokio --features macros,rt-multi-thread
```

Put this in `src/main.rs`. The host is always Rust, whatever the plugin is written in:

```rust
use std::convert::Infallible;
use std::num::NonZeroUsize;
use std::result::Result;
use std::time::Duration;

use futures_util::StreamExt;
use harmos::plugin::grpc::{Managed, Placement, PlacementSettings};
use harmos::prelude::*;
use harmos::schema::json::JsonCodec;
use harmos::state::Never;
use harmos::streams::Item;
use prost::Message;

#[derive(harmos::sdk::Message)]
struct ConvertRequest {
    celsius: f64,
}

#[derive(harmos::sdk::Message)]
struct ConvertResponse {
    fahrenheit: f64,
}

struct Station;

impl Lifecycle for Station {
    type Config = ();
    type Error = Infallible;
    type Context = Startup<Self>;

    async fn prepare(_config: (), _setup: &mut Setup<Self>) -> Result<Self, Infallible> {
        Ok(Self)
    }
}

impl Application for Station {
    type State = ();
    type Transaction = Never;
    type Record = ();
}
```

This application has no state of its own, so `State` is `()` and `Transaction` is `Never`. If you have a
[panel](first-application.md) already, you can start the plugin from there instead.

Now start the plugin and use it:

```rust
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut command = std::env::args_os().skip(1);
    let executable = command.next().ok_or("pass the command that starts the plugin")?.into();
    let placement = Placement::Managed(Managed {
        executable,
        arguments: command.collect(),
        directory: None,
        environment: Default::default(),
    });
    let settings = PlacementSettings {
        reconnect_delay: Duration::from_millis(100),
        stop_grace: Duration::from_secs(5),
        stream_window: NonZeroUsize::new(256).expect("a positive window"),
        interval_window: Duration::from_millis(100),
        interval_lag: Default::default(),
    };

    let runtime = Runtime::<Station>::start((), ()).await?;
    let plugin = runtime.attach_grpc(placement, settings).await?;
    let request = ConvertRequest { celsius: 21.5 };
    let reply = runtime.operations.call_encoded("thermometer.convert", request.encode_to_vec()).await?;
    println!("21.5 °C is {} °F", ConvertResponse::decode(reply.as_slice())?.fahrenheit);

    let stream = runtime.streams.current_publication("thermometer.reading").ok_or("the plugin has no such stream")?;
    let schema = stream.definition().schema().root()?;
    let codec = JsonCodec::new(schema, &Default::default())?;
    let mut readings = stream.watch();
    for _ in 0..2 {
        if let Some(Item::Row(row)) = readings.next().await {
            println!("{}", codec.decode(&row.value.payload)?);
        }
    }
    drop(readings);
    plugin.stop("done").await?;
    runtime.stop().await?;
    Ok(())
}
```

`attach_grpc` starts the program, waits until it is ready and checks what it declares. From then on
`thermometer.convert` is one of the host's own operations, with the same deadlines and retries as any other.

## 3. Run Both

Build the plugin, then give the host the command that starts it:

| Language | Command, from `station` |
| --- | --- |
| Rust | `cargo run -- ../thermometer/target/debug/thermometer` |
| Python | `cargo run -- ../thermometer/.venv/bin/python ../thermometer/thermometer.py` |
| C# | `cargo run -- ../thermometer/bin/Debug/net10.0/thermometer` |
| C++ | `cargo run -- ../thermometer/build/thermometer` |

On Windows, add `.exe` to the program; Python sits in `.venv\Scripts\python.exe`.

```text
21.5 °C is 70.7 °F
{"columns":{"celsius":[20.5]},"count":1,"period_nanos":100000000,"start_unix_nanos":1798548331851762035}
{"columns":{"celsius":[20.5]},"count":1,"period_nanos":100000000,"start_unix_nanos":1798548331951762035}
```

With `DoubleValue`, the column is called `value`. Each line is one **window** of samples: when it started, how far apart the
samples are, and one list per field. Here a window holds a single sample. At a thousand samples a second it would hold a
hundred, in one message.

## 4. Break It

Make the conversion fail, by returning an error or raising an exception, and run the host again. It prints a failure that names
the operation, the plugin and your message. Now end the plugin's process in the middle of a call. The host gets a failure for
that too.

This small host then ends, because `main` returns the error. An application would show it and carry on: its state and its other
plugins are untouched. That is why a plugin has a process of its own.

## Next

- Let the user adjust the plugin: [Add Settings](../guides/plugins/settings.md).
- Sample faster, or several values at once: [Sample on an Interval](../guides/plugins/sample-on-an-interval.md).
- Ship it as a bundle that the host installs: [Manage Installed Plugins](../guides/host/manage-plugins.md).
- Look up your language: [Rust](../guides/sdks/rust.md), [Python](../guides/sdks/python.md), [C#](../guides/sdks/csharp.md),
  [C++](../guides/sdks/cpp.md).
