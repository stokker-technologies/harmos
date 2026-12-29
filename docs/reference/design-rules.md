# Design Rules

What must stay true when Harmos changes. If a change breaks one of these, the rule comes up for discussion first, not the code.
[Architecture](../explanation/architecture.md) explains the ideas behind them.

## Boundaries

1. **Host and plugin packages.** `harmos.host.v1` runs on the host and `harmos.plugin.v1` on a plugin. `harmos.model.v1` holds
   shared messages and has no operations. Each method declares who may call it.
2. **Visibility is checked first.** The host refuses a private operation, and one without a visibility, before it looks for who
   provides it. A matching fingerprint is not a permission.
3. **Private stays inside.** A private operation never leaves its plugin's process and is not in its declaration. The SDK still
   applies its policy.
4. **Plugins meet through the host.** A plugin calls another only through the host, which passes on scope, failures and
   cancellation.
5. **Dependencies point down.** `harmos-runtime` → `harmos-operations` → `harmos-storage` → `harmos-query` → `harmos-domain` →
   `harmos-protocol`. An SDK never needs the runtime.
6. **One manager per living thing.** No second registry, scheduler or upload queue beside the manager that owns it.
7. **The product decides.** Harmos has no opinion on users, databases, installation or the user interface. The consumer sets
   budgets, admission, concurrency and page sizes; Harmos sets what is needed to be correct.

## Operations

8. **One request, one answer.** An operation of a plugin has one final answer per attempt. Streams are a separate thing, not a
second    form of the same method. 9. **Stop and cancel differ.** Cancel interrupts. Stop ends at the next safe moment and
returns a result. 10. **The operation owns its policy.** A caller may override one call. Nobody raises a deadline to make a test
pass. 11. **Retries need a promise.** An operation is repeated only if it is declared safe to repeat. 12. **Scope is not
permission.** The scope of a call is passed on unchanged. Harmos never reads it. 13. **One way to name methods.** A service is
named after a resource. Its methods are `Get`, `List`, `Watch`, `Set`, `Create`,     `Delete` and `Append`; other verbs need a
reason. Messages are called `<Service><Method>Request` and `<Service><Method>Response`.     `Set` replaces the whole value and
names the revision it expects.

## State and Storage

14. **Never reset silently.** Damaged or unknown data is refused and left as it is. Only the application decides to start over.
15. **Accepted is not saved.** An answer says which of the two it means. Nothing calls data saved before the backend has confirmed it.
16. **Reads belong to a position.** Every answer says which one it used, and the same position gives the same answer.
17. **A repeated request gives the first answer.** The same request identifier with other content is refused.
18. **One writer per file.** A new writer locks out the old one. Unfinished files are neither published nor deleted on their own.
19. **Snapshots are whole.** Journal entries go only after the snapshot that covers them is saved. Undo history and receipts are part
    of it.
20. **History outlives code.** What a plugin wrote stays readable, with its own definitions, after the plugin changed or was removed.

## Plugins and Streams

21. **Check before use.** Checksum, messages, fingerprints and requirements are checked before anyone can call a plugin. If two offer
    the same operation, it is refused; the first one to arrive does not win.
22. **A row keeps its meaning.** A stream with other rows is another revision. Readers keep the one they started with.
23. **The host owns time.** Waiting and sampling use the host's clock. While work is running, virtual time does not move on.

## SDKs

24. **One package per language**, with the same concepts under the names that fit the language.
25. **Values, not builders.** Constructors with named fields, and collections passed in. No chains of setters, and one way to write
    each thing.
26. **Generated code is generated.** Change the generator, not its output.

## Tests

27. **Tests control time.** No test depends on how fast the computer is. Speed is measured by benchmarks.
28. **A test fails when behavior breaks**, not when a sentence or a constant changes.
