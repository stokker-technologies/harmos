# Write a Plugin in C++

What you need beyond [the tutorial](../../tutorials/first-plugin.md): messages, errors, calls to others, and state that survives a
crash. [C++ API](../../reference/cpp.md) lists everything.

## Set Up

The library needs C++20 and is not in a package registry yet, so
[build and install it from the repository](../../getting-started/installation.md#c-and-c) first. Then link it with CMake:

```cmake
find_package(Harmos CONFIG REQUIRED)
add_executable(thermometer main.cpp)
target_link_libraries(thermometer PRIVATE Harmos::Cpp)
```

Add the folder where you installed it to `CMAKE_PREFIX_PATH`. Harmos needs Protobuf, gRPC and OpenSSL. Take them from the vcpkg
that `prepare` set up: other versions may not fit the generated code.

## Describe Messages

Messages are Protobuf classes. Use a ready one such as `DoubleValue`, or write a `.proto` file and generate the classes with
`protobuf_generate` in CMake.

## Report an Error

Any exception becomes a permanent failure with its text. To tell the caller more, throw an `OperationError`:

```cpp
harmos::model::Failure failure;
failure.set_classification(harmos::CLASSIFICATION_TRANSIENT);
failure.set_code("sensor_busy");
failure.set_message("the sensor is measuring");
failure.set_action("try again in a second");
throw harmos::OperationError(failure);
```

A transient failure may be retried by the host. To translate the exceptions of a library, set `.failure_mapper` in the plugin's
options.

## Call the Host or Another Plugin

Describe the operation without a handler, and declare that you need it:

```cpp
const Operation<ReadVoltage, Voltage> read_voltage("meter.read_voltage", harmos::VISIBILITY_PUBLIC);

ctx.add(Dependency<Operation<ReadVoltage, Voltage>>{read_voltage});

ReadVoltage request;
request.set_channel(1);
const Voltage voltage = context.operation(read_voltage, request).get();
```

`operation` returns at once and `get` waits, so you can start several calls and then collect the answers.

Wait with `context.sleep` instead of `std::this_thread::sleep_for`, so that a test can control the time. Add
`HostOperation::TimeSleep` for that.

## Run One Thing at a Time

A device that takes one command at a time gets a lane:

```cpp
const auto sensor = Lane::serial("sensor");
const Operation<Calibrate, Calibrated> calibrate("thermometer.calibrate", harmos::VISIBILITY_PUBLIC, run_calibration,
                                                 {.lane = sensor, .replay_safe = true});
Plugin plugin("thermometer", "0.1.0", catalog, {.lanes = {sensor}});
```

`replay_safe` says that the host may repeat the operation after a lost connection.

Handlers run on several threads. Protect what they share, or keep it in one serial lane.

## Keep State

Remember something across a crash, such as an output you switched on and must switch off again. Add
`HostOperation::PluginsStateGet` and `HostOperation::PluginsStatePut`:

```cpp
const auto saved = context.state().get();
context.state().put(saved.revision(), session.SerializeAsString());
```

`put` returns once the host has saved it. Save before you touch the device, then you can always clean up. This needs a host with a
[plugin manager](../host/manage-plugins.md).

## Clean Up

```cpp
Plugin plugin("thermometer", "0.1.0", catalog, {.on_stop = {[] { close_port(); }}});
```

The host waits for these functions before it ends the process.

## Test It Alone

Constructing the `Plugin` checks everything you registered, and `declarations()` shows it. Neither starts anything, which makes a
good first test. To call the plugin in a test, start the
[host of the tutorial](../../tutorials/first-plugin.md#2-create-the-host).
