# Harmos Python SDK

[![PyPI](https://img.shields.io/pypi/v/harmos-sdk)](https://pypi.org/project/harmos-sdk/)

`harmos-sdk` (imported as `harmos`) supplies the connection plumbing and plugin
carrier helpers that [Harmos](https://github.com/stokker-technologies/harmos) products build their Python SDKs and
generated clients on. It requires Python 3.13 or later.

## Install

```sh
uv add harmos-sdk
```

## Quick Start

Shared values such as `SettingValue` and `SettingDeclaration` come from
`harmos`; plugin authoring lives in `harmos.plugin`. This plugin serves one
public operation and reads its own library-stored setting:

```python
import asyncio

from google.protobuf.wrappers_pb2 import BytesValue

from harmos import VISIBILITY_PUBLIC, SettingDeclaration, SettingValue
from harmos.plugin import Catalog, Context, HostOperation, Plugin, operation


class Echo:
    @operation("example.echo", request=BytesValue, response=BytesValue, visibility=VISIBILITY_PUBLIC)
    async def echo(self, context: Context, request: BytesValue) -> BytesValue:
        settings = await context.host.plugins.settings.list()
        prefix = settings.value.values["prefix"].text
        return BytesValue(value=prefix.encode() + request.value)


plugin = Plugin(
    id="example",
    version="1.0.0",
    register=lambda ctx: ctx.register(
        Catalog(
            Echo(),
            requires=[HostOperation.PLUGINS_SETTINGS_LIST],
            settings=[SettingDeclaration(name="prefix", title="Echo Prefix", default=SettingValue(text=""))],
        )
    ),
)
asyncio.run(plugin.run("127.0.0.1:0"))
```

See the [plugin](https://github.com/stokker-technologies/harmos/blob/dev/sdk/python/examples/plugin.py) and
[client](https://github.com/stokker-technologies/harmos/blob/dev/sdk/python/examples/client.py) examples.

## Documentation

- [Python SDK guide](https://github.com/stokker-technologies/harmos/blob/dev/docs/guides/sdks/python.md)
- [Product guide](https://github.com/stokker-technologies/harmos/blob/dev/docs/index.md)
- [Releases](https://github.com/stokker-technologies/harmos/releases)

## License

Apache-2.0
