# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Stateful Authoring Uses Host Time and Releases Demand-Owned Work."""

# === Imports === #

# Standard Library Imports
from unittest import IsolatedAsyncioTestCase
from unittest.mock import AsyncMock, patch

# Third Party Imports
import grpc
from google.protobuf.duration_pb2 import Duration
from google.protobuf.empty_pb2 import Empty
from google.protobuf.timestamp_pb2 import Timestamp
from grpc import StatusCode
from grpc.aio import EOF, AioRpcError

from harmos import CLASSIFICATION_CANCELLED, CLASSIFICATION_REFUSED, SettingDeclaration, SettingValue, model
from harmos._generated.proto.host.v1.invocations_pb2 import InvocationsCreateRequest
from harmos._generated.proto.host.v1.time_pb2 import TimeGetResponse, TimeSleepRequest, TimeSleepResponse
from harmos._generated.proto.plugin.v1.instance_pb2 import (
    InstanceGetRequest,
    InstanceInvokeRequest,
    InstanceSamplesRequest,
    InstanceStopRequest,
)
from harmos._generated.proto.plugin.v1.instance_pb2_grpc import InstanceStub
from harmos._generated.proto.plugin.v1.invocation_pb2 import Cancel, ChildResponse, Request
from harmos._generated.proto.plugin.v1.stream_pb2 import SamplesSelection, Window
from harmos._invocation import Context, ProtocolError

# Local Imports
from harmos.plugin import Catalog, HostOperation, Plugin, Registrar
from tests.fixtures.conformance import Value, Values, plugin
from tests.support import calls
from tests.support.author import Author

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #


