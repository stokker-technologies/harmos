# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Interval Windows Are Answered as Packed Columns Split Within the Message Limit."""

# === Imports === #

# Standard Library Imports
from unittest import IsolatedAsyncioTestCase

# Third Party Imports
import grpc
from google.protobuf import duration_pb2, message_factory, struct_pb2
from google.protobuf.descriptor_pb2 import FieldDescriptorProto, FileDescriptorProto
from google.protobuf.descriptor_pool import DescriptorPool
from google.protobuf.duration_pb2 import Duration
from google.protobuf.message import Message
from google.protobuf.struct_pb2 import Struct
from google.protobuf.timestamp_pb2 import Timestamp
from grpc import StatusCode
from grpc.aio import AioRpcError

from harmos import MessageSettings
from harmos._columns import Columns, append, batches, columns_type, extract
from harmos._generated.proto.plugin.v1.instance_pb2 import InstanceGetRequest, InstanceSamplesRequest, InstanceSamplesResponse
from harmos._generated.proto.plugin.v1.instance_pb2_grpc import InstanceStub
from harmos._generated.proto.plugin.v1.stream_pb2 import CollectionDemand, SampleBatch, SamplesSelection, Window

# Local Imports
from harmos.plugin import Catalog, Context, Plugin, Stream, collection, observer, publisher, window_observer
from harmos.plugin import Window as Granted
from tests.fixtures.conformance import Graph, Value, Values, plugin
from tests.support import calls

# Type Checking Imports

# === Public Exports === #

# === Constants === #

SECOND = Duration(seconds=1)
START = Timestamp(seconds=100)

# === Types === #

# === Classes === #


