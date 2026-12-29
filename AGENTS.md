# Project Guidance

## Configuration Policy

- Consumers own storage budgets, admission limits, concurrency and response batch sizes; Harmos owns protocol constants and correctness constraints.

## API Style

- Build public APIs, in every language and SDK, as standalone values composed together: constructors or initializers with named fields, with collections passed in. Never use fluent setter chains or builders nested inside one another.
- Keep one way to write each thing; do not offer a chained form beside the composed one.
- Methods that derive a new value from an existing one (such as an expression transform) are fine; methods that fill in a value under construction are not.

```python
# Avoid: nested, chained builders
Section("Supply").plot(time_series(voltage).trace(Trace(current).axis(TraceAxis.RIGHT)).label("Supply Rails"))

# Prefer: standalone values, then compose them
current = Trace(PSU.field("output_current"), axis=TraceAxis.RIGHT)
rails = TimeSeries("Supply Rails", traces=[Trace(voltage), current])
supply = Section("Supply", cards=[rails])
```

## Documentation

- Start at `README.md` and `docs/index.md`; it links the guides, reference and explanation pages in `docs/`.
- Read `docs/explanation/architecture.md` and `docs/reference/design-rules.md` before proposing architecture, protocol or public API changes. The owner writes the documentation; report documentation impact instead of editing `docs/`.
- Keep documentation in `docs/` and refer to code by path. Do not add `AGENTS.md`, `CLAUDE.md` or other Markdown notes inside code directories.

## Validation

- Run targeted tasks locally. Hosted CI and Nightly provide full validation.