class HostClockAndState(IsolatedAsyncioTestCase):
    async def test_clock_convenience_delegates_to_generated_host_resource(self) -> None:
        context = Context(Request(), "conformance", {})
        at = Timestamp(seconds=12345, nanos=67890)
        with patch.object(Context, "_call", new_callable=AsyncMock, return_value=TimeGetResponse(now=at)) as call:
            self.assertEqual(await context.now(), at)
            self.assertEqual(await context.host.time.get(), at)
            self.assertEqual(call.call_count, 2)
            self.assertEqual(call.call_args_list[0], call.call_args_list[1])
            call.return_value = TimeGetResponse(now=Timestamp(nanos=-1))
            failure = None
            try:
                await context.now()
            except ProtocolError as error:
                failure = error
            self.assertIsInstance(failure, ProtocolError)

        duration = Duration(seconds=3600)
        with patch.object(Context, "_call", new_callable=AsyncMock, return_value=TimeSleepResponse()) as call:
            self.assertIsNone(await context.sleep(duration))
            self.assertEqual(await context.host.time.sleep(duration), TimeSleepResponse())
            self.assertEqual(call.call_count, 2)
            self.assertEqual(call.call_args_list[0], call.call_args_list[1])

    def test_catalogs_accumulate_without_entering_handlers(self) -> None:
        author = Author()

        def register(ctx: Registrar) -> None:
            ctx.register(Catalog(author))
            ctx.register(Catalog(object(), settings=[SettingDeclaration(name="flag", default=SettingValue(flag=False))]))

        plugin = Plugin(id="conformance", version="1.0.0", register=register)
        declarations = plugin.declarations()
        self.assertEqual(
            {operation.id for operation in declarations.operations},
            {
                "conformance.author.wait",
                "conformance.author.state",
                "conformance.author.spin",
                "conformance.finalize",
                "conformance.files.list",
                "conformance.files.read",
            },
        )
        self.assertEqual(len(declarations.sections), 1)
        self.assertEqual(author.calls, 0)
        self.assertEqual(author.cleaned, 0)

    async def test_fixture_reports_wrong_caller_failures_from_invocations_and_windows(self) -> None:
        # Serve the Contributions Used by the Reference Host's Caller Refusal Journey.
        endpoint = await plugin().start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        client = InstanceStub(channel)
        failure = model.Failure(
            classification=CLASSIFICATION_REFUSED,
            operation="application.host.v1.Invocations/Create",
            code="caller_not_allowed",
            details={"caller": "PLUGINS"},
        )

        # Preserve the Structured Refusal From an Ordinary Operation's Child Call.
        call = await calls.invoke(client, "conformance.caller_refusal", Value())
        child = (await call.read()).child
        self.assertEqual(child.operation, failure.operation)
        selected = InvocationsCreateRequest.FromString(child.payload)
        self.assertEqual(selected.operation, "conformance.host.v1.CallerProbe/Get")
        self.assertTrue(selected.fingerprint)
        await call.write(InstanceInvokeRequest(child=ChildResponse(call=child.call, failure=failure)))
        terminal = await call.read()
        value = Value.FromString(terminal.response.payload)
        self.assertEqual(model.Failure.FromString(value.value), failure)
        self.assertIs(await call.read(), EOF)

        # Preserve the Same Refusal From an Unanswered Window at Controlled Host Time.
        stream = client.Samples()
        self.addCleanup(stream.cancel)
        await stream.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.window_caller_refusal")))
        await stream.write(
            InstanceSamplesRequest(window=Window(start=Timestamp(seconds=101), period=Duration(seconds=1), count=1, sequence=1))
        )
        child = (await stream.read()).child
        self.assertEqual(child.operation, failure.operation)
        await stream.write(InstanceSamplesRequest(child=ChildResponse(call=child.call, failure=failure)))
        batch = (await stream.read()).batch
        self.assertTrue(batch.last)
        self.assertEqual(model.Failure.FromString(Values.FromString(batch.columns).value[0]), failure)
        stream.cancel()

        # Keep the Plugin Connection Usable After Both Refusals.
        call = await calls.invoke(client, "conformance.step.0", Value(value=b"after refusal"))
        terminal = await call.read()
        self.assertEqual(Value.FromString(terminal.response.payload).value, b"after refusal")
        self.assertIs(await call.read(), EOF)

    async def test_cancel_ends_a_handler_that_never_calls_the_host(self) -> None:
        # Serve a Handler Looping on Local Awaits Only.
        author = Author()
        plugin = Plugin(id="conformance", version="1.0.0", register=lambda ctx: ctx.register(Catalog(author)))
        endpoint = await plugin.start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        client = InstanceStub(channel)

        # The Host's Cancel Interrupts the Loop and Answers the Invocation as Cancelled.
        call = await calls.invoke(client, "conformance.author.spin", Value())
        await author.spinning.wait()
        await call.write(InstanceInvokeRequest(cancel=Cancel(reason="Stop Grace Elapsed")))
        failure = (await call.read()).response.failure
        self.assertEqual(failure.classification, CLASSIFICATION_CANCELLED)
        self.assertEqual(failure.message, "Stop Grace Elapsed")
        self.assertIs(await call.read(), EOF)

    async def test_host_clock_and_state(self) -> None:
        # Serve an Instance with Clock Requirements and a Typed Settings Section.
        author = Author()
        plugin = Plugin(
            id="conformance",
            version="1.0.0",
            register=lambda ctx: ctx.register(
                Catalog(author, requires=[HostOperation.TIME_SLEEP, HostOperation.TIME_GET], sections=[Value(value=b"settings")])
            ),
        )
        endpoint = await plugin.start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        client = InstanceStub(channel)
        description = await client.Get(InstanceGetRequest(revision=1))
        self.assertEqual(description.declarations.streams[0].interval_setting, "author.interval")
        self.assertEqual(Value.FromString(description.declarations.sections[0].payload).value, b"settings")

        # An Hour-Long Wait Is a Child Call, Completed Only by the Host's Reply.
        call = await calls.invoke(client, "conformance.author.wait", Value(value=b"resource"))
        sleep = (await call.read()).child
        self.assertEqual(sleep.operation, "harmos.plugin.v1.Time/Sleep")
        self.assertEqual(TimeSleepRequest.FromString(sleep.payload).duration.seconds, 3600)
        self.assertEqual(sleep.fingerprint, description.declarations.requires[0].fingerprint)
        await calls.reply(call, sleep, TimeSleepResponse())

        # Supply Host Evidence Time Through the Next Child Call.
        now = (await call.read()).child
        self.assertEqual(now.operation, "harmos.plugin.v1.Time/Get")
        at = Timestamp(seconds=12345, nanos=67890)
        await calls.reply(call, now, TimeGetResponse(now=at))
        result = (await call.read()).response
        self.assertEqual(TimeGetResponse.FromString(result.payload).now, at)
        self.assertIs(await call.read(), EOF)

        # Instance State Survives Calls While Invocation Resources Stay Isolated.
        state = await calls.invoke(client, "conformance.author.state", Value())
        self.assertEqual(Value.FromString((await state.read()).response.payload).value, (1).to_bytes(8, "little"))
        self.assertIs(await state.read(), EOF)

        # Closing Demand Cancels an Observer's In-Progress Read.
        demand = client.Samples()
        await demand.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.author.reading")))
        await demand.write(InstanceSamplesRequest(window=Window(start=at, period=Duration(seconds=1), count=1, sequence=1)))
        await author.reading.wait()
        await demand.done_writing()
        self.assertIs(await demand.read(), EOF)
        await author.released.wait()

        # Reject Invalid Timestamp Ranges Without Losing the Connection.
        invalid = client.Samples()
        await invalid.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.author.reading")))
        await invalid.write(
            InstanceSamplesRequest(window=Window(start=Timestamp(seconds=0, nanos=-1), period=Duration(seconds=1), count=1, sequence=1))
        )
        with self.assertRaises(AioRpcError) as error:
            await invalid.read()
        self.assertEqual(error.exception.code(), StatusCode.INVALID_ARGUMENT)

        # Finalize Releases State Through Invoke Before Stop Preserves the Endpoint.
        finalized = await calls.invoke(client, "conformance.finalize", Empty())
        self.assertEqual((await finalized.read()).response.payload, b"")
        self.assertIs(await finalized.read(), EOF)
        await client.Stop(InstanceStopRequest(reason="Story Complete"))
        self.assertEqual(author.cleaned, 1)
        self.assertEqual(await client.Get(InstanceGetRequest(revision=1)), description)

        # Duplicate Declarations Fail When the Author Builds the Declarations.
        self.assertRaises(
            ValueError,
            lambda: Plugin(
                id="conformance",
                version="1.0.0",
                register=lambda ctx: ctx.register(Catalog(author, requires=[HostOperation.TIME_SLEEP, HostOperation.TIME_SLEEP])),
            ).declarations(),
        )


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
