# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Observer Children Stay Within One Window and Share Its Scope."""

# === Imports === #

# Standard Library Imports
import asyncio
from asyncio import Event, Task
from unittest import IsolatedAsyncioTestCase

# Third Party Imports
import grpc
from google.protobuf.duration_pb2 import Duration
from google.protobuf.timestamp_pb2 import Timestamp
from grpc import StatusCode
from grpc.aio import EOF, AioRpcError

# Local Imports
from harmos import (
    CLASSIFICATION_REFUSED,
    VISIBILITY_PUBLIC,
    OperationError,
    Position,
    ReadCut,
    SettingDeclaration,
    SettingsDeclarations,
    SettingValue,
    SettingValues,
    model,
)
from harmos._generated.proto.host.v1.time_pb2 import TimeGetResponse, TimeSleepResponse
from harmos._generated.proto.plugin.v1.instance_pb2 import InstanceGetRequest, InstanceSamplesRequest
from harmos._generated.proto.plugin.v1.instance_pb2_grpc import InstanceStub
from harmos._generated.proto.plugin.v1.invocation_pb2 import ChildResponse
from harmos._generated.proto.plugin.v1.stream_pb2 import CollectionDemand, SampleBatch, SamplesSelection, Window
from harmos.plugin import Catalog, Context, HostOperation, Operation, Plugin, Publisher, SettingsListResponse, observer, publisher
from tests.fixtures.conformance import Value, Values

# Type Checking Imports

# === Public Exports === #

# === Constants === #

ECHO = Operation("conformance.example.echo", Value, Value, visibility=VISIBILITY_PUBLIC)
WATCH = Operation("conformance.example.watch", Value, Value, visibility=VISIBILITY_PUBLIC, watch=True)

# === Types === #

# === Classes === #


class Reader:
    def __init__(self) -> None:
        self.answer = Event()
        self.pending: Task[Value] | None = None
        self.escaped: Context | None = None
        self.settings: SettingsListResponse | None = None

    @observer("conformance.example.readings", row=Value, interval=Duration(seconds=1))
    async def read(self, context: Context) -> Value:
        self.escaped = context
        if context.sequence == 1:
            first, second = await asyncio.gather(context._call(ECHO, Value(value=b"first")), context._call(ECHO, Value(value=b"second")))
            return Value(value=first.value + second.value + context.scope().encode())
        if context.sequence == 2:
            settings = await context.host.plugins.settings.list()
            self.settings = settings
            now = await context.host.time.get()
            await context.host.time.sleep(settings.value.values["interval"].duration)
            result = b""
            items = context.watch(WATCH, Value(), max_item_bytes=4096)
            try:
                async for item in items:
                    result += item.value
                    break
            finally:
                await items.aclose()
            return Value(value=result + now.seconds.to_bytes(8, "little"))
        if context.sequence == 3:
            self.pending = asyncio.create_task(context._call(ECHO, Value(value=b"pending")))
            await self.answer.wait()
            return Value(value=b"answered")
        try:
            return await context._call(ECHO, Value(value=b"failure"))
        except OperationError as failure:
            return Value(value=failure.value.SerializeToString())

    @publisher("conformance.example.device", row=Value)
    async def device(self, context: Context, publisher: Publisher) -> None:
        await publisher.publish(Value(value=b"device"))
        await context.cancelled()


