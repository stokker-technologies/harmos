# Quickstart

Run Schematic, a small circuit editor built on Harmos. It takes one command per step and no setup beyond Rust.

## 1. Get the Code

```sh
git clone https://github.com/stokker-technologies/harmos.git
cd harmos/examples/schematic
```

## 2. Run It

```sh
cargo build -p schematic-sidecar
cargo run -p schematic-cli
```

The first command builds a plugin, the second the editor that starts it. The first build takes a few minutes. The editor then
prints:

```text
Placed R1 and U1, connected POWER, moved R1
Validation: 0 diagnostics
Applied route: [Point { x: 20, y: 20 }, Point { x: 60, y: 20 }, Point { x: 60, y: 40 }]
Undid and redid the route
Reopened: 2 symbols, 1 net, 3 route points
```

## 3. See What Happened

Each line shows one part of Harmos:

| Line | What it uses |
| --- | --- |
| Placed, connected, moved | Three kinds of [changes](../guides/state/define-changes.md), committed one after another |
| Validation, applied route | [Operations](../guides/work/define-an-operation.md) that a [plugin](../guides/host/host-plugins.md) answers from its own process |
| Undid and redid | [Undo](../guides/state/undo-and-redo.md) of the route alone |
| Reopened | The document, saved and read back |

The plugin only gives advice: it proposes a route, and the editor commits it as a change. So the route can be undone like any
other edit, and a broken plugin cannot damage the document.

## 4. Read the Code

Open [walkthrough.rs](../../examples/schematic/cli/src/walkthrough.rs) next to the output; it follows the same order. The rest
of the workspace is split by what each part owns:

| Folder | What it holds |
| --- | --- |
| [app](../../examples/schematic/app/src/app.rs) | The document, its changes and the runtime setup |
| [domain](../../examples/schematic/domain/src/lib.rs) | The shared data types |
| [operations](../../examples/schematic/operations/src/lib.rs) | The work the editor can ask for |
| [sidecar](../../examples/schematic/sidecar/src/lib.rs) | The plugin that runs as its own process |
| [guest](../../examples/schematic/guest/src/lib.rs) | The same plugin as sandboxed WebAssembly |

## Next

- [Build Your First Application](../tutorials/first-application.md) starts from an empty project.
- [Write Your First Plugin](../tutorials/first-plugin.md) adds a plugin to one.
- [How Harmos Works](../explanation/how-harmos-works.md) explains the words used above.