class WindowBatches(IsolatedAsyncioTestCase):
    def test_optional_values_keep_presence_through_split_windows(self) -> None:
        file = FileDescriptorProto(name="tests/optional.proto", package="tests.optional", syntax="proto3")
        row = file.message_type.add(name="Reading")
        row.oneof_decl.add(name="_value")
        row.field.add(
            name="value",
            number=1,
            label=FieldDescriptorProto.LABEL_OPTIONAL,
            type=FieldDescriptorProto.TYPE_DOUBLE,
            proto3_optional=True,
            oneof_index=0,
        )
        plain = file.message_type.add(name="PlainColumns")
        plain.field.add(name="value", number=1, label=FieldDescriptorProto.LABEL_REPEATED, type=FieldDescriptorProto.TYPE_DOUBLE)
        pool = DescriptorPool()
        pool.Add(file)
        reading = message_factory.GetMessageClass(pool.FindMessageTypeByName("tests.optional.Reading"))
        plain = message_factory.GetMessageClass(pool.FindMessageTypeByName("tests.optional.PlainColumns"))
        window_observer("example.optional", row=reading, columns=columns_type(reading, "example.optional"), interval=SECOND)
        self.assertRaises(ValueError, window_observer, "example.optional", row=reading, columns=plain, interval=SECOND)
        expected = [None, 0.0, 2.5, None, 0.0, -1.0]
        values: Columns = [[]]
        for value in expected:
            sample = reading(value=value) if value is not None else reading()  # ty: ignore[unknown-argument]  # Generated message classes take field keywords.
            append(values, sample)
        parts = batches(reading, values, len(expected), 58)
        self.assertGreater(len(parts), 1)
        actual = []
        for part in parts:
            columns = columns_type(reading, "example.optional").FromString(part.columns)
            actual.extend(extract(reading, columns, part.count)[0])
        self.assertEqual(actual, expected)
        self.assertEqual(values, [expected])

    async def test_one_sample_observer_answers_a_window_with_exact_columns(self) -> None:
        # Call the Observer Once per Sample, in Order, With Each Sample's Sequence.
        reading, inner, span = _reading()
        sequences: list[int] = []

        class Reader:
            def __init__(self) -> None:
                self.row = reading()

            @observer("example.reading", row=reading, interval=SECOND, window_setting="window")
            async def read(self, context: Context) -> Message:
                # One Reused Row Instance Still Yields Each Sample's Own Values.
                sequences.append(context.sequence)
                self.row.Clear()
                if context.sequence == 7:
                    self.row.MergeFrom(reading(gain=1.5, count=-1, label="a", inner=inner(x=1), span=span(seconds=2)))  # ty: ignore[unknown-argument]  # Generated message classes take field keywords.
                return self.row

        endpoint = await Plugin(id="example", version="1.0.0", register=lambda ctx: ctx.register(Catalog(Reader()))).start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        host = InstanceStub(channel)
        description = await host.Get(InstanceGetRequest(revision=1))
        self.assertEqual(description.declarations.streams[0].window_setting, "window")
        stream = host.Samples()
        self.addCleanup(stream.cancel)
        await stream.write(InstanceSamplesRequest(open=SamplesSelection(stream="example.reading")))
        await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=2, sequence=7)))

        # Packed Numbers and One Entry per Sample, Defaults Included, Answer the Whole Window.
        columns = bytes.fromhex(
            "0a10" + "000000000000f83f" + "0000000000000000"  # gain: packed doubles
            "120b" + "ffffffffffffffffff01" + "00"  # count: packed int64
            "1a0161" + "1a00"  # label: one string per sample
            "22020801" + "2200"  # inner: one message per sample
            "2a020802" + "2a00"  # span: an imported message type
            "32020000"  # null: a packed imported enum
        )
        self.assertEqual((await stream.read()).batch, SampleBatch(count=2, columns=columns, last=True))
        self.assertEqual(sequences, [7, 8])

    async def test_window_observer_splits_a_million_samples_within_the_message_limit(self) -> None:
        # Grant the Conformance Window Observer One Million Samples.
        limit = MessageSettings().message_bytes
        endpoint = await plugin().start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address, options=[("grpc.max_receive_message_length", limit)])
        self.addAsyncCleanup(channel.close)
        host = InstanceStub(channel)
        self.assertEqual((await host.Get(InstanceGetRequest(revision=1))).message_bytes, limit)
        stream = host.Samples()
        self.addCleanup(stream.cancel)
        await stream.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.window")))
        await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=1_000_000, sequence=3)))

        # Contiguous Parts Each Fit the Advertised Limit and Only the Final One Answers.
        parts: list[InstanceSamplesResponse] = []
        while not parts or not parts[-1].batch.last:
            parts.append(await stream.read())
        self.assertGreater(len(parts), 1)
        values: list[bytes] = []
        for part in parts:
            self.assertLessEqual(part.ByteSize(), limit)
            self.assertEqual(part.batch.offset, len(values))
            self.assertGreaterEqual(part.batch.count, 1)
            column = Values.FromString(part.batch.columns).value
            self.assertEqual(len(column), part.batch.count)
            values.extend(column)
        self.assertEqual([part.batch.last for part in parts], [False] * (len(parts) - 1) + [True])
        self.assertEqual(values, [(3 + index).to_bytes(8, "little") for index in range(1_000_000)])

        # The Next Window Follows on the Same Call.
        await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=2, sequence=1_000_003)))
        batch = (await stream.read()).batch
        self.assertEqual(
            batch,
            SampleBatch(
                count=2,
                columns=Values(value=[(1_000_003).to_bytes(8, "little"), (1_000_004).to_bytes(8, "little")]).SerializeToString(),
                last=True,
            ),
        )

    async def test_failed_samples_stay_holes_unless_the_observer_is_strict(self) -> None:
        # The Second and Third of Five Samples Fail; a Strict Observer Ends Its Stream at the First.
        for strict in (False, True):

            class Sensor:
                def __init__(self) -> None:
                    self.sequences: list[int] = []

                @observer("example.sensor", row=Value, interval=SECOND, strict=strict)
                async def read(self, context: Context) -> Value:
                    self.sequences.append(context.sequence)
                    if context.sequence in (2, 3):
                        raise RuntimeError("Sensor Offline")
                    return Value(value=str(context.sequence).encode())

            sensor = Sensor()
            stream = await self._open(sensor)
            await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=5, sequence=1)))
            if strict:
                with self.assertRaises(AioRpcError) as raised:
                    await stream.read()
                self.assertEqual((raised.exception.code(), raised.exception.details()), (StatusCode.INTERNAL, "Sensor Offline"))
                self.assertEqual(sensor.sequences, [1, 2])
                continue
            self.assertEqual(await _answer(stream), [(0, 1, [b"1"]), (1, 2, "Sensor Offline"), (3, 2, [b"4", b"5"])])

            # Sampling Continues With the Next Window.
            await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=1, sequence=6)))
            self.assertEqual(await _answer(stream), [(0, 1, [b"6"])])

    async def test_a_failed_window_stays_one_hole(self) -> None:
        # The Second of Three Windows Fails as a Whole.
        class Sensor:
            windows = 0

            @window_observer("example.sensor", row=Value, columns=Values, interval=SECOND)
            async def read(self, context: Context, window: Granted) -> Values:
                self.windows += 1
                if self.windows == 2:
                    raise RuntimeError("Sensor Offline")
                return Values(value=[str(window.sequence + index).encode() for index in range(window.count)])

        stream = await self._open(Sensor())
        answers = []
        for sequence in (1, 3, 5):
            await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=2, sequence=sequence)))
            answers.append(await _answer(stream))
        self.assertEqual(answers, [[(0, 2, [b"1", b"2"])], [(0, 2, "Sensor Offline")], [(0, 2, [b"5", b"6"])]])

    async def test_a_collection_fills_several_streams_from_one_read(self) -> None:
        rail, trip = Stream("example.sensor", Value, description="Rail"), Stream("example.trip", Graph.Nested)

        class Supply:
            reads = 0

            @collection(streams=[trip, rail], interval=SECOND)
            async def read(self, context: Context) -> list[tuple[str, Message]]:
                self.reads += 1
                if context.sequence == 3:
                    raise RuntimeError("Supply Offline")
                if context.sequence == 5:
                    return [("example.other", Value())]
                rows: list[tuple[str, Message]] = [("example.sensor", Value(value=str(context.sequence).encode()))]
                if context.sequence == 2:
                    rows += [("example.trip", Graph.Nested()), ("example.sensor", Value(value=b"again"))]
                return rows

        supply = Supply()
        declared = Plugin(id="example", version="1.0.0", register=lambda ctx: ctx.register(Catalog(supply))).declarations().streams
        self.assertEqual(
            [(item.id, item.collection, item.interval, item.description) for item in declared],
            [("example.trip", "example.sensor", SECOND, ""), ("example.sensor", "example.sensor", SECOND, "Rail")],
        )
        stream = await self._open(supply)
        await stream.write(InstanceSamplesRequest(demand=CollectionDemand(streams=["example.trip", "example.sensor"])))
        self.assertEqual((await stream.read()).WhichOneof("frame"), "demand")
        await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=4, sequence=1)))
        ticks = [(await stream.read()).collection for _ in range(4)]
        self.assertEqual(
            [(tick.offset, tick.last, tick.failure) for tick in ticks],
            [(0, False, ""), (1, False, ""), (2, False, "Supply Offline"), (3, True, "")],
        )
        self.assertEqual(
            [{group.stream: len(group.rows) for group in tick.streams} for tick in ticks],
            [{"example.sensor": 1}, {"example.sensor": 2, "example.trip": 1}, {}, {"example.sensor": 1}],
        )
        self.assertEqual(supply.reads, 4)

        # A Row of an Undeclared Stream Ends the Call.
        await stream.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=1, sequence=5)))
        with self.assertRaises(AioRpcError) as raised:
            await stream.read()
        self.assertEqual(raised.exception.code(), StatusCode.INTERNAL)

        # A Collection Takes Windows Only While Its Streams Are Selected.
        idle = await self._open(Supply())
        await idle.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=1, sequence=1)))
        await self._refused(idle)
        self.assertRaises(ValueError, collection, streams=[], interval=SECOND)

    def test_splitting_keeps_every_part_within_a_small_limit(self) -> None:
        # Mixed Rows With Wide Varints, Strings and Messages Split at Sample Boundaries.
        reading, inner, _ = _reading()
        rows = [
            reading(gain=index / 3, count=-index if index % 2 else index * 1_000_003, label="x" * (index % 7), inner=inner(x=index))  # ty: ignore[unknown-argument]  # Generated message classes take field keywords.
            for index in range(50)
        ]
        columns: Columns = [[] for _ in reading.DESCRIPTOR.fields]
        for row in rows:
            append(columns, row)
        parts = batches(reading, columns, len(rows), 120)
        self.assertGreater(len(parts), 1)
        decoded = columns_type(reading, "example.reading")()
        offset = 0
        for part in parts:
            self.assertLessEqual(InstanceSamplesResponse(batch=part).ByteSize(), 120)
            self.assertEqual(part.offset, offset)
            self.assertGreaterEqual(part.count, 1)
            self.assertEqual(part.last, offset + part.count == len(rows))
            decoded.MergeFromString(part.columns)
            offset += part.count
        self.assertEqual(offset, len(rows))
        self.assertEqual(decoded.SerializeToString(), batches(reading, columns, len(rows), 2**31 - 1)[0].columns)

        # A Single Sample Beyond the Limit Fails the Window.
        wide: Columns = [[] for _ in reading.DESCRIPTOR.fields]
        append(wide, reading(label="x" * 200))  # ty: ignore[unknown-argument]  # Generated message classes take field keywords.
        self.assertRaises(ValueError, batches, reading, wide, 1, 120)

    async def test_windows_refuse_invalid_frames(self) -> None:
        # Serve the Conformance Fixture for Every Invalid Window.
        endpoint = await plugin().start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        host = InstanceStub(channel)

        # A Window Before Open or on a Device Stream Is Invalid.
        for name in ("", "conformance.device"):
            invalid = host.Samples()
            if name:
                await invalid.write(InstanceSamplesRequest(open=SamplesSelection(stream=name)))
                await invalid.read()
            await invalid.write(InstanceSamplesRequest(window=Window(start=START, period=SECOND, count=1, sequence=1)))
            await self._refused(invalid)

        # A Window Needs a Valid Start, a Positive Period and at Least One Sample.
        for window in (
            Window(period=SECOND, count=1, sequence=1),
            Window(start=Timestamp(seconds=0, nanos=-1), period=SECOND, count=1, sequence=1),
            Window(start=START, count=1, sequence=1),
            Window(start=START, period=Duration(), count=1, sequence=1),
            Window(start=START, period=Duration(seconds=-1), count=1, sequence=1),
            Window(start=START, period=SECOND, count=0, sequence=1),
        ):
            invalid = host.Samples()
            await invalid.write(InstanceSamplesRequest(open=SamplesSelection(stream="conformance.interval")))
            await invalid.write(InstanceSamplesRequest(window=window))
            await self._refused(invalid)

        # The Connection Stays Usable.
        call = await calls.invoke(host, "conformance.step.0", Value(value=b"after"))
        self.assertEqual(Value.FromString((await call.read()).response.payload).value, b"after")

    def test_declarations_refuse_rows_and_columns_without_one_value_per_field(self) -> None:
        # Interval Rows Hold One Plain Value per Field; Device Rows Are Unrestricted.
        for row in (Graph, struct_pb2.ListValue, Struct, struct_pb2.Value):
            with self.subTest(row=row.DESCRIPTOR.full_name):
                self.assertRaises(ValueError, observer, "example.reading", row=row, interval=SECOND)
        publisher("example.device", row=Graph)

        # Proto3 Optional Fields Use Synthetic Oneofs and Preserve Presence.
        observer("example.optional", row=Graph.Nested, interval=SECOND)

        # Window Columns Repeat Every Row Field With Its Number and Type.
        for columns in (Value, Graph, Struct):
            self.assertRaises(ValueError, window_observer, "example.window", row=Value, columns=columns, interval=SECOND)
        window_observer("example.window", row=Value, columns=Values, interval=SECOND)

    async def _open(self, catalog: object) -> grpc.aio.StreamStreamCall:
        """Serve One Catalog and Open Its `example.sensor` Stream."""
        endpoint = await Plugin(id="example", version="1.0.0", register=lambda ctx: ctx.register(Catalog(catalog))).start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        stream = InstanceStub(channel).Samples()
        self.addCleanup(stream.cancel)
        await stream.write(InstanceSamplesRequest(open=SamplesSelection(stream="example.sensor")))
        return stream

    async def _refused(self, call: grpc.aio.StreamStreamCall) -> None:
        try:
            await call.read()
        except AioRpcError as error:
            self.assertEqual(error.code(), StatusCode.INVALID_ARGUMENT)
            return
        self.fail("Samples Accepted an Invalid Window")


