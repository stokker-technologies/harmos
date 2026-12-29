# Contributing

How to change Harmos itself. Small fixes are welcome as they are. If you want to change a public API, the protocol or how data
is stored, [open an issue](https://github.com/stokker-technologies/harmos/issues) first, so that we agree on the idea before you
write the code.

## Set Up

Install [mise](https://mise.jdx.dev). It installs everything else in the right version:

```sh
git clone https://github.com/stokker-technologies/harmos.git
cd harmos
mise trust
mise install --locked
mise run prepare
```

This works on Linux and Windows. To work on the C++ SDK, you also need a C++20 compiler, and these two steps:

```sh
mise -C sdk/cpp install --locked
mise -C sdk/cpp run prepare
```

## Find Your Way

- [Architecture](../explanation/architecture.md) shows which crate does what.
- [Design Rules](../reference/design-rules.md) are the things that must stay true.
- [Repository Tooling](../reference/repository-tooling.md) lists the folders and tasks.

## Try a Change

Build and test only what you work on. It takes seconds instead of many minutes:

```sh
mise run build -- --package harmos-domain --check
mise run test -- --package harmos-domain
mise run test -- --package harmos-storage --target integration --story manager::files
```

`--story` picks a module, `--exact` a single test. For the other languages:

```sh
mise run test -- --language python
mise run test -- --language csharp
```

If you changed a file in `proto/`, write the bindings again and commit them with it:

```sh
mise run generate
```

Then check format and lint:

```sh
mise run check -- --language rust
```

## Write a Test

A test describes something a user does and what should come of it. Use the clock of the test instead of waiting, and never
measure how long something took: that belongs in a benchmark. To test an error on the way to storage, use the memory backend,
which can fail on request.

## Change the Documentation

The pages are plain Markdown in `docs/`. This shows them as you write:

```sh
mise run prepare -- --docs-only
mise run docs:serve
```

Decide first what the reader wants. To learn by doing, they need a tutorial. To get something done, a guide. To look something up,
the reference. To understand, an explanation. Keep each page to one of these, and run the examples you add.

## Open a Pull Request

1. Name the branch after the change: `fix/undo-after-restart`.
2. Give the pull request a [Conventional Commits](https://www.conventionalcommits.org) title: `fix(state): keep undo after a restart`.
   It becomes the entry in the changelog.
3. Target `dev`. Say what was wrong, what happens now and what you ran to check it.

All commits must be yours, without `Co-authored-by` lines. CI runs the tests that your change affects, and it can be merged when
`Check / CI / Required` is green.

Your contribution is published under the [Apache-2.0 license](../../LICENSE).

## Report a Problem

A good [issue](https://github.com/stokker-technologies/harmos/issues) has the version, the operating system, a small program that
shows the problem, what you expected and what happened. Remove private data from logs.

If it is about security, do not open an issue. Follow the [security policy](../../.github/SECURITY.md).
