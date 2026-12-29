# Query Transforms

What a query can read and do. For a complete example, see [Save and Query](../guides/storage/save-and-query.md).

Transforms run in the order you list them, and each sees the columns the previous one left. A field is a dotted path:
`payload.offset` for your own, `_storage.position` for Harmos's.

## Sources

| Source | Reads |
| --- | --- |
| `Objects` | Stored objects of one type, latest or all versions |
| `Records` | Records from the state's history |
| `Stream` | Samples of a stream |
| `Files` | Published files and their properties |
| `Schemas` | The stored types |

`merge` joins a stream to the source by time: each row gets the samples that fall into its time range.

## Rows

| Transform | Fields | Result |
| --- | --- | --- |
| `Filter` | `clauses`, each a list of `terms` | Rows that match |
| `Project` | `fields: [{ field, name }]` | Only these columns, under new names |
| `Sort` | `keys: [{ field, descending, nulls_first }]` | Rows in this order |
| `Downsample` | `max_rows`, `algorithm`, `value`, `axis` | Fewer rows, for a plot |

In a filter, all clauses must hold, and a clause holds when any of its terms does. A term compares a field: `Compare` with `Eq`,
`Ne`, `Lt`, `Le`, `Gt` or `Ge`, `In` with a list, or `IsNull`. `negate` turns it around.

`Downsample` offers `Decimate` (every n-th row), `Extrema` (keeps the peaks) and `Lttb` (keeps the shape).

## Columns

| Transform | Fields | Result |
| --- | --- | --- |
| `Scale` | `field`, `name`, `factor` | `field * factor` |
| `Offset` | `field`, `name`, `amount` | `field + amount` |
| `Contains` | `field`, `name`, `value` | Whether a text or list contains the value |

A new `name` adds a column; an existing one replaces it. `Scale` and `Offset` give floating-point numbers. Text comparison is
case-sensitive.

## Statistics

| Transform | Fields | Result |
| --- | --- | --- |
| `Aggregate` | `groups`, `measures: [{ field, statistic, name }]` | One row per group |
| `Histogram` | `field`, `edges` | One row per bin, empty bins included |
| `TimeBuckets` | A `TimeBucketPlan` | Statistics per stretch of time |
| `BoxSummary` | `field`, `max_outliers`, `memory_bytes`, `scratch_bytes` | Quartiles, whiskers and outliers in one row |
| `BucketSummary` | `time`, `position`, `value`, `width_ns`, `max_buckets`, `histogram`, `source_cut`, `prior` | An envelope that can be continued |

Statistics are `Count`, `Sum`, `Mean`, `Median`, `Min`, `Max`, `Rms`, `Std`, `Percentile(p)`, `First` and `Last`.

- Null values and numbers that are not finite do not count.
- `Std` is the standard deviation of the whole population.
- Percentiles interpolate between the two nearest values.
- `First` and `Last` follow the order of the rows, so sort first.
- With no input, `Count` and `Sum` are zero and everything else is null.

`BoxSummary` draws its whiskers at the last values within 1.5 times the distance between the quartiles.

`BucketSummary` keeps at most `max_buckets` buckets. When there would be more, it doubles their width and joins neighbors. The
first row carries a `continuation`; pass it back as `prior` with a later `source_cut` to add only the new rows. That works while
rows are only appended.

## Limits

- `page_size` and `max_bytes` limit one page. Follow `next_page_token` for the rest.
- `BoxSummary` needs the memory you give it. If that is too little, the query is refused; it never returns part of an answer.
- Cancelling the call stops the query.
