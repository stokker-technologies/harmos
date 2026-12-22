# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Remote Plugin Declarations Construction and Plain gRPC Serving."""

# === Imports === #

# Standard Library Imports
import asyncio
import inspect
import logging
import os
import re
import sys
import threading
import traceback
from asyncio import Queue, Task
from collections.abc import AsyncIterator, Awaitable, Callable, Sequence
from hashlib import sha256
from importlib.metadata import version
from typing import Protocol, cast

# Third Party Imports
import grpc
from google.protobuf.descriptor_pb2 import FileDescriptorProto
from google.protobuf.descriptor_pool import DescriptorPool
from google.protobuf.duration_pb2 import Duration
from google.protobuf.empty_pb2 import Empty
from google.protobuf.message import DecodeError, Message
from google.protobuf.timestamp_pb2 import Timestamp
from grpc import StatusCode
from grpc.aio import Server, ServicerContext

# Local Imports
from harmos._generated.proto.model.v1.description_pb2 import Declarations
from harmos._generated.proto.model.v1.operation_pb2 import VISIBILITY_PRIVATE, VISIBILITY_PROTECTED, VISIBILITY_PUBLIC
from harmos._generated.proto.model.v1.setting_pb2 import SettingDeclaration, SettingsDeclarations
from harmos._generated.proto.plugin.v1 import stream_pb2
from harmos._generated.proto.plugin.v1.files_pb2 import FilesListRequest, FilesListResponse, FilesReadRequest, FilesReadResponse
from harmos._generated.proto.plugin.v1.instance_pb2 import (
    InstanceGetRequest,
    InstanceGetResponse,
    InstanceInvokeRequest,
    InstanceInvokeResponse,
    InstanceSamplesRequest,
    InstanceSamplesResponse,
    InstanceStopRequest,
    InstanceStopResponse,
)
from harmos._generated.proto.plugin.v1.invocation_pb2 import Request, Response
from harmos._generated.proto.plugin.v1.launches_pb2 import LaunchesAnnounceRequest
from harmos._generated.proto.plugin.v1.launches_pb2_grpc import LaunchesStub
from harmos._generated.proto.plugin.v1.stream_pb2 import CollectionBatch, CollectionDemandResponse, Sample, SampleBatch

from ._columns import Columns, OversizedSampleError, append, batches, extract
from ._contracts import Lane, Operation, Stream, Window, message_types
from ._generated.host import HostOperation, host_requirement
from ._generated.proto.model.v1.transfer_pb2 import StorageTransferSettings
from ._invocation import Context, Handler, OperationError, ProtocolError, Publisher, validate_timestamp
from ._payloads import Model, decode, encode
from ._source import FILES_LIST, FILES_READ, list_files, read_file
from ._transfer import message_bytes

# Type Checking Imports

# === Public Exports === #

# === Constants === #

_LOG = logging.getLogger("harmos.plugin")
# Stop Answers Only Once Cleanup Has Completed, So a Launched Process Then Has This Long to Exit on Its Own.
_EXIT_AFTER_STOP = 2.0

STARTED_AT = Timestamp()
STARTED_AT.GetCurrentTime()

# === Types === #

type Observer = Callable[[Context], Awaitable[Message]]
type WindowObserver = Callable[[Context, Window], Awaitable[Message]]
type Collector = Callable[[Context], Awaitable[Sequence[tuple[str, Message]]]]
type Producer = Callable[[Context, Publisher], Awaitable[None]]
type Hook = Callable[[Context], Awaitable[None]]

# === Classes === #


class Registration(Protocol):
    def register(self, ctx: "Registrar") -> None: ...


class Registrar:
    """Declaration-Only Accumulation; Runtime Facilities Are Unavailable."""

    def __init__(self) -> None:
        self.operations: list[tuple[Operation[Message, Message], Handler]] = []
        self.streams: list[tuple[Stream, Observer | WindowObserver | Collector | Producer, bool]] = []
        self.hooks: dict[str, list[Hook]] = {}
        self.requires: list[Operation] = []
        self.sections: list[Message] = []
        self.settings: list[SettingDeclaration] = []
        self.messages: list[type[Message]] = []

    def register(self, item: Registration) -> None:
        item.register(self)


