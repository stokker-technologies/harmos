# Plugins

Why plugins are separate programs, and what the host and the plugin agree on.

## A Program of Its Own

The simplest plugin is a library loaded into the application. It is also the most dangerous one. A crash in a vendor's driver
takes the document with it, and every plugin must be built with the same compiler and versions as the host.

A Harmos plugin runs as its own process and speaks [gRPC](https://grpc.io) with the host. A crash ends the plugin only. It can be
written in Rust, Python, C# or C++, whichever the instrument's vendor supports. The cost is a message between processes for every
call. For work that takes a millisecond or more, you will not notice, and [windows](streams.md#the-host-keeps-the-clock) keep fast
streams cheap.

| It runs | Started by | Good for |
| --- | --- | --- |
| As a program on this computer | The host | Drivers, most plugins |
| As a program somewhere else | Somebody else | An instrument attached to another machine |
| As WebAssembly inside the host | The host | Calculations from people you do not trust |

A WebAssembly plugin can reach only what the host gives it. It cannot open files or talk to devices, and it cannot stream.

## The Declaration Comes First

Before a plugin does anything, it says what it is: its name and version, the operations and streams it offers with their messages,
its settings, and what it needs from others.

A plugin starts in these steps:

1. The host starts the program.
2. The plugin says at which address it listens.
3. The host connects and asks who it is.
4. The plugin answers with its declaration.
5. The host checks it.
6. The plugin initializes, for example by opening its device.
7. Its operations and streams can be used.

Step 5 covers everything before anyone can call the plugin. Are two plugins offering the same operation? Does a requirement match
what the other side offers? A mistake is found here, with a clear message, and not an hour later in the middle of a measurement.

Every operation has a **fingerprint**, computed from its name and its messages. If host and plugin were built from different
versions of a message, their fingerprints differ and the plugin is refused. The alternative would be a number that quietly ends
up in the wrong field.

## Everything Goes Through the Host

A plugin may use operations of the host and of other plugins, but it never connects to another plugin. It asks the host, and the
host calls. Deadlines, visibility, cancellation and errors work the same way for everyone, and a plugin does not need to know
who provides what or whether it was restarted.

The order in which plugins start does not matter. A call to an operation that nobody offers yet fails with an error that says so.

## Stopping

Stopping has steps, each with a time limit. The host ends the streams, cancels what is running and asks the plugin to finish. The
plugin runs its clean-up, for example to switch an output off, and exits. If it does not, the host ends the process.

A plugin that crashes gets no such chance. If a device must be left in a safe state, let the plugin
[remember what it did](../guides/sdks/rust.md#keep-state) and put it right at the next start.

## Installed Plugins

The host can attach a plugin directly, which suits an application that always runs the same ones. When users install plugins
themselves, a [plugin manager](../guides/host/manage-plugins.md) adds what that takes: bundles with checksums, settings,
switching on and off, and starting again after a crash.

The manager keeps no list on disk. Your application already stores its data somewhere, and a second place that disagrees with the
first helps nobody.

## Next

- [Write Your First Plugin](../tutorials/first-plugin.md)
- [Plugin Protocol](../reference/plugin-protocol.md), for the messages behind this page
