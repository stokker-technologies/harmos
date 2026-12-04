# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Every Plugin Serves Its Files to Its Host."""

# === Imports === #

# Standard Library Imports
import os
import tempfile
from pathlib import Path
from unittest import IsolatedAsyncioTestCase

# Third Party Imports
import grpc

from harmos import VISIBILITY_PROTECTED, Source
from harmos._generated.proto.plugin.v1.files_pb2 import FilesListRequest, FilesListResponse, FilesReadRequest, FilesReadResponse
from harmos._generated.proto.plugin.v1.instance_pb2 import InstanceGetRequest
from harmos._generated.proto.plugin.v1.instance_pb2_grpc import InstanceStub
from harmos.plugin import Catalog, Context, Plugin, operation

# Local Imports
from tests.support import calls

# Type Checking Imports


# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #


class Files(IsolatedAsyncioTestCase):
    async def test_the_host_lists_and_reads_files_on_the_plugins_machine(self) -> None:
        # Lay Out the Plugin's Files
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        (root / "data/deeper").mkdir(parents=True)
        for path in ("a.json", "Data.json", "data/sample.bin", "data/deeper/sample.txt", "data/deeper/b.json"):
            (root / path).write_bytes(path.encode())

        # Serve a Plugin That Registers Nothing of Its Own
        endpoint = await Plugin(id="reader", version="1.0.0", register=lambda ctx: ctx.register(Catalog(object()))).start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        client = InstanceStub(channel)
        description = await client.Get(InstanceGetRequest(revision=1))
        operations = {operation.id: operation.visibility for operation in description.declarations.operations}
        self.assertEqual(operations, {"reader.files.list": VISIBILITY_PROTECTED, "reader.files.read": VISIBILITY_PROTECTED})

        async def call(operation: str, request: FilesListRequest | FilesReadRequest) -> bytes:
            invocation = await calls.invoke(client, operation, request)
            return (await invocation.read()).response.payload

        async def paths(*globs: str) -> list[str]:
            payload = await call("reader.files.list", FilesListRequest(root=str(root), globs=globs))
            return [file.path for file in FilesListResponse.FromString(payload).files]

        # Globs Match Slash-Relative Paths Case-Sensitively, as globset Does
        self.assertEqual(await paths("*.json"), ["Data.json", "a.json"])
        self.assertEqual(await paths("**/*.json"), ["Data.json", "a.json", "data/deeper/b.json"])
        self.assertEqual(await paths("data/**/sample.*"), ["data/deeper/sample.txt", "data/sample.bin"])
        self.assertEqual(await paths("data.json", "**/a.json/extra"), [])
        self.assertEqual(await paths("data/**/*.{bin,txt}"), ["data/deeper/sample.txt", "data/sample.bin"])

        # Without Globs the Root Is One File With Its Size, Time and Identity
        payload = await call("reader.files.list", FilesListRequest(root=str(root / "a.json")))
        (file,) = FilesListResponse.FromString(payload).files
        self.assertEqual((file.path, file.size, len(file.identity)), ("", 6, 16))
        self.assertEqual(file.modified.ToNanoseconds(), os.stat(root / "a.json").st_mtime_ns)

        # A Range Stops at the End of the File
        payload = await call("reader.files.read", FilesReadRequest(path=str(root / "a.json"), offset=2, length=10))
        self.assertEqual(FilesReadResponse.FromString(payload).data, b"json")

    def test_sources_are_values_naming_where_bytes_come_from(self) -> None:
        source = Source.ftp("ftp://reader@lab/logs", "*.log", secret="lab")
        newest = source.newest()
        self.assertEqual((source.message.newest, newest.message.newest), (False, True))
        self.assertEqual(newest.message.ftp, "ftp://reader@lab/logs")
        self.assertEqual(list(newest.message.globs), ["*.log"])
        self.assertEqual(Source.ssh("reader@lab", "/logs").message.ssh.path, "/logs")
        self.assertEqual(Source.plugin("/logs", "*.log"), Source.plugin("/logs", "*.log"))

        class Reserved:
            @operation("reader.files.read", request=FilesReadRequest, response=FilesReadResponse, visibility=VISIBILITY_PROTECTED)
            async def run(self, ctx: Context, request: FilesReadRequest) -> FilesReadResponse:
                return FilesReadResponse()

        self.assertRaises(ValueError, lambda: Plugin(id="reader", version="1.0.0", register=lambda ctx: ctx.register(Catalog(Reserved()))))


# === Public Functions === #

# === Private Functions === #


# === Entry Point === #