class Catalog:
    def __init__(
        self,
        instance: object,
        *,
        requires: Sequence[Operation | HostOperation] = (),
        sections: Sequence[Message] = (),
        settings: Sequence[SettingDeclaration] = (),
        messages: Sequence[type[Message]] = (),
    ) -> None:
        self.instance = instance
        self.requires = tuple(
            host_requirement(requirement) if isinstance(requirement, HostOperation) else requirement for requirement in requires
        )
        self.sections = tuple(sections)
        self.settings = tuple(settings)
        self.messages = tuple(messages)

    def _registrations(
        self,
    ) -> tuple[
        list[tuple[Operation[Message, Message], Handler]], list[tuple[Stream, Observer | WindowObserver | Collector | Producer, bool]]
    ]:
        # Preserve Declaration Order While Honoring Subclass Overrides.
        methods = {}
        for cls in reversed(type(self.instance).__mro__):
            methods.update(vars(cls))
        operations: list[tuple[Operation[Message, Message], Handler]] = []
        streams: list[tuple[Stream, Observer | WindowObserver | Collector | Producer, bool]] = []
        for name, method in methods.items():
            definition = getattr(method, "__harmos_operation__", None)
            if isinstance(definition, Operation):
                operations.append((cast(Operation[Message, Message], definition), cast(Handler, getattr(self.instance, name))))
            definition = getattr(method, "__harmos_observer__", None)
            if isinstance(definition, Stream):
                streams.append((definition, cast(Observer, getattr(self.instance, name)), True))
            definition = getattr(method, "__harmos_publisher__", None)
            if isinstance(definition, Stream):
                streams.append((definition, cast(Producer, getattr(self.instance, name)), False))
        return operations, streams

    def register(self, ctx: Registrar) -> None:
        operations, streams = self._registrations()
        ctx.operations.extend(operations)
        ctx.streams.extend(streams)
        for name in ("initialize", "finalize"):
            hook = getattr(self.instance, name, None)
            if hook is None:
                continue
            if not inspect.iscoroutinefunction(hook):
                raise ValueError(f"Register {name}: Define an Async Lifecycle Hook")
            ctx.hooks.setdefault(name, []).append(cast(Hook, hook))
        ctx.requires.extend(self.requires)
        ctx.sections.extend(self.sections)
        ctx.settings.extend(self.settings)
        ctx.messages.extend(self.messages)


