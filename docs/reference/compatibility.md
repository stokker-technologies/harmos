# Compatibility

What may change between releases, and what you should do about it.

Harmos is before 1.0. Any release can change APIs, plugin contracts and stored data. The
[release notes](https://github.com/stokker-technologies/harmos/releases) say what changed.

| Between | Rule |
| --- | --- |
| Your code and Harmos | Fix the version in `Cargo.lock`, and read the release notes before you update |
| Host and plugin | Build both from the same release. Different versions work together only if the operations they use have not changed |
| Host and client | A client keeps working as long as the messages it uses stay the same |
| A new version of your application and old data | You [say how old types become new ones](../guides/state/define-changes.md#change-a-stored-type) |
| A new version of a storage backend and old files | The backend [upgrades its own format](../guides/storage/storage-backends.md#3-declare-the-format) |

In each case, a mismatch is refused with an error. Harmos does not guess, and it does not delete data it cannot read.

## Tell Changed Operations Apart

Every operation has a fingerprint made from its name and its messages. Adding, removing or renumbering a field changes it.

- A plugin that needs an operation with another fingerprint is refused, with a message that names both versions.
- To change an operation that others use, add a second one, such as `meter.read_voltage_v2`, and remove the first later.

## Supported Platforms

| | Supported |
| --- | --- |
| Operating systems | Linux and Windows on x86-64 are tested |
| Rust | 1.101 and later |
| Python | 3.13 and later |
| .NET | 10 |
| C++ | C++20 |

## Release Downloads

| File | Holds |
| --- | --- |
| `harmos-proto-<version>.zip` | The `.proto` files |
| `harmos-conformance-<version>-<target>` | The [conformance tool](plugin-protocol.md#check-an-implementation) |
| `harmos-compliance-<version>.zip` | Licenses, the list of components, the dependency audit and the test results |
| `benchmarks.json` | Benchmark results |
| `SHA256SUMS`, `SHA256SUMS.minisig` | Checksums of the files above, and their signature |

`<target>` is a Rust target name, such as `x86_64-pc-windows-msvc`.

To check a download, put it next to the two checksum files, then check the signature with
[minisign](https://jedisct1.github.io/minisign/) and the file with its checksum:

```sh
minisign -V -P RWRe8Q6mgoOQfRrmgCHjIKyCuz7rWG8PdnPiffl/XED88VzbGDWEo1f0 -m SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
```

Releases up to 0.1.46 and nightly builds are not signed.

The [nightly build](https://github.com/stokker-technologies/harmos/releases/tag/nightly) follows `dev`. It can be broken; its
notes say which tests failed.

Security fixes go into the next release. Report a problem as described in the
[security policy](../../.github/SECURITY.md).
