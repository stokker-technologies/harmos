# Operations

Why work in Harmos is declared up front, and what the runtime does with the declaration.

## A Function Is Not Enough

Reading a voltage could be a plain async function. In a real application, questions follow. How long may it take? May it be tried
again? What if two callers want the instrument at once? What happens to it when the user closes the window?

When each caller answers these questions for itself, they answer differently. An **operation** answers them once, where the work
is defined. Callers give a request and get an answer or an error.

```d2 title="From Call to Answer" pad=16
direction: right
call: Call
admit: "Known, allowed, not too much"
lane: "Wait for the lane"
attempt: "Try"
answer: Answer
call -> admit
admit -> lane
lane -> attempt
attempt -> lane: "try again"
attempt -> answer
```

## Three Words

- The **operation** is what was declared: its name, messages and policy.
- An **invocation** is one call of it.
- An **attempt** is one try. An invocation has several if the policy allows it.

The caller sees the invocation. Handlers and logs also see the attempt.

## Trying Again Has to Be Safe

"The meter did not answer" can mean that the command never arrived. It can also mean that it arrived, ran, and the answer was
lost. From outside, both look the same.

For a read that makes no difference. For "switch the relay" it does. Only the author knows, so Harmos retries an operation only if
it is declared safe to repeat, and refuses a retry policy on one that is not. If neither the author nor the caller said anything,
there is one try.

## Lanes

A **lane** is a queue with a width. Work in a serial lane runs one after the other, in the order it came. An instrument that takes
one command at a time gets its own serial lane, and no caller needs a lock.

Lanes are independent, so a slow instrument does not hold up a fast one. An operation that waits for another in the same serial
lane would wait forever; Harmos sees the circle and refuses the call.

## Calls Form a Tree

When an operation calls another, the second belongs to the first. If the caller goes away or cancels, the whole tree stops, and
nothing is left running that nobody waits for.

Cancelling is a request. The handler learns of it, has a moment to leave the instrument in a safe state, and is then ended.
Harmos also knows a gentler form, **stop**, for work that produces results as it goes: it finishes at the next good moment and
returns what it has. See [Stream Results and Cancel](../guides/work/stream-results.md).

## Errors Say What to Do

An error across a program boundary is easily reduced to a line of text. Harmos keeps its parts: what kind it was, a stable code
for programs, a message for people, and an action, which is what the reader can do about it. It also keeps the cause, through
every operation and plugin it passed.

The kind decides whether another try makes sense. The action is what your interface should show.

## Who May Call

| Visibility | Who may call it |
| --- | --- |
| Private | Only the plugin that defines it. The host never hears of it |
| Protected | Also the host |
| Public | Also other plugins, and clients if it has a gRPC method |

There is no default for a plugin's operation. The author has to choose, because making something public is a promise that is
hard to take back.

## Next

- [Define an Operation](../guides/work/define-an-operation.md)
- [Operation Policies](../reference/operation-policies.md)