class Plugin:
    def __init__(
        self,
        *,
        id: str,
        version: str,
        register: Callable[[Registrar], None],
        lanes: Sequence[Lane] = (),
        transfer: StorageTransferSettings | None = None,
        failure_mapper: Callable[[Exception], OperationError | None] | None = None,
    ) -> None:
        self.id = id
        self.failure_mapper = failure_mapper
        self.lanes = tuple(lanes)
        self.version = version
        registrar = Registrar()
        register(registrar)
        self._operations = list(registrar.operations)
        self._streams = list(registrar.streams)
        self._served: dict[type, Operation] = {}
        for definition, _ in self._operations:
            if definition.id in (f"{id}.initialize", f"{id}.finalize"):
                raise ValueError(f"Register {definition.id}: Lifecycle Operation Names Are Reserved; Define an Async Hook Instead")
            if definition.id in (f"{id}.{FILES_LIST}", f"{id}.{FILES_READ}"):
                raise ValueError(f"Register {definition.id}: The Built-In File Service Reserves This Name; Choose Another")
            if definition.models is None:
                continue
            request = definition.models[0]
            if request in self._served:
                raise ValueError(
                    f"Register {definition.id}: {self._served[request].id} Already Serves {request.__name__}; Declare Another Request"
                )
            self._served[request] = definition
        for name, hooks in registrar.hooks.items():
            definition = Operation(f"{id}.{name}", Empty, Empty, VISIBILITY_PROTECTED)
            self._operations.append((cast(Operation[Message, Message], definition), _lifecycle(hooks)))
        # Every Plugin Serves Its Files to Its Host Only.
        files = (
            (FILES_LIST, FilesListRequest, FilesListResponse, list_files),
            (FILES_READ, FilesReadRequest, FilesReadResponse, read_file),
        )
        for suffix, request, response, serve in files:
            definition = Operation(f"{id}.{suffix}", request, response, VISIBILITY_PROTECTED)
            self._operations.append((cast(Operation[Message, Message], definition), cast(Handler, serve)))
        self.requires = tuple(registrar.requires)
        self.sections = tuple(registrar.sections)
        self.settings = tuple(registrar.settings)
        self.messages = tuple(registrar.messages)
        self.transfer = StorageTransferSettings()
        if transfer is not None:
            self.transfer.CopyFrom(transfer)

    def _registrations(
        self,
    ) -> tuple[
        list[tuple[Operation[Message, Message], Handler]], list[tuple[Stream, Observer | WindowObserver | Collector | Producer, bool]]
    ]:
        return self._operations, self._streams

    def declarations(self) -> Declarations:
        if not re.fullmatch(r"[a-z0-9._]+", self.id):
            raise ValueError("Plugin Identity Must Be Lowercase with Dots or Underscores")
        core = r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
        prerelease = r"(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
        if not re.fullmatch(core + rf"(?:-{prerelease}(?:\.{prerelease})*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?", self.version):
            raise ValueError("Invalid Plugin Version")
        declarations = Declarations()
        lanes: dict[str, Lane] = {}
        for lane in self.lanes:
            if lane.name in lanes:
                raise ValueError(f"Declare Lane {lane.name!r}: Declare Each Name Once")
            lanes[lane.name] = lane
            declarations.lanes.add().CopyFrom(lane.declaration())
        files: dict[str, FileDescriptorProto] = {}
        _merge(files, *self.messages)
        operations, streams = self._registrations()
        for definition, _ in operations:
            if definition.lane is not None:
                lane = definition.lane
                if definition.id in (f"{self.id}.initialize", f"{self.id}.finalize"):
                    raise ValueError(f"Register {definition.id} Lane {lane.name!r}: Remove the Lifecycle Lane Assignment")
                if lanes.get(lane.name) != lane:
                    raise ValueError(f"Register {definition.id} Lane {lane.name!r}: Declare This Lane in the Plugin")
            if definition.watch:
                raise ValueError(f"Register {definition.id}: Plugin Operations Are Unary")
            if definition.visibility not in (VISIBILITY_PRIVATE, VISIBILITY_PROTECTED, VISIBILITY_PUBLIC):
                raise ValueError(f"Invalid Visibility: {definition.id}")
            declarations.operations.add().CopyFrom(definition.contract())
            _merge(files, definition.request, definition.response)
        for definition in self.requires:
            declarations.requires.add(id=definition.id, fingerprint=definition.fingerprint)
            _merge(files, definition.request, definition.response)
        for definition, _, observing in streams:
            interval = definition.interval
            if observing and interval is None and not definition.interval_setting:
                raise ValueError(f"Observer Interval Required: {definition.id}")
            if interval is not None:
                if not 0 <= interval.seconds <= 315_576_000_000 or not 0 <= interval.nanos < 1_000_000_000:
                    raise ValueError("Invalid Observer Interval")
                if interval.seconds == 0 and interval.nanos == 0:
                    raise ValueError("Positive Observer Interval Required")
            for member in definition.members or (definition,):
                declarations.streams.add().CopyFrom(member.declaration())
                _merge(files, member.row)
        sections = list(self.sections)
        if self.settings:
            sections.append(SettingsDeclarations(values=self.settings))
        for section in sections:
            declarations.sections.add(type=section.DESCRIPTOR.full_name, payload=section.SerializeToString())
            _merge(files, type(section))
        for entries, key in (
            (declarations.operations, "id"),
            (declarations.requires, "id"),
            (declarations.streams, "id"),
            (declarations.sections, "type"),
        ):
            names = [getattr(entry, key) for entry in entries]
            if any(not name for name in names) or len(set(names)) != len(names):
                raise ValueError("Duplicate or Empty Declarations Identifier")
        declarations.types.file.extend(files.values())
        pool = DescriptorPool()
        installed = set()

        def install(name: str) -> None:
            if name in installed:
                return
            definition = files[name]
            for dependency in definition.dependency:
                install(dependency)
            pool.Add(definition)
            installed.add(name)

        for name in files:
            install(name)
        declarations.digest = sha256(declarations.SerializeToString(deterministic=True)).digest()
        return declarations

    async def start(self, address: str) -> "Endpoint":
        """Bind the Author's Address; the Host Invokes Lifecycle Operations Before Stop."""
        stopped = asyncio.Event()
        service = _Service(self, self.declarations(), stopped)
        maximum = message_bytes(self.transfer)
        server = grpc.aio.server(options=[("grpc.max_send_message_length", maximum), ("grpc.max_receive_message_length", maximum)])
        server.add_generic_rpc_handlers(
            (
                grpc.method_handlers_generic_handler(
                    "harmos.plugin.v1.Instance",
                    {
                        "Get": grpc.unary_unary_rpc_method_handler(
                            service.get,
                            request_deserializer=InstanceGetRequest.FromString,
                            response_serializer=InstanceGetResponse.SerializeToString,
                        ),
                        "Stop": grpc.unary_unary_rpc_method_handler(
                            service.stop,
                            request_deserializer=InstanceStopRequest.FromString,
                            response_serializer=InstanceStopResponse.SerializeToString,
                        ),
                        "Invoke": grpc.stream_stream_rpc_method_handler(
                            service.invoke,
                            request_deserializer=InstanceInvokeRequest.FromString,
                            response_serializer=InstanceInvokeResponse.SerializeToString,
                        ),
                        "Samples": grpc.stream_stream_rpc_method_handler(
                            service.samples,
                            request_deserializer=InstanceSamplesRequest.FromString,
                            response_serializer=InstanceSamplesResponse.SerializeToString,
                        ),
                    },
                ),
            )
        )
        port = server.add_insecure_port(address)
        if not port:
            raise ValueError(f"Cannot Bind: {address}")
        await server.start()
        host = address.rsplit(":", 1)[0]
        return Endpoint(server, f"{host}:{port}", stopped)

    async def run(self, address: str = "127.0.0.1:0") -> None:
        """Serve Until Stop; With Launch Credentials, Announce the Bound Address to the Host Once."""
        launch = _launch()
        if launch is not None:
            # The Host Forwards Each Line as It Arrives; a Block-Buffered Pipe Would Hold Output Until Exit or Lose It on a Kill.
            for stream in (sys.stdout, sys.stderr):
                reconfigure = getattr(stream, "reconfigure", None)
                if reconfigure is not None:
                    reconfigure(line_buffering=True)
        endpoint = await self.start(address)
        try:
            if launch is not None:
                await _announce(*launch, endpoint.address)
            await endpoint._stopped.wait()
        finally:
            await endpoint.stop()
            if launch is not None:
                _end_after_stop(_EXIT_AFTER_STOP)


