# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Code-First Operation Payloads and the Protobuf Messages They Mirror."""

# === Imports === #

# Standard Library Imports
import re
import sys
from collections.abc import Callable
from datetime import UTC, date, datetime, timedelta
from enum import Enum
from functools import partial
from operator import attrgetter
from types import NoneType, UnionType
from typing import Annotated, Any, ClassVar, ForwardRef, Literal, NamedTuple, TypeVar, Union, Unpack, get_args, get_origin

# Third Party Imports
from google.protobuf.descriptor_pb2 import DescriptorProto, FieldDescriptorProto, FileDescriptorProto
from google.protobuf.descriptor_pool import DescriptorPool
from google.protobuf.duration_pb2 import Duration
from google.protobuf.empty_pb2 import Empty
from google.protobuf.message import Message
from google.protobuf.message_factory import GetMessageClass
from google.protobuf.timestamp_pb2 import Timestamp
from pydantic import BaseModel, ConfigDict, Field

# Local Imports

# Type Checking Imports

# === Public Exports === #

# === Constants === #

PACKAGE = "harmos.plugin.v1"
SCALARS: dict[object, FieldDescriptorProto.Type.ValueType] = {
    float: FieldDescriptorProto.TYPE_DOUBLE,
    int: FieldDescriptorProto.TYPE_INT64,
    bool: FieldDescriptorProto.TYPE_BOOL,
    str: FieldDescriptorProto.TYPE_STRING,
    bytes: FieldDescriptorProto.TYPE_BYTES,
    date: FieldDescriptorProto.TYPE_STRING,
}
# Marks the Integers That Cross as uint64.
UNSIGNED = "harmos.unsigned"
SUPPORTED = (
    "float, int, UInt64, bool, str, bytes, date, datetime, timedelta, an Int or Text Enum, a Text Literal, a Model, "
    "T | None, list[T] or dict[str, T]"
)
WELL_KNOWN: dict[object, type[Message]] = {datetime: Timestamp, timedelta: Duration}

# Code-First Types Share One Pool Apart From Generated Protocol Types.
POOL = DescriptorPool()
for known in WELL_KNOWN.values():
    POOL.AddSerializedFile(known.DESCRIPTOR.file.serialized_pb)
MESSAGES: dict[type, type[Message]] = {}
# Each Model's Field Plan Is Built With Its Message and Drives encode and decode.
PLANS: dict[type, tuple["FieldPlan", ...]] = {}
NAMES: dict[str, type] = {}
BUILDING: list[type] = []

# === Types === #

type _Shape = type[list] | type[dict] | None

# An Integer From 0 Through 2**64 - 1, Exact on the Wire Where a Plain int Is Signed.
UInt64 = Annotated[int, Field(ge=0, le=2**64 - 1), UNSIGNED]

# === Classes === #


class Model(BaseModel):
    """A Payload Whose Fields Become Protobuf Fields in Declaration Order; `package=` Sets Its Protobuf Package."""

    model_config = ConfigDict(extra="forbid")
    __harmos_package__: ClassVar[str] = PACKAGE

    def __init_subclass__(cls, *, package: str | None = None, **kwargs: Unpack[ConfigDict]) -> None:
        super().__init_subclass__(**kwargs)
        if package is not None:
            cls.__harmos_package__ = package


class Request[R: Model | None](Model):
    """An Operation Request Answered by `R`; `Request[None]` Replies With google.protobuf.Empty."""


class FieldPlan(NamedTuple):
    """How One Model Field Crosses Its Message Field; a None Converter Passes the Value Through."""

    name: str
    optional: bool
    encode: Callable[[Any], object] | None
    decode: Callable[[Any], object] | None


# === Public Functions === #


def reply_type(request: type[Request]) -> type[Model] | None:
    """Read `R` From the Nearest `Request[R]` Base; a Quoted Reply Resolves in the Request's Module."""
    for base in request.__mro__:
        metadata = getattr(base, "__pydantic_generic_metadata__", None) or {}
        origin, arguments = metadata.get("origin"), metadata.get("args", ())
        if origin is None or not issubclass(origin, Request) or isinstance(arguments[0], TypeVar):
            continue
        reply = arguments[0]
        if isinstance(reply, ForwardRef):
            reply = reply.__forward_arg__
        if isinstance(reply, str):
            try:
                reply = eval(reply, vars(sys.modules[request.__module__]))
            except NameError:
                raise ValueError(f"Declare Request {request.__name__}: Define {reply} at Module Level") from None
        if reply is None or reply is NoneType:
            return None
        if isinstance(reply, type) and issubclass(reply, Model):
            return reply
        raise TypeError(f"Declare Request {request.__name__}: Reply With a Model or None")
    raise TypeError(f"Declare Request {request.__name__}: Subclass Request[Reply] or Request[None]")


