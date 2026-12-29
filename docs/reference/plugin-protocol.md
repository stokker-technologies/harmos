# Plugin Protocol

What travels between a host and a plugin. The SDKs do all of this for you. Read on if you write an SDK for another language, or
want to see what a connection does.

The binding text is in the repository: [instance.proto](../../proto/harmos/plugin/v1/instance.proto) holds the messages, and
[behaviour.md](../../proto/harmos/plugin/v1/behaviour.md) the numbered rules both sides must follow.

## Connection

Plain gRPC over HTTP/2, without TLS or sign-in. The plugin is the server and the host is the client.

A managed plugin gets two environment variables from the host:

| Variable | Holds |
| --- | --- |
| `HARMOS_HOST_ENDPOINT` | The address where the host waits for the plugin |
| `HARMOS_LAUNCH_TOKEN` | A secret that works once |

The plugin opens a port on the local computer, starts serving, and calls `harmos.plugin.v1.Launches/Announce` at that address,
with the token and its own address. A remote plugin skips this: it serves at an address that the host was given.

## The Service

A plugin serves `harmos.plugin.v1.Instance`:

| Method | When | What it does |
| --- | --- | --- |
| `Get` | First, once per connection | Says who the plugin is and what it offers |
| `Invoke` | Once per attempt of an operation | Carries the request, the answer and everything in between |
| `Samples` | Once per stream that is watched | Carries samples |
| `Stop` | Before the host ends a process it started | Lets the plugin clean up |

## Get

The plugin answers with its name, its version, the time it started, the SDK that built it, the largest message it accepts and its
**declarations**: operations, streams, lanes, settings, requirements and the messages they use.

Everything is checked before the plugin may serve:

- The declarations match their checksum.
- Every message that is mentioned is described.
- No other plugin, nor the host, offers an operation with the same name.
- Requirements that can be met now have the same fingerprint on both sides.

If the start time changed after a reconnect, the process is a new one.

## Invoke

| From the host | From the plugin |
| --- | --- |
| `Request`: the operation, its data, the attempt, the caller's scope | `Response`: the result or a failure. Ends the call |
| `ChildResponse`: the answer to a call the plugin made | `ChildRequest`: call an operation of the host or another plugin |
| `Cancel`: stop, with a reason | `ChildCancel`: stop such a call |
| `wind_down`: finish at the next good moment | `ChildDemand`: ready for more items of a stream it reads |

Calls that a plugin makes travel inside the call it is serving. That is how the host knows which deadline and which caller they
belong to. Answers may come back in any order, so each has a number.

## Samples

The host opens with the name of a stream.

- **With an interval**: the host sends a `Window`, which is a start, a period and a count. The plugin answers with `SampleBatch`
  parts that hold columns, and marks the last one. Only one window is open at a time.
- **Without an interval**: the plugin sends a `Sample` when it has one, with the device's time if it knows it.
- **Collections**, where one function fills several streams, answer with one `CollectionBatch` per tick.

`CollectionDemand` tells the plugin which streams are being watched. The plugin confirms after its start or stop hook has run.

## Failures

A failure of an operation is an answer, not a transport error. It arrives as a `Failure`:

| Field | Meaning |
| --- | --- |
| `classification` | See below |
| `code` | A stable name for programs, such as `sensor_busy` |
| `message` | What happened |
| `action` | What to do about it |
| `operation`, `plugin` | Where it happened |
| `cause` | The failure behind this one |
| `details`, `diagnostics` | More data, and text for support |
| `retry` | Whether it was tried again, and how often |

| Classification | Meaning |
| --- | --- |
| `PERMANENT` | Another try will not help |
| `TRANSIENT` | Another try may help |
| `CANCELLED` | Somebody stopped it |
| `TIMED_OUT` | The deadline passed |
| `REFUSED` | Not allowed, not available, or built from another version |
| `INVALID` | The request is wrong |

gRPC status codes are only for mistakes in the protocol itself, such as an unknown stream or a frame at the wrong time.

## Fingerprints

A fingerprint is the SHA-256 of an operation's name and the definitions of its request and answer. Comments and file options do
not count, field names and numbers do. behaviour.md gives the exact steps under "Schema Fingerprints".

## Check an Implementation

The conformance tool plays the host and tries every numbered rule against your plugin:

```sh
harmos-conformance --plugin path/to/your-plugin
```

It is attached to each [release](https://github.com/stokker-technologies/harmos/releases). Your plugin has to offer the operations
described under "Fixed Fixture Declarations" in behaviour.md.