class Endpoint:
    def __init__(self, server: Server, address: str, stopped: asyncio.Event) -> None:
        self.server = server
        self.address = address
        self._stopped = stopped

    async def stop(self) -> None:
        await self.server.stop(None)
        self._stopped.set()


class _FaultError(Exception):
    def __init__(self, code: StatusCode, message: str) -> None:
        self.code = code
        self.message = message


class _SamplesOutput:
    def __init__(self, output: Queue[Sample | InstanceSamplesResponse | _FaultError | None]) -> None:
        self.output = output
        self.active = True

    async def put(self, frame: InstanceInvokeResponse | _FaultError) -> None:
        if not self.active:
            raise ProtocolError("Call Samples Child: Window Already Answered")
        if isinstance(frame, _FaultError):
            await self.output.put(frame)
            return
        kind = frame.WhichOneof("frame")
        if kind == "child":
            response = InstanceSamplesResponse(child=frame.child)
        elif kind == "child_cancel":
            response = InstanceSamplesResponse(child_cancel=frame.child_cancel)
        elif kind == "child_demand":
            response = InstanceSamplesResponse(child_demand=frame.child_demand)
        else:
            raise ProtocolError("Call Samples Child: Child Frame Required")
        await self.output.put(response)


class _SamplesScope:
    def __init__(
        self,
        stream: str,
        scope: str,
        plugin: str,
        requires: dict[str, bytes],
        served: dict[type, Operation],
        instance: object | None,
    ) -> None:
        self.stream = stream
        self.scope = scope
        self.plugin = plugin
        self.requires = requires
        self.served = served
        self.instance = instance
        self.context: Context | None = None
        self.answering: Task[None] | None = None
        self.next = [0]
        self.retired: set[int] = set()
        self.wind_down = asyncio.Event()
        self.active = False
        self.reported: str | None = None


class _Sampling:
    def __init__(self, definition: Stream) -> None:
        self.definition = definition
        self.active = 0
        self.lock = asyncio.Lock()

    async def change(self, scope: _SamplesScope, start: bool) -> None:
        if scope.active == start:
            return
        # The Shared Count Covers All Scopes Sampling This Observer.
        async with self.lock:
            hook = None
            cancelled = False
            if start and self.active == 0:
                hook = self.definition.on_start
            if not start:
                scope.active = False
                self.active -= 1
                if self.active == 0:
                    hook = self.definition.on_stop
            if hook is not None:
                context = Context(Request(operation=scope.stream, scope=scope.scope), scope.plugin, scope.requires, served=scope.served)
                context._instance = scope.instance
                running = asyncio.ensure_future(hook(context))
                try:
                    await asyncio.shield(running)
                except asyncio.CancelledError:
                    # Settle Acquisition or Cleanup Before Releasing Its Shared Ownership.
                    await running
                    cancelled = True
            if start:
                self.active += 1
                scope.active = True
            if cancelled:
                raise asyncio.CancelledError