def message_class(model: type[Model]) -> type[Message]:
    """Build and Cache the Protobuf Message Class That Mirrors a Model, as the Rust Message Derive Does."""
    cached = MESSAGES.get(model)
    if cached is not None:
        return cached
    if not model.__pydantic_complete__:
        model.model_rebuild()
    package = model.__harmos_package__
    _claim(f"{package}.{model.__name__}", model)
    file = FileDescriptorProto(name=f"{package.replace('.', '/')}/{model.__name__}.proto", package=package, syntax="proto3")
    message = file.message_type.add(name=model.__name__)
    BUILDING.append(model)
    try:
        plan = tuple(
            # Pydantic Moves a Field's Own Annotated Metadata Off Its Annotation.
            _field(file, message, model, field, UInt64 if UNSIGNED in info.metadata else info.annotation, number)
            for number, (field, info) in enumerate(model.model_fields.items(), start=1)
        )
    finally:
        BUILDING.pop()
    POOL.Add(file)
    result = GetMessageClass(POOL.FindMessageTypeByName(f"{package}.{model.__name__}"))
    PLANS[model] = plan
    MESSAGES[model] = result
    return result


def encode(value: Model | None) -> Message:
    """Encode a Model as Its Message; None Encodes as google.protobuf.Empty."""
    if value is None:
        return Empty()
    if not isinstance(value, Model):
        raise TypeError(f"Encode Payload: Pass a Model, Not {type(value).__name__}")
    kind = message_class(type(value))
    return kind(**_fields(type(value), value))


def decode[M: Model](model: type[M], message: Message) -> M:
    """Decode a Message Into Its Model; Absent Optional Fields Decode as None."""
    message_class(model)
    values: dict[str, object] = {}
    for name, optional, _, convert in PLANS[model]:
        if optional and not message.HasField(name):
            values[name] = None
        else:
            item = getattr(message, name)
            values[name] = item if convert is None else convert(item)
    return model.model_validate(values)


# === Private Functions === #


def _claim(name: str, kind: type) -> None:
    owner = NAMES.setdefault(name, kind)
    if owner is not kind:
        raise ValueError(
            f"Declare Payload {kind.__qualname__}: {owner.__module__}.{owner.__qualname__} Already Declares {name}; "
            "Rename One or Set Its package"
        )


def _field(
    file: FileDescriptorProto, message: DescriptorProto, owner: type[Model], field: str, annotation: object, number: int
) -> FieldPlan:
    entry = message.field.add(name=field, number=number, label=FieldDescriptorProto.LABEL_OPTIONAL)
    origin, arguments = get_origin(annotation), get_args(annotation)
    type_name, element, shape, optional = "", annotation, None, False
    if origin in (Union, UnionType) and len(arguments) == 2 and NoneType in arguments:
        element, optional = arguments[0] if arguments[1] is NoneType else arguments[1], True
        entry.type, type_name = _element(file, owner, field, element)
        # Messages Carry Presence Already, So Only Scalars and Enums Gain a Synthetic Oneof.
        if entry.type != FieldDescriptorProto.TYPE_MESSAGE:
            entry.proto3_optional = True
            entry.oneof_index = len(message.oneof_decl)
            message.oneof_decl.add(name=f"_{field}")
    elif origin is list:
        element, shape = arguments[0], list
        entry.label = FieldDescriptorProto.LABEL_REPEATED
        entry.type, type_name = _element(file, owner, field, element)
    elif origin is dict and arguments[0] is str:
        element, shape = arguments[1], dict
        pair = message.nested_type.add(name="".join(part[:1].upper() + part[1:] for part in field.split("_")) + "Entry")
        pair.options.map_entry = True
        pair.field.add(name="key", number=1, label=FieldDescriptorProto.LABEL_OPTIONAL, type=FieldDescriptorProto.TYPE_STRING)
        value = pair.field.add(name="value", number=2, label=FieldDescriptorProto.LABEL_OPTIONAL)
        value.type, value_name = _element(file, owner, field, element)
        if value_name:
            value.type_name = value_name
        entry.label = FieldDescriptorProto.LABEL_REPEATED
        entry.type, type_name = FieldDescriptorProto.TYPE_MESSAGE, f".{file.package}.{message.name}.{pair.name}"
    else:
        entry.type, type_name = _element(file, owner, field, annotation)
    if type_name:
        entry.type_name = type_name
    if get_origin(element) is Annotated:
        element = get_args(element)[0]
    # Nested Models Encode as Keyword Dicts the Message Constructor Builds in Place; Enums Cross as Their Int Values.
    if isinstance(element, type) and issubclass(element, Model):
        return FieldPlan(field, optional, _each(shape, partial(_fields, element)), _each(shape, partial(decode, element)))
    if isinstance(element, type) and issubclass(element, Enum):
        return FieldPlan(field, optional, _each(shape, attrgetter("value")), shape)
    if element is date:
        return FieldPlan(field, optional, _each(shape, date.isoformat), shape)
    if element is datetime:
        return FieldPlan(field, optional, _each(shape, partial(_instant, owner, field)), _each(shape, _moment))
    if element is timedelta:
        return FieldPlan(field, optional, _each(shape, _span), _each(shape, lambda value: value.ToTimedelta()))
    return FieldPlan(field, optional, None, shape)


