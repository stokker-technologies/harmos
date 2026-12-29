# Streams

How live data moves from an instrument to any number of readers, and what happens when one of them is slow.

## A Window, Not a Queue

A queue between a fast instrument and a slow screen has two bad ends. It grows until the memory is full, or it makes the
instrument wait. Harmos uses a **window**: it keeps the latest rows of each stream, a fixed number of them, and every reader walks
through at its own speed.

```d2 title="One Window, Many Readers" pad=16
direction: right
instrument: Instrument
window: "Window: the latest 256 rows"
plot: Plot
recorder: Recorder
dashboard: Dashboard
instrument -> window
window -> plot
window -> recorder
window -> dashboard
```

Publishing never waits. A reader that falls behind the window has lost rows, and Harmos tells it how many. This is a **gap**. A
plot can leave a hole and a number display can ignore it. What must not happen is that rows go missing and nobody knows, because
the line drawn across the hole would look like a measurement.

## Measuring Only on Demand

Reading an instrument costs time and sometimes disturbs what you measure. So a plugin's stream is active only while somebody
watches it. The first watcher starts the measurement, the last one ends it.

This has a consequence that surprises people at first: a stream that nobody watches records nothing. If you want a record,
[keep a consumer attached](../guides/work/publish-live-data.md#keep-the-rows).

## The Host Keeps the Clock

A plugin that samples "every millisecond" with its own timer drifts, and two plugins drift apart. In Harmos the host decides. It
asks for a window of samples: ten of them, from this moment on, one millisecond apart. The plugin answers with ten values. The
host knows the time of each from its own clock, so readings of different plugins can be compared.

It is also what makes high rates possible. At a million samples per second, one message per sample would keep the computer busy
with messages. One message with ten thousand samples does not.

When the moment of a row is decided by the device, as with an alarm or a trigger, there is nothing to ask for. The plugin then
publishes rows itself, and may add the device's own time to each.

## If a Plugin Cannot Keep Up

A stream promises a rate. If the plugin delivers late for several windows in a row, the host ends the stream with an error that
names it, instead of showing data that gets older and older.
[Placement settings](../guides/host/host-plugins.md#say-how-much-it-may-take) say how much delay is acceptable.

## Streams Are Not Storage

A stream shows what happens now. It has no yesterday, and after a restart it starts empty. To keep rows, a consumer writes them to
[storage](storage.md), and queries read them from there. That separation keeps a slow disk from slowing down the plot.