class _Service:
    def __init__(self, plugin: Plugin, declarations: Declarations, stopped: asyncio.Event) -> None:
        self.stopped = stopped
        self.failure_mapper = plugin.failure_mapper
        self.description = InstanceGetResponse(
            id=plugin.id,
            version=plugin.version,
            started_at=STARTED_AT,
            declarations=declarations,
            revision=1,
            sdk="harmos_python",
            sdk_version=version("harmos-sdk"),
            message_bytes=message_bytes(plugin.transfer),
        )
        operations, streams = plugin._registrations()
        self.operations = {definition.id: (definition, handler) for definition, handler in operations}
        self.streams = {definition.id: (definition, handler, observing) for definition, handler, observing in streams}
        self.sampling = {definition.id: _Sampling(definition) for definition, _, observing in streams if observing}
        self.requires = {requirement.id: requirement.fingerprint for requirement in declarations.requires}
        self.served = plugin._served

    async def get(self, request: InstanceGetRequest, context: ServicerContext) -> InstanceGetResponse:
        if request.revision == 0:
            await context.abort(StatusCode.INVALID_ARGUMENT, "Revision Must Be at Least One")
        return self.description

    async def stop(self, request: InstanceStopRequest, context: ServicerContext) -> InstanceStopResponse:
        context.add_done_callback(lambda _: self.stopped.set())
        return InstanceStopResponse()

    async def invoke(self, request_iterator: AsyncIterator[InstanceInvokeRequest], context: ServicerContext) -> None:
        first = await anext(request_iterator, None)
        if first is None or first.WhichOneof("frame") != "request":
            await context.abort(StatusCode.INVALID_ARGUMENT, "Request Must Be First")
            return
        request = first.request
        if not request.invocation or request.attempt == 0:
            await context.abort(StatusCode.INVALID_ARGUMENT, "Invocation and Attempt Are Required")
        registered = self.operations.get(request.operation)
        if registered is None:
            await context.abort(StatusCode.NOT_FOUND, "Unknown Operation")
            return
        definition, handler = registered
        try:
            value = definition.request.FromString(request.payload)
        except DecodeError as error:
            await context.abort(StatusCode.INVALID_ARGUMENT, str(error))

        await context.send_initial_metadata(())
        output = Queue(maxsize=1)
        execution = Context(request, self.description.id, self.requires, output, served=self.served)
        execution._instance = getattr(handler, "__self__", None)
        running = asyncio.create_task(_execute(handler, execution, value, definition, output, self.failure_mapper))
        execution._running = running
        reading = asyncio.create_task(_read_invoke(request_iterator, execution, output))
        try:
            while True:
                frame = await output.get()
                if isinstance(frame, _FaultError):
                    await context.abort(frame.code, frame.message)
                await context.write(frame)
                if frame.WhichOneof("frame") == "response":
                    return
        finally:
            await _release(execution, running, reading)

    async def samples(self, request_iterator: AsyncIterator[InstanceSamplesRequest], context: ServicerContext) -> None:
        first = await anext(request_iterator, None)
        if first is None or first.WhichOneof("frame") != "open":
            await context.abort(StatusCode.INVALID_ARGUMENT, "Open Must Be First")
            return
        registered = self.streams.get(first.open.stream)
        if registered is None:
            await context.abort(StatusCode.NOT_FOUND, "Unknown Stream")
            return
        definition, handler, observing = registered
        await context.send_initial_metadata(())
        output: Queue[Sample | InstanceSamplesResponse | _FaultError | None] = Queue(maxsize=1)
        windows: Queue[tuple[Window, Context]] = Queue(maxsize=1)
        scope = _SamplesScope(
            first.open.stream, first.open.scope, self.description.id, self.requires, self.served, getattr(handler, "__self__", None)
        )
        sampling = self.sampling.get(definition.id)
        reading = asyncio.create_task(_read_publish(request_iterator, definition, observing, scope, windows, output, sampling))
        running = asyncio.create_task(_produce(handler, scope, definition, observing, windows, output, self.description.message_bytes))
        sequence = 0
        try:
            while True:
                frame = await output.get()
                if frame is None:
                    return
                if isinstance(frame, _FaultError):
                    await context.abort(frame.code, frame.message)
                    return
                if isinstance(frame, InstanceSamplesResponse):
                    await context.write(frame)
                    continue
                sequence += 1
                frame.sequence = sequence
                await context.write(InstanceSamplesResponse(samples=[frame]))
        finally:
            await _release(scope.context, running, reading)
            if sampling is not None:
                await sampling.change(scope, False)


# === Public Functions === #

# === Private Functions === #


def _end_after_stop(delay: float) -> None:
    """End a Launched Process Its Leftover Threads or Tasks Would Keep Alive After the Host Stopped It."""

    def end() -> None:
        lingering = sorted(thread.name for thread in threading.enumerate() if not thread.daemon and thread is not threading.main_thread())
        _LOG.warning(
            "Plugin Still Running %.0f s After Stop; Ending Its Process. End Background Work When the Host Stops the Plugin "
            "(Non-Daemon Threads: %s)",
            delay,
            ", ".join(lingering) or "none",
        )
        for stream in (sys.stdout, sys.stderr):
            try:
                stream.flush()
            except (OSError, ValueError):
                pass
        os._exit(0)

    timer = threading.Timer(delay, end)
    timer.daemon = True
    timer.name = "harmos-exit-after-stop"
    timer.start()


def _launch() -> tuple[str, str] | None:
    endpoint = os.environ.get("HARMOS_HOST_ENDPOINT")
    token = os.environ.get("HARMOS_LAUNCH_TOKEN")
    if endpoint is None and token is None:
        return None
    if token is None:
        raise ValueError("Start Plugin: Set HARMOS_LAUNCH_TOKEN Beside HARMOS_HOST_ENDPOINT")
    if endpoint is None:
        raise ValueError("Start Plugin: Set HARMOS_HOST_ENDPOINT Beside HARMOS_LAUNCH_TOKEN")
    return endpoint, token


