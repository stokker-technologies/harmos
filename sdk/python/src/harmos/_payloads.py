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
from enum import Enum
from types import NoneType, UnionType
from typing import ClassVar, ForwardRef, TypeVar, Union, Unpack, get_args, get_origin

# Third Party Imports
from google.protobuf.descriptor_pb2 import DescriptorProto, FieldDescriptorProto, FileDescriptorProto
from google.protobuf.descriptor_pool import DescriptorPool
from google.protobuf.empty_pb2 import Empty
from google.protobuf.message import Message
from google.protobuf.message_factory import GetMessageClass
from pydantic import BaseModel, ConfigDict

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
}
SUPPORTED = "float, int, bool, str, bytes, an Int Enum, a Model, T | None, list[T] or dict[str, T]"

# Code-First Types Share One Pool Apart From Generated Protocol Types.
POOL = DescriptorPool()
MESSAGES: dict[type, type[Message]] = {}
NAMES: dict[str, type] = {}
BUILDING: list[type] = []

# === Types === #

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
        for number, (field, info) in enumerate(model.model_fields.items(), start=1):
            _field(file, message, model, field, info.annotation, number)
    finally:
        BUILDING.pop()
    POOL.Add(file)
    result = GetMessageClass(POOL.FindMessageTypeByName(f"{package}.{model.__name__}"))
    MESSAGES[model] = result
    return result


def encode(value: Model | None) -> Message:
    """Encode a Model as Its Message; None Encodes as google.protobuf.Empty."""
    if value is None:
        return Empty()
    if not isinstance(value, Model):
        raise TypeError(f"Encode Payload: Pass a Model, Not {type(value).__name__}")
    message = message_class(type(value))()
    _fill(message, value)
    return message


def decode[M: Model](model: type[M], message: Message) -> M:
    """Decode a Message Into Its Model; Absent Optional Fields Decode as None."""
    values: dict[str, object] = {}
    for field in message.DESCRIPTOR.fields:
        annotation = model.model_fields[field.name].annotation
        item = getattr(message, field.name)
        kind = field.message_type
        if kind is not None and kind.GetOptions().map_entry:
            nested = kind.fields_by_name["value"].message_type is not None
            values[field.name] = {key: decode(_model(annotation), value) if nested else value for key, value in item.items()}
        elif field.is_repeated:
            values[field.name] = [decode(_model(annotation), value) if kind is not None else value for value in item]
        elif field.has_presence and not message.HasField(field.name) and (kind is None or NoneType in get_args(annotation)):
            values[field.name] = None
        else:
            values[field.name] = decode(_model(annotation), item) if kind is not None else item
    return model.model_validate(values)


# === Private Functions === #


def _claim(name: str, kind: type) -> None:
    owner = NAMES.setdefault(name, kind)
    if owner is not kind:
        raise ValueError(
            f"Declare Payload {kind.__qualname__}: {owner.__module__}.{owner.__qualname__} Already Declares {name}; "
            "Rename One or Set Its package"
        )


def _field(file: FileDescriptorProto, message: DescriptorProto, owner: type[Model], field: str, annotation: object, number: int) -> None:
    entry = message.field.add(name=field, number=number, label=FieldDescriptorProto.LABEL_OPTIONAL)
    origin, arguments = get_origin(annotation), get_args(annotation)
    type_name = ""
    if origin in (Union, UnionType) and len(arguments) == 2 and NoneType in arguments:
        entry.type, type_name = _element(file, owner, field, arguments[0] if arguments[1] is NoneType else arguments[1])
        # Messages Carry Presence Already, So Only Scalars and Enums Gain a Synthetic Oneof.
        if entry.type != FieldDescriptorProto.TYPE_MESSAGE:
            entry.proto3_optional = True
            entry.oneof_index = len(message.oneof_decl)
            message.oneof_decl.add(name=f"_{field}")
    elif origin is list:
        entry.label = FieldDescriptorProto.LABEL_REPEATED
        entry.type, type_name = _element(file, owner, field, arguments[0])
    elif origin is dict and arguments[0] is str:
        pair = message.nested_type.add(name="".join(part[:1].upper() + part[1:] for part in field.split("_")) + "Entry")
        pair.options.map_entry = True
        pair.field.add(name="key", number=1, label=FieldDescriptorProto.LABEL_OPTIONAL, type=FieldDescriptorProto.TYPE_STRING)
        value = pair.field.add(name="value", number=2, label=FieldDescriptorProto.LABEL_OPTIONAL)
        value.type, value_name = _element(file, owner, field, arguments[1])
        if value_name:
            value.type_name = value_name
        entry.label = FieldDescriptorProto.LABEL_REPEATED
        entry.type, type_name = FieldDescriptorProto.TYPE_MESSAGE, f".{file.package}.{message.name}.{pair.name}"
    else:
        entry.type, type_name = _element(file, owner, field, annotation)
    if type_name:
        entry.type_name = type_name


def _element(
    file: FileDescriptorProto, owner: type[Model], field: str, annotation: object
) -> tuple[FieldDescriptorProto.Type.ValueType, str]:
    if annotation in SCALARS:
        return SCALARS[annotation], ""
    if isinstance(annotation, type) and issubclass(annotation, Enum):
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
            raise ValueError(f"Declare Payload {owner.__name__}.{field}: Give {kind.__name__} Only Int Values")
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


def _depend(file: FileDescriptorProto, dependency: str) -> None:
    if dependency != file.name and dependency not in file.dependency:
        file.dependency.append(dependency)


def _fill(message: Message, value: Model) -> None:
    for field in message.DESCRIPTOR.fields:
        item = getattr(value, field.name)
        kind = field.message_type
        if item is None:
            continue
        if kind is not None and kind.GetOptions().map_entry:
            target = getattr(message, field.name)
            for key, nested in item.items():
                if isinstance(nested, Model):
                    _fill(target[key], nested)
                else:
                    target[key] = _scalar(nested)
        elif field.is_repeated:
            target = getattr(message, field.name)
            for nested in item:
                if isinstance(nested, Model):
                    _fill(target.add(), nested)
                else:
                    target.append(_scalar(nested))
        elif isinstance(item, Model):
            getattr(message, field.name).SetInParent()
            _fill(getattr(message, field.name), item)
        else:
            setattr(message, field.name, _scalar(item))


def _scalar(value: object) -> object:
    return value.value if isinstance(value, Enum) else value


def _model(annotation: object) -> type[Model]:
    # The Model Inside Point, Point | None, list[Point] or dict[str, Point].
    for item in (annotation, *get_args(annotation)):
        if isinstance(item, type) and issubclass(item, Model):
            return item
    raise TypeError(f"Decode Payload: {annotation} Holds No Model")


# === Entry Point === #
