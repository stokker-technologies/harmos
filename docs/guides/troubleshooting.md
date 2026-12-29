# Troubleshooting

Find the message you see, then what to do about it. Every Harmos error says what failed; most also say what to try.

## Get More Detail

- **Turn on the log.** Harmos writes to [`tracing`](https://docs.rs/tracing). With `tracing-subscriber` and its `env-filter` feature, run your application
  with `RUST_LOG=harmos=debug`.
- **Print the whole error.** An error has a cause behind it. `eprintln!("{error:?}")` shows both.
- **Read what the plugin wrote.** If a plugin could not start, its last output is in the `diagnostics` field of the error.

## The Application Does Not Start

| Message or symptom | What to do |
| --- | --- |
| A change has no undo | Every change needs an inverse or a barrier. See [Say How to Undo It](state/define-changes.md#say-how-to-undo-it) |
| `stored definition … has incompatible shape revision` | A stored type has changed. [Upgrade the old shape](state/define-changes.md#change-a-stored-type), or start with an empty store |
| `Call retries require declared replay safety` | The policy has retries, but the operation does not say that repeating it is safe. Set `replay`, or use `RetryPolicy::Never` |
| `two stream definitions share the id` | Give each stream its own name |
| `Register Guest Plugin: configure and start the plugin entry manager` | WebAssembly plugins need a [plugin manager](plugins/webassembly.md#4-load-it-in-the-host) |
| `encoded preparation requires an explicit preparation budget` | Set `preparation_bytes` in the [operation settings](plugins/webassembly.md#4-load-it-in-the-host) |

## A Plugin Does Not Start

| Message or symptom | What to do |
| --- | --- |
| `program … is missing; install … and make it available on PATH` | Give the full path, or install the program |
| `program … requires a shell` | A script such as `.cmd` cannot be started directly. Start its interpreter, for example `python` with the script as an argument |
| `process … exited with … before announcing its address` | The plugin crashed. Read `diagnostics` |
| `the plugin did not load within …` | It starts, but takes too long. Look at what it does at the start. If it needs the time, raise `GrpcPluginSettings.policy.load` |
| It never becomes ready and there is no error | Does it read [settings](plugins/settings.md#4-run-it-under-a-plugin-manager) or saved state? Then the host needs a plugin manager |
| `The Plugin Was Built Against a Different Host Version` | Build both with the same version of Harmos |
| `… Was Built Against a Different Declaration Than Plugin …` | Two plugins disagree about a message. Build both from the same definition |

## An Operation Fails

| Message or symptom | What to do |
| --- | --- |
| `exceeded its … s deadline (configured by …)` | The message names the setting. Raise it if the work needs longer |
| The kind is `refused` | Nobody offers the operation, or the caller may not use it. Check its name, its [visibility](../explanation/operations.md#who-may-call) and that its plugin is ready |
| `operation child lane … would cycle with held lane …` | An operation waits for one in its own lane. [Give them different lanes](work/define-an-operation.md#call-other-operations) |
| `caller is not permitted to perform this action` | The [authenticator or middleware](host/serve-clients.md#check-who-is-calling) refused |
| It is not tried again | It is not declared safe to repeat, or its error was not `Transient`. See [When Harmos Retries](../reference/operation-policies.md#when-harmos-retries) |

## Data Is Missing

| Message or symptom | What to do |
| --- | --- |
| A stream shows gaps | The reader is slower than the stream. Do less per row, or keep more rows with a larger window |
| A stream shows nothing | Measuring starts when somebody watches. Keep the watch alive |
| `stream … fell … behind its window end` | The plugin samples too slowly. Lower the rate, or [read whole windows](plugins/sample-on-an-interval.md#read-a-whole-window-at-once) |
| `the shared plugin publication pool … full` | Storage cannot keep up. Lower the rate, or make the windows shorter |
| `stream … needs at least … bytes for one window` | One window is too large. Shorten `interval_window` |
| A write does not show up in a query | Queries see saved data. Call `flush` first |
| Undo says there is nothing to undo | Was the change committed with a principal? See [Undo and Redo](state/undo-and-redo.md) |

## Serving Clients

| Message or symptom | What to do |
| --- | --- |
| The server refuses to start with an error about the package name | The Protobuf package has to end in `.host.v1` or a later version |
| A client gets `UNAVAILABLE` | Is the address right? By default the server accepts connections from the same computer only |
| A client gets `UNAUTHENTICATED` | Send a token, or [pair the device](host/remote-access.md) |
| A browser cannot call the server | Turn on [gRPC-Web](host/serve-clients.md#serve-a-web-page) and list the address of the page |

## Ask

If none of this helps, [open an issue](https://github.com/stokker-technologies/harmos/issues) with the version, the operating
system, the smallest program that shows the problem and the log. Check that the log holds nothing private.