async def _announce(endpoint: str, token: str, address: str) -> None:
    channel = grpc.aio.insecure_channel(endpoint)
    try:
        await LaunchesStub(channel).Announce(LaunchesAnnounceRequest(token=token, address=address))
    except grpc.aio.AioRpcError as error:
        raise RuntimeError(f"Announce Plugin Launch: {error.details()}") from None
    finally:
        await channel.close()


def _lifecycle(hooks: Sequence[Hook]) -> Handler:
    async def invoke(context: Context, request: Message | Model) -> Message:
        for hook in hooks:
            context._instance = getattr(hook, "__self__", None)
            await hook(context)
        return Empty()

    return invoke


def _merge(files: dict[str, FileDescriptorProto], *messages: type[Message]) -> None:
    for message in messages:
        for file in message_types(message).file:
            existing = files.get(file.name)
            if existing is None:
                files[file.name] = file
                continue
            if existing.package != file.package or existing.syntax != file.syntax:
                raise ValueError(f"Conflicting Protobuf File: {file.name}")
            for dependency in file.dependency:
                if dependency not in existing.dependency:
                    existing.dependency.append(dependency)
            for kind in ("message_type", "enum_type"):
                entries = getattr(existing, kind)
                for item in getattr(file, kind):
                    previous = next((entry for entry in entries if entry.name == item.name), None)
                    if previous is not None and previous != item:
                        raise ValueError(f"Conflicting Protobuf Definition: {item.name}")
                    if previous is None:
                        entries.add().CopyFrom(item)


async def _release(execution: Context | None, *tasks: Task) -> None:
    if execution is not None:
        execution._output = None
        await execution._cancel("Scope Ended")
    for task in tasks:
        task.cancel()
    await asyncio.gather(*tasks, return_exceptions=True)


async def _execute(
    handler: Handler,
    execution: Context,
    request: Message,
    definition: Operation,
    output: Queue[InstanceInvokeResponse | _FaultError],
    failure_mapper: Callable[[Exception], OperationError | None] | None,
) -> None:
    try:
        models = definition.models
        value = await handler(execution, request if models is None else decode(models[0], request))
        if models is not None and not isinstance(value, Message):
            value = encode(value)
        if not isinstance(value, definition.response):
            raise TypeError("Handler Returned the Wrong Protobuf Type")
        result = Response(payload=value.SerializeToString())
    except asyncio.CancelledError:
        # The Host Cancelled the Invocation: Answer It as Cancelled; a Released Scope Has No One to Answer.
        if execution._output is None or not execution._cancelled.is_set():
            raise
        result = Response(failure=execution._cancel_failure().value)
    except OperationError as failure:
        result = Response(failure=failure.value)
    except Exception as error:
        mapped = failure_mapper(error) if failure_mapper is not None else None
        failure = mapped or OperationError(
            "permanent",
            code="handler_failed",
            message=str(error),
            action="Inspect Plugin Diagnostics",
            operation=execution._operation,
        )
        result = Response(failure=failure.value)
        if mapped is None:
            # The Traceback Reaches the Host Log Through Standard Error and the Caller Through the Failure.
            _LOG.exception("Operation %s Failed", execution._operation)
            result.failure.diagnostics = traceback.format_exc()
    if result.HasField("failure"):
        if not result.failure.operation:
            result.failure.operation = execution._operation
        if not result.failure.plugin:
            result.failure.plugin = execution._plugin
    await output.put(InstanceInvokeResponse(response=result))


async def _read_invoke(
    input: AsyncIterator[InstanceInvokeRequest],
    execution: Context,
    output: Queue[InstanceInvokeResponse | _FaultError],
) -> None:
    try:
        async for frame in input:
            match frame.WhichOneof("frame"):
                case "child":
                    await execution._reply(frame.child)
                case "cancel":
                    await execution._cancel(frame.cancel.reason)
                case "wind_down" if frame.wind_down:
                    execution._wind_down.set()
                case _:
                    raise ProtocolError("Expected Child Response or Cancel")
        if execution._pending or execution._watches:
            await output.put(_FaultError(StatusCode.UNAVAILABLE, "Host Closed Before Child Replies"))
    except ProtocolError as error:
        await output.put(_FaultError(StatusCode.INVALID_ARGUMENT, str(error)))


