# Installation

Add one package to your project. Which one depends on what you are writing.

| You are writing | Install | Requires |
| --- | --- | --- |
| An application | `cargo add harmos` | Rust 1.101 |
| A Rust plugin | `cargo add harmos --no-default-features` | Rust 1.101 |
| A Python plugin | `uv add harmos-sdk` | Python 3.13 |
| A C# plugin | [Build from a checkout](#c-and-c) | .NET 10 |
| A C++ plugin | [Build from a checkout](#c-and-c) | C++20 |

Applications are written in Rust. Harmos is tested on Linux and Windows.

## Rust

One crate serves applications and plugins. The runtime sits at its root (`harmos::Runtime`), the plugin SDK in `harmos::sdk`.
Turning the default features off leaves only the SDK, so a plugin does not compile the runtime. Everything else you can turn
on or off is in [Cargo Features](../reference/cargo-features.md).

## Python

The package is called `harmos-sdk`, and you import it as `harmos`:

```python
from harmos.plugin import Catalog, Plugin, operation
```

## C# and C++

These SDKs are not published yet. Clone the repository and prepare it with [mise](https://mise.jdx.dev):

```sh
git clone https://github.com/stokker-technologies/harmos.git
cd harmos
mise trust
mise install --locked
mise run prepare
```

For **C#**, reference the project from your own:

```xml
<ProjectReference Include="../harmos/sdk/csharp/src/Harmos/Harmos.csproj" />
```

For **C++**, build the SDK and install it into a folder of your choice:

```sh
mise -C sdk/cpp install --locked
mise -C sdk/cpp run prepare
mise -C sdk/cpp run build
cmake --install target/cpp/tests --prefix ~/harmos-cpp
```

Then point `CMAKE_PREFIX_PATH` at that folder and link the library:

```cmake
find_package(Harmos CONFIG REQUIRED)
target_link_libraries(my-plugin PRIVATE Harmos::Cpp)
```

The first build compiles gRPC and takes a while. [C#](../guides/sdks/csharp.md) and [C++](../guides/sdks/cpp.md) have the
details.

## Command-Line Tool

The `harmos` command exports the protocol and generates typed bindings. You need it only when a product publishes its own
SDK. Add it to your `mise.toml` and run `mise install`:

```toml
[tools]
"cargo:https://github.com/stokker-technologies/harmos" = { version = "tag:v0.1.46", crate = "harmos-cli", bin = "harmos" }
```

See [Command Line](../reference/command-line.md) for what it does.

## Next

Run something in the [Quickstart](quickstart.md).