class WindowChildren(IsolatedAsyncioTestCase):
    async def test_observer_sampling_hooks_release_and_recreate_resources(self) -> None:
        # Keep a Fresh Resource for Each Sampling Period.
        acquired: list[object] = []
        released: list[object] = []
        current: list[object] = []
        stopping = Event()
        release = Event()
        stopped = Event()

        async def start(context: Context) -> None:
            resource = object()
            current.append(resource)
            acquired.append(resource)

        async def stop(context: Context) -> None:
            if len(acquired) == 3:
                stopping.set()
                await release.wait()
            released.append(current.pop())
            stopped.set()

        class Sensor:
            sampled: object | None = None

            @observer("conformance.sensor", row=Value, interval=Duration(seconds=1), on_start=start, on_stop=stop)
            async def sample(self, context: Context) -> Value:
                self.sampled = current[0]
                return Value(value=b"sample")

        sensor = Sensor()
        plugin = Plugin(id="conformance", version="1.0.0", register=lambda ctx: ctx.register(Catalog(sensor)))
        endpoint = await plugin.start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        stream = InstanceStub(channel).Samples()
        await stream.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.sensor")))

        # Each Acknowledgement Follows Acquisition or Cleanup.
        for period in range(2):
            await stream.write(InstanceSamplesRequest(demand=CollectionDemand(streams=["conformance.sensor"])))
            self.assertEqual((await stream.read()).WhichOneof("frame"), "demand")
            self.assertEqual(len(acquired), period + 1)
            await stream.write(
                InstanceSamplesRequest(window=Window(start=Timestamp(seconds=1), period=Duration(seconds=1), count=1, sequence=period + 1))
            )
            self.assertEqual((await stream.read()).batch.count, 1)
            self.assertIs(sensor.sampled, acquired[-1])
            await stream.write(InstanceSamplesRequest(demand=CollectionDemand()))
            self.assertEqual((await stream.read()).WhichOneof("frame"), "demand")
            self.assertEqual(released, acquired)
            self.assertEqual(current, [])
        self.assertIsNot(acquired[0], acquired[1])

        # Disconnecting During Cleanup Still Joins the Hook.
        stopped.clear()
        await stream.write(InstanceSamplesRequest(demand=CollectionDemand(streams=["conformance.sensor"])))
        self.assertEqual((await stream.read()).WhichOneof("frame"), "demand")
        await stream.write(InstanceSamplesRequest(demand=CollectionDemand()))
        await stopping.wait()
        stream.cancel()
        release.set()
        await stopped.wait()
        self.assertEqual(released, acquired)

    async def test_releasing_demand_interrupts_a_window_before_cleanup(self) -> None:
        events: list[str] = []
        entered = Event()

        async def stop(context: Context) -> None:
            events.append("stopped")

        class Sensor:
            @observer("conformance.sensor", row=Value, interval=Duration(seconds=1), on_stop=stop)
            async def sample(self, context: Context) -> Value:
                if context.sequence > 1:
                    return Value(value=b"fresh")
                entered.set()
                try:
                    await Event().wait()
                finally:
                    events.append("cancelled")
                return Value()

        endpoint = await Plugin(id="conformance", version="1.0.0", register=lambda ctx: ctx.register(Catalog(Sensor()))).start(
            "127.0.0.1:0"
        )
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        stream = InstanceStub(channel).Samples()
        self.addCleanup(stream.cancel)
        await stream.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.sensor")))
        demand = InstanceSamplesRequest(demand=CollectionDemand(streams=["conformance.sensor"]))
        await stream.write(demand)
        await stream.read()
        await stream.write(
            InstanceSamplesRequest(window=Window(start=Timestamp(seconds=1), period=Duration(seconds=1), count=3, sequence=1))
        )
        await entered.wait()
        await stream.write(InstanceSamplesRequest(demand=CollectionDemand()))
        self.assertEqual((await stream.read()).WhichOneof("frame"), "demand")
        self.assertEqual(events, ["cancelled", "stopped"])

        # New Demand Samples Again on the Same Call.
        await stream.write(demand)
        await stream.read()
        await stream.write(
            InstanceSamplesRequest(window=Window(start=Timestamp(seconds=9), period=Duration(seconds=1), count=1, sequence=4))
        )
        self.assertEqual((await stream.read()).batch.count, 1)

    async def test_observer_children_keep_window_scope_and_reject_invalid_traffic(self) -> None:
        # Declare Typed Settings and Serve the Observer.
        reader = Reader()
        declaration = SettingDeclaration(
            name="interval",
            default=SettingValue(duration=Duration(seconds=2)),
            minimum=SettingValue(duration=Duration(seconds=1)),
            maximum=SettingValue(duration=Duration(seconds=3)),
        )
        plugin = Plugin(
            id="conformance",
            version="1.0.0",
            register=lambda ctx: ctx.register(
                Catalog(
                    reader,
                    requires=[ECHO, WATCH, HostOperation.TIME_GET, HostOperation.TIME_SLEEP, HostOperation.PLUGINS_SETTINGS_LIST],
                    settings=[declaration],
                )
            ),
        )
        endpoint = await plugin.start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        host = InstanceStub(channel)
        description = await host.Get(InstanceGetRequest(revision=1))
        settings = SettingsDeclarations.FromString(description.declarations.sections[0].payload)
        self.assertEqual(settings.values, [declaration])

        # Complete Concurrent Children Out of Order, Preserving the Parent Scope.
        stream = host.Samples()
        await stream.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.example.readings", scope="selected")))
        at = Timestamp(seconds=100)
        await stream.write(InstanceSamplesRequest(window=Window(start=at, period=Duration(seconds=1), count=1, sequence=1)))
        first = (await stream.read()).child
        second = (await stream.read()).child
        self.assertNotEqual(first.call, second.call)
        await stream.write(InstanceSamplesRequest(child=ChildResponse(call=second.call, payload=second.payload)))
        await stream.write(InstanceSamplesRequest(child=ChildResponse(call=first.call, payload=first.payload)))
        self.assertEqual((await stream.read()).batch, SampleBatch(count=1, columns=_columns(b"firstsecondselected"), last=True))
        assert reader.escaped is not None
        with self.assertRaises(ValueError):
            await reader.escaped._call(ECHO, Value())

        # Settings and the Controlled Host Clock Drive the Next Window's Watch.
        await stream.write(
            InstanceSamplesRequest(window=Window(start=Timestamp(seconds=101), period=Duration(seconds=1), count=1, sequence=2))
        )
        child = (await stream.read()).child
        self.assertGreater(child.call, max(first.call, second.call))
        self.assertEqual(child.operation, HostOperation.PLUGINS_SETTINGS_LIST.value)
        settings = SettingsListResponse(
            declarations=[declaration],
            value=SettingValues(values={"interval": declaration.default}),
            revision=b"settings-revision",
            resolved_at=ReadCut(positions=[Position(sequence=7)]),
        )
        await stream.write(
            InstanceSamplesRequest(
                child=ChildResponse(
                    call=child.call,
                    payload=settings.SerializeToString(),
                )
            )
        )
        child = (await stream.read()).child
        self.assertEqual(child.operation, HostOperation.TIME_GET.value)
        self.assertEqual(reader.settings, settings)
        await stream.write(
            InstanceSamplesRequest(child=ChildResponse(call=child.call, payload=TimeGetResponse(now=at).SerializeToString()))
        )
        child = (await stream.read()).child
        self.assertEqual(child.operation, HostOperation.TIME_SLEEP.value)
        await stream.write(InstanceSamplesRequest(child=ChildResponse(call=child.call, payload=TimeSleepResponse().SerializeToString())))
        child = (await stream.read()).child
        self.assertTrue(child.watch)
        self.assertEqual(child.operation, WATCH.id)
        self.assertEqual((await stream.read()).child_demand.call, child.call)
        await stream.write(InstanceSamplesRequest(child=ChildResponse(call=child.call, item=Value(value=b"observed").SerializeToString())))
        self.assertEqual((await stream.read()).child_cancel.call, child.call)
        batch = (await stream.read()).batch
        self.assertEqual(batch, SampleBatch(count=1, columns=_columns(b"observed" + at.seconds.to_bytes(8, "little")), last=True))

        # Answering a Window Retires Outstanding Calls Before Its Last Part.
        await stream.write(
            InstanceSamplesRequest(window=Window(start=Timestamp(seconds=102), period=Duration(seconds=1), count=1, sequence=3))
        )
        pending = (await stream.read()).child
        reader.answer.set()
        self.assertEqual((await stream.read()).child_cancel.call, pending.call)
        self.assertEqual((await stream.read()).batch.columns, _columns(b"answered"))
        assert reader.pending is not None
        with self.assertRaises(OperationError):
            await reader.pending

        # A Late Retired Reply Cannot Corrupt the Next Window or Its OperationError.
        await stream.write(
            InstanceSamplesRequest(window=Window(start=Timestamp(seconds=103), period=Duration(seconds=1), count=1, sequence=4))
        )
        child = (await stream.read()).child
        self.assertGreater(child.call, pending.call)
        await stream.write(InstanceSamplesRequest(child=ChildResponse(call=pending.call, payload=b"")))
        failure = model.Failure(
            classification=CLASSIFICATION_REFUSED,
            code="denied",
            operation=ECHO.id,
            plugin="example",
            details={"key": "value"},
            cause=model.Failure(code="source"),
            diagnostics="details",
        )
        await stream.write(InstanceSamplesRequest(child=ChildResponse(call=child.call, failure=failure)))
        self.assertEqual(model.Failure.FromString(Values.FromString((await stream.read()).batch.columns).value[0]), failure)
        await stream.done_writing()
        self.assertIs(await stream.read(), EOF)

        # Refuse Child Replies Without an Unanswered Window, Including Device Demand.
        for name in ("conformance.example.readings", "conformance.example.device"):
            invalid = host.Samples()
            await invalid.write(InstanceSamplesRequest(open=SamplesSelection(stream=name)))
            if name == "conformance.example.device":
                await invalid.read()
            await invalid.write(InstanceSamplesRequest(child=ChildResponse(call=1, payload=b"")))
            with self.assertRaises(AioRpcError) as error:
                await invalid.read()
            self.assertEqual(error.exception.code(), StatusCode.INVALID_ARGUMENT)

        # Unknown or Duplicate Terminal Replies Cannot Settle Another Child.
        for duplicate in (False, True):
            invalid = host.Samples()
            await invalid.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.example.readings", scope="selected")))
            await invalid.write(InstanceSamplesRequest(window=Window(start=at, period=Duration(seconds=1), count=1, sequence=1)))
            first = (await invalid.read()).child
            second = (await invalid.read()).child
            reply = InstanceSamplesRequest(child=ChildResponse(call=first.call, payload=first.payload))
            if duplicate:
                await invalid.write(reply)
            else:
                reply.child.call = max(first.call, second.call) + 1
            await invalid.write(reply)
            with self.assertRaises(AioRpcError) as error:
                await invalid.read()
            self.assertEqual(error.exception.code(), StatusCode.INVALID_ARGUMENT)

        # A Second Window Cannot Overwrite the Unanswered Window's Context.
        invalid = host.Samples()
        await invalid.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.example.readings", scope="selected")))
        await invalid.write(InstanceSamplesRequest(window=Window(start=at, period=Duration(seconds=1), count=1, sequence=1)))
        await invalid.read()
        await invalid.read()
        await invalid.write(InstanceSamplesRequest(window=Window(start=at, period=Duration(seconds=1), count=1, sequence=2)))
        with self.assertRaises(AioRpcError) as error:
            await invalid.read()
        self.assertEqual(error.exception.code(), StatusCode.INVALID_ARGUMENT)

        # Closing Demand Settles the Active Context and Its Outstanding Children.
        closing = host.Samples()
        await closing.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.example.readings", scope="selected")))
        await closing.write(InstanceSamplesRequest(window=Window(start=at, period=Duration(seconds=1), count=1, sequence=1)))
        await closing.read()
        await closing.read()
        active = reader.escaped
        assert active is not None
        await closing.done_writing()
        self.assertIs(await closing.read(), EOF)
        await active.cancelled()
        with self.assertRaises(ValueError):
            await active._call(ECHO, Value())


# === Public Functions === #

# === Private Functions === #


def _columns(value: bytes) -> bytes:
    return Values(value=[value]).SerializeToString()


# === Entry Point === #