async def _read_publish(
    input: AsyncIterator[InstanceSamplesRequest],
    definition: Stream,
    observing: bool,
    scope: _SamplesScope,
    windows: Queue[tuple[Window, Context]],
    output: Queue[Sample | InstanceSamplesResponse | _FaultError | None],
    sampling: _Sampling | None,
) -> None:
    selectable = {member.id for member in definition.members} or {scope.stream}
    try:
        async for frame in input:
            kind = frame.WhichOneof("frame")
            if kind == "wind_down" and frame.wind_down:
                scope.wind_down.set()
                continue
            if kind == "demand":
                selected = list(frame.demand.streams)
                if sampling is None or not selectable.issuperset(selected) or len(set(selected)) != len(selected):
                    raise ProtocolError("Change Sampling Demand: Select Each of This Observer's Streams at Most Once or Release Them")
                if scope.context is not None and selected:
                    raise ProtocolError("Change Sampling Demand: Wait Until the Window Is Answered")
                if not selected:
                    await _interrupt(scope, windows)
                await sampling.change(scope, bool(selected))
                await output.put(InstanceSamplesResponse(demand=CollectionDemandResponse()))
                continue
            if kind == "child":
                if scope.context is None:
                    raise ProtocolError("Reply to Samples Child: Unanswered Window Required")
                await scope.context._reply(frame.child)
                continue
            if kind != "window":
                raise ProtocolError("Read Samples: Expected Window or Child Reply")
            if not observing:
                raise ProtocolError("Read Samples: Device Streams Do Not Accept Windows")
            if scope.context is not None:
                raise ProtocolError("Read Samples: Previous Window Is Unanswered")
            if definition.members and not scope.active:
                raise ProtocolError("Read Samples: Select the Collection's Streams Before Granting a Window")
            window = _window(frame.window)
            execution = Context(
                Request(operation=scope.stream, scope=scope.scope),
                scope.plugin,
                scope.requires,
                _SamplesOutput(output),
                served=scope.served,
            )
            execution.capturing_executions = tuple(frame.window.capturing_executions)
            execution.sequence = window.sequence
            execution._wind_down = scope.wind_down
            execution._next = scope.next
            execution._retired = scope.retired
            execution._instance = scope.instance
            scope.context = execution
            await windows.put((window, execution))
        await output.put(None)
    except ProtocolError as error:
        await output.put(_FaultError(StatusCode.INVALID_ARGUMENT, str(error)))
    except Exception as error:
        await output.put(_FaultError(StatusCode.INTERNAL, str(error)))


def _sample_failed(scope: _SamplesScope, error: Exception) -> None:
    """Log a Failed Sample With Its Traceback Once Until the Failure Text Changes, So a Failing Rate Cannot Flood the Log."""
    text = str(error)
    if text != scope.reported:
        scope.reported = text
        _LOG.warning("Stream %s Failed a Sample: %s", scope.stream, text, exc_info=error)


def _window(window: stream_pb2.Window) -> Window:
    if not window.HasField("start"):
        raise ProtocolError("Read Samples: Window Start Time Required")
    validate_timestamp(window.start)
    period = window.period
    if (
        not window.HasField("period")
        or not 0 <= period.seconds <= 315_576_000_000
        or not 0 <= period.nanos < 1_000_000_000
        or period.seconds == 0
        and period.nanos == 0
    ):
        raise ProtocolError("Read Samples: Window Period Must Be a Positive Duration")
    if window.count == 0:
        raise ProtocolError("Read Samples: Window Count Must Be at Least One")
    start = Timestamp()
    start.CopyFrom(window.start)
    period = Duration()
    period.CopyFrom(window.period)
    return Window(start, period, window.count, window.sequence)


async def _produce(
    handler: Observer | WindowObserver | Collector | Producer,
    scope: _SamplesScope,
    definition: Stream,
    observing: bool,
    windows: Queue[tuple[Window, Context]],
    output: Queue[Sample | InstanceSamplesResponse | _FaultError | None],
    limit: int,
) -> None:
    try:
        if not observing:
            execution = Context(Request(operation=scope.stream, scope=scope.scope), scope.plugin, scope.requires, served=scope.served)
            execution._wind_down = scope.wind_down
            execution._instance = scope.instance
            scope.context = execution
            await cast(Producer, handler)(execution, Publisher(definition.row, output))
            return
        while True:
            window, execution = await windows.get()
            answering = scope.answering = asyncio.ensure_future(_answer(handler, scope, definition, window, execution, output, limit))
            try:
                # An Interrupted Window Stays Unanswered; the Next One Follows New Demand.
                await asyncio.wait((answering,))
            finally:
                answering.cancel()
                await asyncio.gather(answering, return_exceptions=True)
            if not answering.cancelled():
                answering.result()
            elif scope.context is execution:
                raise RuntimeError("Answer Samples Window: Observer Cancelled Itself")
    except ProtocolError as error:
        await output.put(_FaultError(StatusCode.INVALID_ARGUMENT, str(error)))
    except OversizedSampleError as error:
        await output.put(_FaultError(StatusCode.RESOURCE_EXHAUSTED, str(error)))
    except Exception as error:
        _LOG.exception("Stream %s Failed", scope.stream)
        await output.put(_FaultError(StatusCode.INTERNAL, str(error)))


