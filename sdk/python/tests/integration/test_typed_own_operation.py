# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""A Plugin Calls Its Own Code-First Operation Typed"""

# === Imports === #

# Standard Library Imports
from enum import IntEnum
from typing import assert_type
from unittest import IsolatedAsyncioTestCase

# Third Party Imports
import grpc
from pydantic import ValidationError

# Local Imports
from harmos import VISIBILITY_PROTECTED
from harmos._generated.proto.plugin.v1.instance_pb2 import InstanceInvokeRequest
from harmos._generated.proto.plugin.v1.instance_pb2_grpc import InstanceStub
from harmos._generated.proto.plugin.v1.invocation_pb2 import ChildResponse
from harmos._generated.proto.plugin.v1.invocation_pb2 import Request as Invocation
from harmos.plugin import Catalog, Context, Model, Plugin, Registrar, Request, operation

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #


# The Reply Is Declared After the Request That Names It.
class LoadProject(Request["LoadProjectReply"]):
    project_name: str
    job_name: str


class StartApplication(Request[None]):
    pass


class OpenOffice(Request[None]):
    pass


class Point(Model):
    name: str
    east: float


class LoadStatus(IntEnum):
    UNKNOWN = 0
    LOADED = 1


class LoadProjectReply(Model):
    status: LoadStatus
    points: list[Point]
    note: str | None = None


class Surveyor:
    def __init__(self) -> None:
        self.loaded: LoadProjectReply | None = None

    @operation("survey.load", request=LoadProject, visibility=VISIBILITY_PROTECTED)
    async def load(self, ctx: Context, request: LoadProject) -> LoadProjectReply:
        return LoadProjectReply(status=LoadStatus.LOADED, points=[Point(name=request.job_name, east=1.5)])

    @operation("survey.start", request=StartApplication, visibility=VISIBILITY_PROTECTED)
    async def start(self, ctx: Context, request: StartApplication) -> None:
        self.loaded = assert_type(await ctx.operation(LoadProject(project_name="p", job_name="j")), LoadProjectReply)


class Office:
    @operation("office.open", request=OpenOffice, visibility=VISIBILITY_PROTECTED)
    async def open(self, ctx: Context, request: OpenOffice) -> None:
        assert_type(await ctx.operation(StartApplication()), None)


class TypedOwnOperation(IsolatedAsyncioTestCase):
    async def test_start_loads_the_project_through_its_own_typed_operation(self) -> None:
        # Declare the Survey Plugin; Its Payloads Become Protobuf Contracts
        surveyor = Surveyor()
        plugin = Plugin(id="survey", version="1.0.0", register=lambda ctx: ctx.register(Catalog(surveyor)))
        contracts = {contract.id: contract for contract in plugin.declarations().operations}
        self.assertEqual(contracts["survey.load"].response, "harmos.plugin.v1.LoadProjectReply")
        self.assertEqual(contracts["survey.start"].response, "google.protobuf.Empty")
        endpoint = await plugin.start("127.0.0.1:0")
        self.addAsyncCleanup(endpoint.stop)
        channel = grpc.aio.insecure_channel(endpoint.address)
        self.addAsyncCleanup(channel.close)
        client = InstanceStub(channel)

        # Start Asks the Host for Load With the Declared Fingerprint
        starting = client.Invoke()
        await starting.write(InstanceInvokeRequest(request=Invocation(operation="survey.start", invocation="start", attempt=1)))
        child = (await starting.read()).child
        self.assertEqual((child.operation, child.fingerprint), ("survey.load", contracts["survey.load"].fingerprint))

        # The Host Relays the Child Payload Into the Plugin's Own Load
        loading = client.Invoke()
        await loading.write(
            InstanceInvokeRequest(request=Invocation(operation="survey.load", payload=child.payload, invocation="load", attempt=1))
        )
        loaded = (await loading.read()).response
        await starting.write(InstanceInvokeRequest(child=ChildResponse(call=child.call, payload=loaded.payload)))

        # Start Answers Empty and Holds the Typed Reply
        started = (await starting.read()).response
        self.assertEqual((started.WhichOneof("result"), started.payload), ("payload", b""))
        self.assertEqual(surveyor.loaded, LoadProjectReply(status=LoadStatus.LOADED, points=[Point(name="j", east=1.5)]))

        # A Misspelled Field Is Refused Statically and Before Any Call
        self.assertRaises(ValidationError, lambda: LoadProject(project_name="p", jobname="j"))  # ty: ignore[unknown-argument, missing-argument]

        # Another Plugin's Typed Call Is Refused Before Reaching the Host
        office = await Plugin(id="office", version="1.0.0", register=lambda ctx: ctx.register(Catalog(Office()))).start("127.0.0.1:0")
        self.addAsyncCleanup(office.stop)
        channel = grpc.aio.insecure_channel(office.address)
        self.addAsyncCleanup(channel.close)
        opening = InstanceStub(channel).Invoke()
        await opening.write(InstanceInvokeRequest(request=Invocation(operation="office.open", invocation="open", attempt=1)))
        failure = (await opening.read()).response.failure
        self.assertEqual(failure.message, "Call Operation: Pass the Operation Id and a Dict for Operations Another Plugin Serves")

        # A Disagreeing Reply or a Request Served Twice Is Refused at Declaration
        self.assertRaises(ValueError, operation, "survey.other", request=LoadProject, response=Point, visibility=VISIBILITY_PROTECTED)

        def twice(ctx: Registrar) -> None:
            ctx.register(Catalog(Surveyor()))
            ctx.register(Catalog(Surveyor()))

        self.assertRaises(ValueError, Plugin, id="twice", version="1.0.0", register=twice)


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
