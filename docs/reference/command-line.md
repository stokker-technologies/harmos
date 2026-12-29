# Command Line

The `harmos` command writes the protocol files and generates code from them. You need it when your product has its own `.proto`
files and wants typed clients or plugin contexts for them. [Installation](../getting-started/installation.md#command-line-tool)
says how to get it.

## harmos proto

| Command | What it does |
| --- | --- |
| `harmos proto export --out <folder>` | Writes the `.proto` files of this version, ready as an import folder for `protoc` |
| `harmos proto check --descriptors <file>` | Checks that your services use the Harmos options correctly |

## harmos codegen

```sh
harmos codegen <language> --descriptors <file> --out <folder> --namespace <name> --application
```

The language is `rust`, `python`, `csharp` or `cpp`. The input is a descriptor set with all imports, which `protoc` writes:

```sh
harmos proto export --out target/proto
protoc -I target/proto -I proto --include_imports --descriptor_set_out=target/bench.bin proto/bench/host/v1/meter.proto
harmos codegen python --descriptors target/bench.bin --out sdk/python/src/bench --namespace bench --application
```

These options work for every language:

| Option | Meaning |
| --- | --- |
| `--descriptors <file>` | The input. Several files are merged |
| `--out <folder>` | Where the result goes |
| `--namespace <name>` | The first part of your Protobuf package. The default is `harmos` |
| `--application` | Generate a client and a plugin context on top of the published SDK. Products want this |
| `--exclude-service <package.Service>` | Leave a service out of the host resources. Can be repeated |

### Rust

| Option | Meaning |
| --- | --- |
| `--selector <package.Request=field,field>` | These fields stay arguments, the others become options. Can be repeated |
| `--host-visibility <public or crate>` | Whether the generated host resources are public |

### Python

| Option | Meaning |
| --- | --- |
| `--module <root=module>` | Import the messages below `root/` from another package. Can be repeated |
| `--protoc <program>` | Also compile your messages with this `protoc` |
| `--protoc-arg <argument>` | Passed on to `protoc`. Can be repeated |
| `--proto-path <folder>` | Where the `.proto` files are. Can be repeated |
| `--final-stubs` | Mark the message types as final |

### C#

| Option | Meaning |
| --- | --- |
| `--csharp-namespace <name>` | The C# namespace, if it differs from `--namespace` |
| `--protoc <program>` | Also compile your messages with this `protoc` |
| `--grpc-plugin <program>` | The `grpc_csharp_plugin` for your services |
| `--rename-type <old=new>` | Rename a type everywhere. Can be repeated |
| `--internal-client <namespace>` | Make the client classes internal, in this namespace |
| `--internal-host` | Make the host resources internal |
| `--internal-carriers` | Make the transport types internal |
| `--lift-enum <enum>` | Move an enum from `<Namespace>.Clients` up to `<Namespace>`. Can be repeated |

### C++

| Option | Meaning |
| --- | --- |
| `--cpp-namespace <name>` | The C++ namespace, if it differs from `--namespace` |
| `--host-namespace <name>` | The inner namespace for host resources instead of `plugin` |
| `--client-transport` | Name the client `detail::Transport`, for a product that wraps it |
| `--rpc-error <function>` | Call this function when a call fails |
| `--omit-export <name>` | Leave a message out of `messages.hpp`. Can be repeated |

`harmos help codegen <language>` prints the same list for the version you have.
