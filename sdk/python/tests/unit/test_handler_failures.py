# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""A Failing Handler Reports Its Traceback to the Host Log and the Caller."""

# === Imports === #

# Standard Library Imports
import asyncio
from types import SimpleNamespace
from typing import cast
from unittest import IsolatedAsyncioTestCase

# Third Party Imports
from google.protobuf.empty_pb2 import Empty
from google.protobuf.message import Message

# Local Imports
from harmos._authoring import _execute, _FaultError
from harmos._contracts import Operation
from harmos._generated.proto.plugin.v1.instance_pb2 import InstanceInvokeResponse
from harmos._generated.proto.plugin.v1.invocation_pb2 import Request
from harmos._invocation import Context
from harmos._payloads import Model

# === Classes === #


class HandlerFailures(IsolatedAsyncioTestCase):
    async def test_an_unmapped_exception_logs_and_returns_its_traceback(self) -> None:
        async def handler(_context: Context, _request: Message | Model) -> Message:
            raise RuntimeError("probe unplugged")

        output: asyncio.Queue[InstanceInvokeResponse | _FaultError] = asyncio.Queue()
        context = Context(Request(operation="fixture.read"), "fixture", {}, None)
        # Only the Request Models and Response Type Are Read Before the Handler Runs.
        definition = cast(Operation, SimpleNamespace(models=None, response=Empty))
        with self.assertLogs("harmos.plugin", "ERROR") as logged:
            await _execute(handler, context, Empty(), definition, output, None)
        frame = await output.get()
        assert isinstance(frame, InstanceInvokeResponse)
        failure = frame.response.failure
        self.assertEqual(failure.code, "handler_failed")
        self.assertEqual(failure.message, "probe unplugged")
        self.assertIn("Traceback", failure.diagnostics)
        self.assertIn("RuntimeError: probe unplugged", failure.diagnostics)
        self.assertIn("fixture.read", logged.output[0])
        self.assertIn("RuntimeError: probe unplugged", logged.output[0])
