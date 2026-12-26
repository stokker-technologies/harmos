# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Code-First Payloads Map to Protobuf Like the Rust Message Derive"""

# === Imports === #

# Standard Library Imports
from datetime import UTC, date, datetime, timedelta, timezone
from enum import Enum, IntEnum, StrEnum
from typing import Annotated, Literal
from unittest import TestCase

# Third Party Imports
from google.protobuf.descriptor_pb2 import FieldDescriptorProto, FileDescriptorProto
from pydantic import Field, create_model

# Local Imports
from harmos._contracts import message_types
from harmos.plugin import Model, Request, UInt64, decode, encode, message_class, reply_type

# Type Checking Imports

# === Public Exports === #

# === Constants === #

LABEL_OPTIONAL = FieldDescriptorProto.LABEL_OPTIONAL
LABEL_REPEATED = FieldDescriptorProto.LABEL_REPEATED

# === Types === #

# === Classes === #


# A Product Base Sets the Package Every Payload Below It Inherits.
class Fixture(Model, package="fixture.unit"):
    pass


class FixtureRequest[R: Model | None](Request[R], package="fixture.unit"):
    pass


class Ask(FixtureRequest["Answer"]):
    pass


class Station(Fixture):
    name: str


class Phase(IntEnum):
    MEASURING = 2
    IDLE = 0


class Answer(Fixture):
    east: float
    count: int
    ok: bool
    blob: bytes
    note: str | None
    station: Station | None
    stations: list[Station]
    samples: list[float]
    phase: Phase | None
    by_name: dict[str, Station]


class Color(StrEnum):
    RED = "red"
    BLUE = "blue"


class Text(Enum):
    NONE = "none"


class Mixed(Enum):
    NAME = "name"
    NUMBER = 1


class Naive(Fixture):
    at: datetime


class Calibration(Fixture):
    color: Color
    text: Text | None
    mode: Literal["fast", "slow"]
    modes: list[Literal["fast", "slow"]]
    day: date
    at: datetime
    last: datetime | None
    history: list[datetime]
    period: timedelta
    delays: dict[str, timedelta]
    register: UInt64
    registers: list[UInt64]
    spare: UInt64 | None
    share: Annotated[float, Field(ge=0, le=1)]


class Sparse(IntEnum):
    ONE = 1