def _element(
    file: FileDescriptorProto, owner: type[Model], field: str, annotation: object
) -> tuple[FieldDescriptorProto.Type.ValueType, str]:
    if get_origin(annotation) is Annotated:
        if UNSIGNED in get_args(annotation):
            return FieldDescriptorProto.TYPE_UINT64, ""
        annotation = get_args(annotation)[0]
    if get_origin(annotation) is Literal and all(type(value) is str for value in get_args(annotation)):
        return FieldDescriptorProto.TYPE_STRING, ""
    known = WELL_KNOWN.get(annotation)
    if known is not None:
        _depend(file, known.DESCRIPTOR.file.name)
        return FieldDescriptorProto.TYPE_MESSAGE, f".{known.DESCRIPTOR.full_name}"
    if annotation in SCALARS:
        return SCALARS[annotation], ""
    if isinstance(annotation, type) and issubclass(annotation, Enum):
        if len(annotation) and all(isinstance(member.value, str) for member in annotation):
            return FieldDescriptorProto.TYPE_STRING, ""
        return FieldDescriptorProto.TYPE_ENUM, _enum(file, owner, field, annotation)
    if isinstance(annotation, type) and issubclass(annotation, Model):
        if annotation is owner:
            return FieldDescriptorProto.TYPE_MESSAGE, f".{file.package}.{owner.__name__}"
        if annotation in BUILDING:
            raise ValueError(f"Declare Payload {owner.__name__}.{field}: Break the Cycle Through {annotation.__name__}")
        nested = message_class(annotation).DESCRIPTOR
        _depend(file, nested.file.name)
        return FieldDescriptorProto.TYPE_MESSAGE, f".{nested.full_name}"
    raise ValueError(f"Declare Payload {owner.__name__}.{field}: Use {SUPPORTED}")


def _enum(file: FileDescriptorProto, owner: type[Model], field: str, kind: type[Enum]) -> str:
    # Each Enum Lives in Its Own File in the Package of the Model That Uses It.
    name = f"{file.package}.{kind.__name__}"
    location = f"{file.package.replace('.', '/')}/{kind.__name__}.proto"
    if NAMES.get(name) is not kind:
        members = list(kind)
        if any(type(member.value) is not int for member in members):
            raise ValueError(f"Declare Payload {owner.__name__}.{field}: Give {kind.__name__} Only Int or Only Text Values")
        if all(member.value != 0 for member in members):
            raise ValueError(f"Declare Payload {owner.__name__}.{field}: Give {kind.__name__} a Zero Member")
        _claim(name, kind)
        # Proto3 Opens With Zero; Prefixed Value Names Keep Enums in One Package Apart.
        prefix = re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])", "_", kind.__name__).upper() + "_"
        definition = FileDescriptorProto(name=location, package=file.package, syntax="proto3")
        values = definition.enum_type.add(name=kind.__name__).value
        for member in sorted(members, key=lambda member: member.value != 0):
            label = member.name.upper()
            values.add(name=label if label.startswith(prefix) else prefix + label, number=member.value)
        POOL.Add(definition)
    _depend(file, location)
    return f".{name}"


def _instant(owner: type[Model], field: str, value: datetime) -> dict[str, int]:
    if value.utcoffset() is None:
        raise ValueError(f"Encode {owner.__name__}.{field}: Give the datetime a Time Zone")
    instant = Timestamp()
    instant.FromDatetime(value)
    return {"seconds": instant.seconds, "nanos": instant.nanos}


def _moment(value: Timestamp) -> datetime:
    return value.ToDatetime(tzinfo=UTC)


def _span(value: timedelta) -> dict[str, int]:
    span = Duration()
    span.FromTimedelta(value)
    return {"seconds": span.seconds, "nanos": span.nanos}


def _depend(file: FileDescriptorProto, dependency: str) -> None:
    if dependency != file.name and dependency not in file.dependency:
        file.dependency.append(dependency)


def _fields(model: type[Model], value: Model) -> dict[str, object]:
    fields: dict[str, object] = {}
    for name, _, convert, _ in PLANS[model]:
        item = getattr(value, name)
        if item is not None:
            fields[name] = item if convert is None else convert(item)
    return fields


def _each(shape: _Shape, convert: Callable[[Any], object]) -> Callable[[Any], object]:
    if shape is list:
        return lambda items: [convert(item) for item in items]
    if shape is dict:
        return lambda items: {key: convert(item) for key, item in items.items()}
    return convert


# === Entry Point === #