# === Public Functions === #

# === Private Functions === #


async def _answer(stream: grpc.aio.StreamStreamCall) -> list[tuple[int, int, list[bytes] | str]]:
    """Read One Window's Parts as Offset, Count and Values, or the Failure That Leaves Them a Hole."""
    parts: list[tuple[int, int, list[bytes] | str]] = []
    while True:
        batch = (await stream.read()).batch
        parts.append(
            (batch.offset, batch.count, batch.failure if batch.HasField("failure") else list(Values.FromString(batch.columns).value))
        )
        if batch.last:
            return parts


def _reading() -> tuple[type[Message], type[Message], type[Message]]:
    """A Row With Double, Int64, String, Message and Imported Fields, Built in a Private Pool."""
    pool = DescriptorPool()
    for imported in (duration_pb2, struct_pb2):
        pool.AddSerializedFile(imported.DESCRIPTOR.serialized_pb)
    file = FileDescriptorProto(name="tests/window/reading.proto", package="example.window", syntax="proto3")
    file.dependency.extend([duration_pb2.DESCRIPTOR.name, struct_pb2.DESCRIPTOR.name])
    inner = file.message_type.add(name="Inner")
    inner.field.add(name="x", number=1, label=FieldDescriptorProto.LABEL_OPTIONAL, type=FieldDescriptorProto.TYPE_INT32)
    row = file.message_type.add(name="Reading")
    for name, number, kind in (
        ("gain", 1, FieldDescriptorProto.TYPE_DOUBLE),
        ("count", 2, FieldDescriptorProto.TYPE_INT64),
        ("label", 3, FieldDescriptorProto.TYPE_STRING),
    ):
        row.field.add(name=name, number=number, label=FieldDescriptorProto.LABEL_OPTIONAL, type=kind)
    row.field.add(
        name="inner",
        number=4,
        label=FieldDescriptorProto.LABEL_OPTIONAL,
        type=FieldDescriptorProto.TYPE_MESSAGE,
        type_name=".example.window.Inner",
    )
    row.field.add(
        name="span",
        number=5,
        label=FieldDescriptorProto.LABEL_OPTIONAL,
        type=FieldDescriptorProto.TYPE_MESSAGE,
        type_name=".google.protobuf.Duration",
    )
    row.field.add(
        name="null",
        number=6,
        label=FieldDescriptorProto.LABEL_OPTIONAL,
        type=FieldDescriptorProto.TYPE_ENUM,
        type_name=".google.protobuf.NullValue",
    )
    pool.Add(file)
    return (
        message_factory.GetMessageClass(pool.FindMessageTypeByName("example.window.Reading")),
        message_factory.GetMessageClass(pool.FindMessageTypeByName("example.window.Inner")),
        message_factory.GetMessageClass(pool.FindMessageTypeByName("google.protobuf.Duration")),
    )


# === Entry Point === #