async def _answer(
    handler: Observer | WindowObserver | Collector | Producer,
    scope: _SamplesScope,
    definition: Stream,
    window: Window,
    execution: Context,
    output: Queue[Sample | InstanceSamplesResponse | _FaultError | None],
    limit: int,
) -> None:
    # Consecutive Runs From Their First Sample: Sampled Columns, or the Failure That Leaves Them a Hole.
    runs: list[tuple[int, Columns | str]] = []
    if definition.members:
        await _answer_collection(cast(Collector, handler), scope, definition, window, execution, output, limit)
        return
    if definition.columns is None:
        for index in range(window.count):
            execution.sequence = window.sequence + index
            try:
                row = await cast(Observer, handler)(execution)
            except Exception as error:
                if definition.strict or isinstance(error, ProtocolError):
                    raise
                _sample_failed(scope, error)
                if not runs or not isinstance(runs[-1][1], str):
                    runs.append((index, str(error)))
                continue
            if not isinstance(row, definition.row):
                raise TypeError("Answer Samples Window: Observer Returned the Wrong Protobuf Type")
            if not runs or isinstance(runs[-1][1], str):
                runs.append((index, [[] for _ in definition.row.DESCRIPTOR.fields]))
            append(cast(Columns, runs[-1][1]), row)
    else:
        try:
            result = await cast(WindowObserver, handler)(execution, window)
        except Exception as error:
            if definition.strict or isinstance(error, ProtocolError):
                raise
            _sample_failed(scope, error)
            runs.append((0, str(error)))
        else:
            if not isinstance(result, definition.columns):
                raise TypeError("Answer Samples Window: Window Observer Returned the Wrong Columns Type")
            runs.append((0, extract(definition.row, result, window.count)))
    parts: list[SampleBatch] = []
    for (start, run), end in zip(runs, [*(start for start, _ in runs[1:]), window.count], strict=True):
        if isinstance(run, str):
            parts.append(SampleBatch(offset=start, count=end - start, failure=run))
            continue
        for part in batches(definition.row, run, end - start, limit):
            part.offset += start
            part.last = False
            parts.append(part)
    parts[-1].last = True
    await _close_window(execution, "Samples Window Answered")
    for part in parts:
        if part.last:
            scope.context = None
        await output.put(InstanceSamplesResponse(batch=part))


async def _answer_collection(
    handler: Collector,
    scope: _SamplesScope,
    definition: Stream,
    window: Window,
    execution: Context,
    output: Queue[Sample | InstanceSamplesResponse | _FaultError | None],
    limit: int,
) -> None:
    """Send One Batch per Tick; a Failed Tick Carries No Rows and Stays a Hole in Every Member."""
    rows = {member.id: member.row for member in definition.members}
    for index in range(window.count):
        execution.sequence = window.sequence + index
        batch = CollectionBatch(offset=index, last=index + 1 == window.count)
        try:
            values = await handler(execution)
        except Exception as error:
            if definition.strict or isinstance(error, ProtocolError):
                raise
            _sample_failed(scope, error)
            batch.failure = str(error)
        else:
            groups: dict[str, list[bytes]] = {}
            for stream, row in values:
                if stream not in rows or not isinstance(row, rows[stream]):
                    raise TypeError(
                        f"Answer Samples Window: Return Rows of This Collection's Streams With Their Declared Types, Not {stream}"
                    )
                groups.setdefault(stream, []).append(row.SerializeToString())
            for stream, values in groups.items():
                batch.streams.add(stream=stream, rows=values)
        response = InstanceSamplesResponse(collection=batch)
        if response.ByteSize() > limit:
            raise OversizedSampleError(
                f"Answer Samples Window: One Tick of {definition.id} Needs {response.ByteSize()} Bytes, Beyond the {limit}-Byte"
                " Message Limit; return fewer or smaller rows per tick"
            )
        if batch.last:
            await _close_window(execution, "Samples Window Answered")
            scope.context = None
        await output.put(response)


async def _close_window(execution: Context, reason: str) -> None:
    """Settle a Window's Child Calls and Refuse Further Ones."""
    await execution._cancel(reason)
    if isinstance(execution._output, _SamplesOutput):
        execution._output.active = False
    execution._output = None


async def _interrupt(scope: _SamplesScope, windows: Queue[tuple[Window, Context]]) -> None:
    """Released Demand Drops a Granted Window and Settles Its Handler Before the Stop Hook Runs."""
    execution, scope.context = scope.context, None
    while not windows.empty():
        windows.get_nowait()
    if scope.answering is not None:
        scope.answering.cancel()
        await asyncio.gather(scope.answering, return_exceptions=True)
    if execution is not None:
        await _close_window(execution, "Sampling Demand Released")


# === Entry Point === #
