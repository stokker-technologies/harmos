# Repository Tooling

The tasks and folders of the Harmos repository. To get started, see [Contributing](../guides/contributing.md).

## Folders

| Folder | Holds |
| --- | --- |
| `crates/` | The Rust library crates and the `harmos` command. See [Architecture](../explanation/architecture.md#the-crates) |
| `sdk/` | The SDKs for Rust, Python, C# and C++ |
| `proto/` | The protocol, the source of all bindings |
| `examples/schematic/` | A complete application with two plugins, as a workspace of its own |
| `docs/`, `sites/docs/` | These pages, and the website that shows them |
| `benches/` | Benchmarks across crates. Others are next to the code they measure |
| `tools/packaging/` | `harmos-packaging`: bundles, WebAssembly components, generators |
| `tools/conformance/` | The tool that checks SDKs against the protocol |
| `tools/python/` | The code behind the tasks below |
| `tools/config/`, `tools/project.toml` | Settings for tools, tests, CI and releases |

## Tasks

`mise tasks` lists them all. Arguments go after `--`.

| Task | What it does | Useful arguments |
| --- | --- | --- |
| `prepare` | Installs what the other tasks need | `--docs-only` |
| `build` | Builds | `--language`, `--package`, `--lib`, `--check`, `--artifact` |
| `test` | Tests | `--language`, `--layer`, `--package`, `--target`, `--exact`, `--story`, `--paths` |
| `check` | Checks format, lint and repository rules | `--language`, `--repository`, `--generated` |
| `lint`, `format` | One of these alone | `--language`, `--extended` |
| `generate` | Writes the bindings again after a change in `proto/` | `--language`, `--check` |
| `bench` | Runs benchmarks and compares them with `dev` | `--tier`, `--filter` |
| `audit` | Checks the locked dependencies for known vulnerabilities | `--record` |
| `package` | Builds packages | `--language`, `--profile` |
| `docs:serve`, `docs:build` | Shows or builds this website | `--release`, `--archive` |

`--artifact` is `product`, `tests`, `bench` or `fixtures`. Integration, acceptance and system tests need the fixtures first:

```sh
mise run build
mise run build -- --artifact tests
mise run build -- --artifact fixtures
```

## Test Layers

| Layer | Tests | Needs |
| --- | --- | --- |
| `unit` | One module | Nothing |
| `integration` | Several modules, or a crate from outside | Fixtures |
| `acceptance` | A feature with real files, compilers and processes | Fixtures |
| `system` | Complete programs working together | Fixtures |

Each layer has a time limit in `tools/project.toml`. It is there to end a test that hangs, not to measure speed.

## Workflows

| Workflow | Runs | Does |
| --- | --- | --- |
| `CI` | On pull requests and `dev` | Checks and tests what the change affects |
| `Nightly` | Every four hours, if `dev` changed | Everything, with coverage and benchmarks, and publishes a nightly build. The dependency audit runs every time |
| `Release` | When a maintainer starts it | Prepares, tags and publishes a version |

`Check / CI / Required` sums up a pull request. A change that touches only documentation runs only the documentation jobs.

## Releases

1. A maintainer starts the `Release` workflow. It opens a pull request with the new version and the changelog.
2. When that is merged and its checks have passed, the workflow sets the tag.
3. The tag builds everything again, publishes the crates and the Python package, and attaches the downloads to a GitHub release.

`mise run release:rehearse` tries this without publishing.

A known vulnerability in a dependency stops a release, unless `tools/config/audit-exceptions.toml` accepts it with a reason, an
owner and an end date.

A release may not depend on crates from Git. `dev` may.

## Documentation Site

The website is made of the Markdown files in `docs/`. The first heading is the title, and `sites/docs/astro.config.ts` holds the
menu. The pages under Reference / Operations come from the comments in `proto/`.

- Next to each other, code blocks in different SDK languages become tabs.
- A code block marked `d2` becomes a diagram.
- `docs:build` fails if a link or a heading it points to does not exist.
