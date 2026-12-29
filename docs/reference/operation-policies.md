# Operation Policies

What an operation may cost and when Harmos tries again. For how to use them, see
[Define an Operation](../guides/work/define-an-operation.md).

## OperationPolicy

| Field | Meaning |
| --- | --- |
| `timeout` | How long the operation may take, all tries together. With a stream: the longest silence between two items |
| `attempt_timeout` | How long one try may take. Does not apply to an operation with a stream |
| `cancellation_timeout` | How long a cancelled handler gets to clean up. Zero stops it at once |
| `retries` | `RetryPolicy::Never`, or `RetryPolicy::OnTransient { total_attempts, backoff }` |

Both deadlines must be positive. `total_attempts` counts the first try, so it is at least 2.

## Backoff

| Value | Wait before the next try |
| --- | --- |
| `Backoff::Fixed { delay, jitter }` | Always `delay` |
| `Backoff::Exponential { initial, maximum, jitter }` | `initial`, then twice as long each time, up to `maximum` |

`Jitter::Deterministic` adds up to a quarter to each wait, so that many callers do not return at the same moment. The amount
depends on the invocation and the try, so a simulation repeats it exactly.

## When Harmos Retries

All of these must hold:

1. The policy has tries left, and time.
2. The operation declares that repeating it is safe.
3. The failure could go away by itself.

| `ReplaySafety` | Meaning | Retried |
| --- | --- | --- |
| `Unknown` | The default: nobody said | Never; a policy with retries is refused |
| `Idempotent` | Doing it twice gives the same result | Yes |
| `Deduplicated` | The receiver recognizes a repeated request | Yes |

| `FailureKind` | Meaning | Retried |
| --- | --- | --- |
| `Transient` | Busy, or did not answer | Yes |
| `Ambiguous` | It may have happened or not, such as after a lost connection | Yes |
| `Invalid` | The request is wrong | No |
| `Unauthorized` | The caller may not do this | No |
| `Permanent` | Another try will not help | No |
| `Cancelled` | Somebody stopped it | No |

## ServicePolicy

For [services](../guides/work/publish-live-data.md#2-publish-from-a-service), which run until the application stops:

| Field | Default |
| --- | --- |
| `stop_timeout` | 5 s |
| `restart` | `RestartPolicy::OnFailure` with the three values below, or `RestartPolicy::Never` |
| `credit` | 3 restarts |
| `sustained_health` | 250 ms of running well gives the credit back |
| `backoff` | 10 ms, doubling up to 5 s |

## Change a Policy

| For | Use |
| --- | --- |
| One call | `.retry(..)` on the call, or a `CallOptions { policy }` value in the call context |
| Storage | `StorageSettings.policy` |
| Starting a plugin | `GrpcPluginSettings.policy.load`, set with `setup.settings().grpc_plugin_settings(..)` |

A call's own policy applies to that call only. Operations it calls keep theirs.