class TypedOwnPayloads(TestCase):
    def test_fields_number_in_declaration_order_like_the_rust_derive(self) -> None:
        file = FileDescriptorProto.FromString(message_class(Answer).DESCRIPTOR.file.serialized_pb)
        self.assertEqual((file.name, file.package, file.syntax), ("fixture/unit/Answer.proto", "fixture.unit", "proto3"))
        self.assertEqual(sorted(file.dependency), ["fixture/unit/Phase.proto", "fixture/unit/Station.proto"])
        fields = [
            (field.name, field.number, field.label, field.type, field.type_name, field.proto3_optional)
            for field in file.message_type[0].field
        ]
        self.assertEqual(
            fields,
            [
                ("east", 1, LABEL_OPTIONAL, FieldDescriptorProto.TYPE_DOUBLE, "", False),
                ("count", 2, LABEL_OPTIONAL, FieldDescriptorProto.TYPE_INT64, "", False),
                ("ok", 3, LABEL_OPTIONAL, FieldDescriptorProto.TYPE_BOOL, "", False),
                ("blob", 4, LABEL_OPTIONAL, FieldDescriptorProto.TYPE_BYTES, "", False),
                ("note", 5, LABEL_OPTIONAL, FieldDescriptorProto.TYPE_STRING, "", True),
                ("station", 6, LABEL_OPTIONAL, FieldDescriptorProto.TYPE_MESSAGE, ".fixture.unit.Station", False),
                ("stations", 7, LABEL_REPEATED, FieldDescriptorProto.TYPE_MESSAGE, ".fixture.unit.Station", False),
                ("samples", 8, LABEL_REPEATED, FieldDescriptorProto.TYPE_DOUBLE, "", False),
                ("phase", 9, LABEL_OPTIONAL, FieldDescriptorProto.TYPE_ENUM, ".fixture.unit.Phase", True),
                ("by_name", 10, LABEL_REPEATED, FieldDescriptorProto.TYPE_MESSAGE, ".fixture.unit.Answer.ByNameEntry", False),
            ],
        )
        # Only Optional Scalars and Enums Gain Synthetic Oneofs; Messages Carry Presence.
        self.assertEqual([oneof.name for oneof in file.message_type[0].oneof_decl], ["_note", "_phase"])
        self.assertTrue(file.message_type[0].nested_type[0].options.map_entry)

    def test_enums_open_with_zero_and_prefix_their_values(self) -> None:
        files = {file.name: file for file in message_types(message_class(Answer)).file}
        values = files["fixture/unit/Phase.proto"].enum_type[0].value
        self.assertEqual([(value.name, value.number) for value in values], [("PHASE_IDLE", 0), ("PHASE_MEASURING", 2)])

    def test_encode_then_decode_returns_an_equal_model(self) -> None:
        station = Station(name="north")
        for answer in (
            Answer(
                east=1.5,
                count=-3,
                ok=True,
                blob=b"\0",
                note="",
                station=station,
                stations=[station],
                samples=[0.5],
                phase=Phase.IDLE,
                by_name={"n": station},
            ),
            Answer(east=0, count=0, ok=False, blob=b"", note=None, station=None, stations=[], samples=[], phase=None, by_name={}),
        ):
            message = encode(answer)
            self.assertEqual(decode(Answer, type(message).FromString(message.SerializeToString())), answer)

    def test_text_choices_times_and_unsigned_integers_keep_their_values(self) -> None:
        kinds = {
            field.name: (field.type, field.message_type.full_name if field.message_type else "")
            for field in message_class(Calibration).DESCRIPTOR.fields
        }
        text, message = (FieldDescriptorProto.TYPE_STRING, ""), FieldDescriptorProto.TYPE_MESSAGE
        self.assertEqual([kinds[name] for name in ("color", "text", "mode", "modes", "day")], [text] * 5)
        self.assertEqual(kinds["at"], (message, "google.protobuf.Timestamp"))
        self.assertEqual(kinds["period"], (message, "google.protobuf.Duration"))
        self.assertEqual([kinds[name][0] for name in ("register", "registers", "spare")], [FieldDescriptorProto.TYPE_UINT64] * 3)
        instant = datetime(2026, 12, 22, 9, 30, 0, 250_000, tzinfo=UTC)
        for value in (
            Calibration(
                color=Color.BLUE,
                text=Text.NONE,
                mode="slow",
                modes=["fast", "slow"],
                day=date(2026, 12, 22),
                at=instant.astimezone(timezone(timedelta(hours=1))),
                last=instant,
                history=[instant],
                period=timedelta(milliseconds=-1500),
                delays={"settle": timedelta(seconds=2)},
                register=2**64 - 1,
                registers=[0, 2**63],
                spare=0,
                share=0.5,
            ),
            Calibration(
                color=Color.RED,
                text=None,
                mode="fast",
                modes=[],
                day=date.min,
                at=instant,
                last=None,
                history=[],
                period=timedelta(),
                delays={},
                register=0,
                registers=[],
                spare=None,
                share=0,
            ),
        ):
            encoded = encode(value)
            self.assertEqual(decode(Calibration, type(encoded).FromString(encoded.SerializeToString())), value)
        self.assertRaises(ValueError, decode, Calibration, message_class(Calibration)())
        self.assertRaisesRegex(ValueError, r"^Encode Naive\.at: Give the datetime a Time Zone$", encode, Naive(at=datetime(2026, 1, 1)))

    def test_reply_resolves_through_a_product_base_and_a_quoted_name(self) -> None:
        self.assertIs(reply_type(Ask), Answer)
        self.assertEqual(message_class(Ask).DESCRIPTOR.full_name, "fixture.unit.Ask")

    def test_unsupported_fields_are_refused_naming_the_field(self) -> None:
        for index, annotation in enumerate(
            (set[int], list[int] | None, dict[int, str], list[list[int]], int | str, Mixed, Sparse, Literal[1, 2])
        ):
            refused = create_model(f"Refused{index}", __base__=Fixture, value=annotation)
            self.assertRaisesRegex(ValueError, rf"^Declare Payload Refused{index}\.value: ", message_class, refused)

    def test_one_full_name_belongs_to_one_class(self) -> None:
        message_class(create_model("Claimed", __base__=Fixture))
        rival = create_model("Claimed", __base__=Fixture)
        self.assertRaisesRegex(ValueError, "Already Declares fixture.unit.Claimed; Rename One or Set Its package$", message_class, rival)


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
