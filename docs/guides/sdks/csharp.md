# Write a Plugin in C#

What you need beyond [the tutorial](../../tutorials/first-plugin.md): messages, errors, calls to others, and state that survives a
crash. [C# API](../../reference/csharp.md) lists everything.

## Set Up

The library targets .NET 10 and is not on NuGet yet. Clone the repository next to your project and reference it:

```sh
dotnet new console -o thermometer
cd thermometer
dotnet add reference ../harmos/sdk/csharp/src/Harmos/Harmos.csproj
```

## Describe Messages

Messages are Protobuf classes. Use a ready one such as `DoubleValue`, or write a `.proto` file and let the build generate the
classes:

```xml
<ItemGroup>
  <PackageReference Include="Grpc.Tools" Version="2.86.0" PrivateAssets="all" />
  <Protobuf Include="thermometer.proto" GrpcServices="None" />
</ItemGroup>
```

## Report an Error

Any exception becomes a permanent failure with its text. To tell the caller more, throw an `OperationException`:

```csharp
throw new OperationException(new Failure
{
  Classification = Classification.Transient,
  Code = "sensor_busy",
  Message = "the sensor is measuring",
  Action = "try again in a second",
});
```

A transient failure may be retried by the host. To translate the exceptions of a library, set `FailureMapper` on the plugin.

## Call the Host or Another Plugin

By name, with JSON:

```csharp
var reply = await context.Operation("meter.read_voltage", new { channel = 1 });
```

Or typed, which is checked when the plugin starts. Register the operation without a handler to say that you need it:

```csharp
var readVoltage = new Operation<ReadVoltage, Voltage>("meter.read_voltage", Visibility.Public);
ctx.Register(readVoltage);

var voltage = await context.Operation(readVoltage, new ReadVoltage { Channel = 1 });
```

Wait with `context.Host.Time.Sleep` instead of `Task.Delay`, so that a test can control the time. Register
`HostOperation.TimeSleep` for that. Pass `context.CancellationToken` to everything else that waits.

## Run One Thing at a Time

A device that takes one command at a time gets a lane:

```csharp
var sensor = Lane.Serial("sensor");
var calibrate = new Operation<Calibrate, Calibrated>("thermometer.calibrate", Visibility.Public, lane: sensor, replaySafe: true);
var plugin = new Plugin("thermometer", "0.1.0", Register) { Lanes = [sensor] };
```

`replaySafe` says that the host may repeat the operation after a lost connection.

## Keep State

Remember something across a crash, such as an output you switched on and must switch off again. Register
`HostOperation.PluginsStateGet` and `HostOperation.PluginsStatePut`:

```csharp
var saved = await context.State.Get();
await context.State.Put(saved.Revision, session.ToByteString());
```

`Put` returns once the host has saved it. Save before you touch the device, then you can always clean up. This needs a host with a
[plugin manager](../host/manage-plugins.md).

## Clean Up

```csharp
var plugin = new Plugin("thermometer", "0.1.0", Register) { OnStop = [() => port.CloseAsync()] };
```

The host waits for these functions before it ends the process.

## Test It Alone

`plugin.Declarations()` checks everything you registered without starting anything, which makes a good first test. To call the
plugin in a test, start the [host of the tutorial](../../tutorials/first-plugin.md#2-create-the-host).
