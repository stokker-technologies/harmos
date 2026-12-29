# Serve Clients

Let another program use your application over the network: a script, a dashboard, a second window. You choose which operations it
sees; everything else stays inside.

This page puts the `meter.read_voltage` operation from [Define an Operation](../work/define-an-operation.md) on a gRPC service.

## 1. Make the Operation Public

```rust
const READ_VOLTAGE: WireDeclaration = WireDeclaration {
    replay: ReplaySafety::Idempotent,
    visibility: Visibility::Public,
    grpc: Some(Grpc::new("bench.host.v1", "Meter", "ReadVoltage")),
    ..WireDeclaration::request::<ReadVoltage>("meter.read_voltage", POLICY)
};
```

The three names are the package, the service and the method. The package ends in `.host.v1`, or a later version: `host` says that
the application answers, not a plugin.

An operation with an output stream becomes a method that streams.

## 2. Start the Server

```rust
use harmos::grpc::Settings;

let server = runtime.grpc().attach(Settings {
    address: ([127, 0, 0, 1], 50051).into(),
    reflection: true,
    ..Settings::default()
}).await?;
```

By default the server listens on this computer only, on a free port that `server.local_addr()` tells you. `reflection` lets tools
such as grpcurl list the services.

To open it to other machines, add encryption and sign-in: see [Allow Remote Access](remote-access.md).

## 3. Give Clients the Contract

Clients in other languages need `.proto` files. Generate them from the operations, for example in a small program that your
build runs:

```rust
let contracts = meter_operations()?.contracts()?;
harmos_packaging::proto::generate(&contracts, Path::new("target/proto"))?;
```

This needs the `generate-proto` feature of [harmos-packaging](manage-plugins.md#3-pack-a-plugin). The result is a folder with
`.proto` files and a `descriptors.bin`:

```proto
service Meter {
  rpc ReadVoltage (.bench.host.v1.MeterMessages.ReadVoltage.Row1) returns (.bench.host.v1.MeterMessages.ReadVoltage.Row2);
}
```

The messages get neutral names, because Rust type names are not part of the contract. If clients should see your own names, write
the `.proto` file first and generate the Rust types from it, as the
[Schematic Editor](../../../examples/schematic/proto/schematic/host/v1/schematic.proto) does.

## 4. Call It

Any gRPC tool can use it, here [grpcurl](https://github.com/fullstorydev/grpcurl):

```sh
grpcurl -plaintext -d '{"channel": 1}' localhost:50051 bench.host.v1.Meter/ReadVoltage
```

For a client that looks written by hand, with the errors and streams of the SDK, generate one from `descriptors.bin` with the
[command line tool](../../reference/command-line.md).

## Check Who Is Calling

An **authenticator** looks at each call before the operation sees it. This one accepts a fixed token:

```rust
use harmos::grpc::authentication::{Authenticate, Authentication, Authenticator, bearer};
use harmos::grpc::middleware::Invocation;

struct Operator {
    name: String,
}

struct Tokens;

impl Authenticator for Tokens {
    type Principal = Operator;

    fn authenticate<'a>(&'a self, call: &'a Invocation) -> Authentication<'a, Operator> {
        Box::pin(async move {
            match bearer(call.metadata()) {
                Some("bench-token") => Ok(Operator { name: "Alice".into() }),
                _ => Err(harmos::Error::Unauthenticated),
            }
        })
    }
}

runtime.grpc().register_middleware(Arc::new(Authenticate::new(Arc::new(Tokens))))?;
```

Register it before you attach the server. Whatever the authenticator returns travels with the call. Implement `Middleware`
yourself to decide per operation who may call it, and return `Error::PermissionDenied` to refuse.

## Serve a Web Page

Browsers cannot speak gRPC directly. Set `web` to allow gRPC-Web, with the addresses of the pages that may call you:

```rust
web: Some(GrpcWebSettings {
    origins: vec!["https://bench.example.com".into()],
    request_headers: Vec::new(),
    response_headers: Vec::new(),
    preflight_max_age: Duration::from_secs(600),
}),
```

## Limits

`Settings` also holds how many connections and calls are allowed at once, how long a request may take and how large a message may
be. The defaults are 64 connections with 32 calls each, 60 seconds and 8 MiB.
