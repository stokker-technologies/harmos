# Storage

What Harmos stores, what it promises about it, and why you bring the database.

## Four Kinds of Data

| | Changes after writing | Example |
| --- | --- | --- |
| Object | Yes: a new version for the same key | The calibration of an instrument |
| Record | No | An entry in a log of measurements |
| Sample | No | One row of a stream |
| File | No, once it is published | A waveform, a report |

The [state's history](state-and-history.md) is stored too, but separately. It has its own backend and its own rules, because
recovery needs every change and nothing else.

## Saved Means Saved

Writing goes through a queue that groups small writes into larger ones. So there are two answers to "is it written?":

- **Accepted**: Harmos has it and will write it. A crash can still lose it.
- **Saved**: the backend has confirmed it.

Reads see saved data only. A value that you read will still be there after a crash. The other side of that promise is that your
own write may not show up at once. `flush` waits until everything accepted so far is saved.

## A Read Stands Still

A query over a million rows takes several pages, and measurements keep arriving meanwhile. If each page showed the newest data,
rows would appear twice or not at all.

So a query is tied to a moment, the **cut**. Every page shows the data as it was then. The answer says which cut it used; send it
back with the next page, or later, to see the same thing again.

## Bring the Work to the Data

A plot is two thousand pixels wide. Sending it ten million samples wastes everybody's time. A Harmos query carries a list of
transforms, such as filter, scale, group and thin out, which run next to the data. Only the result travels.

Results are [Apache Arrow](https://arrow.apache.org) columns. That suits numbers, and the tools that read them.

## Harmos Does Not Choose a Database

Some products need one file that a user can copy. Others already run a server. So Harmos defines what a backend must do and ships
one that keeps everything in memory. For lasting data, the application [provides its own](../guides/storage/storage-backends.md).

The line between them is drawn on purpose. The backend stores, reads and guarantees that a batch is written whole or not at all.
Queues, retries, budgets and queries are above it, once, for every backend.

## When a Write Is Refused

Two people edit the same object. Whoever saves last would silently overwrite the other. Harmos lets a write say which version it
started from, and refuses it if there is a newer one. The program reads again and decides.

A write can also fail in a way that leaves the caller unsure: the connection breaks before the answer. Each write therefore has
a request identifier. Sending the same request again returns the first answer instead of writing twice. The backend remembers a
limited number of them, as many as you allow.

## Old Formats

Two things can change between releases: your types, and the way a backend lays out its files. They have separate versions.
[Types](../guides/state/define-changes.md#change-a-stored-type) are converted while reading. The layout is upgraded by the
backend when it opens. In both cases Harmos refuses what it does not understand and leaves it untouched. It never starts over
with an empty store.
