# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Where Bytes Come From: a Root and the Files Selected Under It, and the File Service Every Plugin Serves."""

# === Imports === #

# Standard Library Imports
import asyncio
import os
import stat
from pathlib import Path, PurePosixPath
from typing import Self

# Third Party Imports
from google.protobuf import text_format
from google.protobuf.timestamp_pb2 import Timestamp

# Local Imports
from ._generated.proto.model.v1.source_pb2 import Source as SourceMessage
from ._generated.proto.model.v1.source_pb2 import SourceFile, SshLocation
from ._generated.proto.plugin.v1.files_pb2 import FilesListRequest, FilesListResponse, FilesReadRequest, FilesReadResponse

# Type Checking Imports


# === Public Exports === #

# === Constants === #

# Operation Suffixes of the Built-In File Service; Only the Host Calls Them.
FILES_LIST = "files.list"
FILES_READ = "files.read"

# === Types === #

# === Classes === #


class Source:
    """A Root on the Plugin's or Host's Machine, an FTP or SSH Server, and the Globs That Select Files Under It."""

    __slots__ = ("_message",)

    def __init__(self, message: SourceMessage) -> None:
        self._message = message

    @classmethod
    def plugin(cls, path: str, *globs: str) -> Self:
        """An Absolute Path on the Calling Plugin's Machine; Without Globs the Path Is One File."""
        return cls(SourceMessage(plugin=path, globs=globs))

    @classmethod
    def host(cls, path: str, *globs: str) -> Self:
        """An Absolute Path on the Host's Machine; Without Globs the Path Is One File."""
        return cls(SourceMessage(host=path, globs=globs))

    @classmethod
    def ftp(cls, url: str, *globs: str, secret: str | None = None) -> Self:
        """An ftp:// or ftps:// URL With the User Name in It; the Product Resolves the Secret."""
        return cls(SourceMessage(ftp=url, globs=globs, secret=secret or ""))

    @classmethod
    def ssh(cls, host: str, path: str, *globs: str, secret: str | None = None) -> Self:
        """`user@host` or `user@host:port` and an Absolute Path; the Product Resolves the Secret; Hosts Read It When Built With `ssh`."""
        return cls(SourceMessage(ssh=SshLocation(host=host, path=path), globs=globs, secret=secret or ""))

    def newest(self) -> Self:
        """The Same Source Keeping Only the Newest Selected File, Chosen Again on Every Listing."""
        message = self.message
        message.newest = True
        return type(self)(message)

    @property
    def message(self) -> SourceMessage:
        """A Copy of the Protocol Value."""
        message = SourceMessage()
        message.CopyFrom(self._message)
        return message

    def __eq__(self, other: object) -> bool:
        return isinstance(other, Source) and self._message == other._message

    def __hash__(self) -> int:
        return hash(self._message.SerializeToString(deterministic=True))

    def __repr__(self) -> str:
        return f"Source({text_format.MessageToString(self._message, as_one_line=True)})"


# === Public Functions === #


async def list_files(_: object, request: FilesListRequest) -> FilesListResponse:
    """Select Files Under a Root; Globs Match Slash-Relative Paths and Links Are Never Followed."""
    return FilesListResponse(files=await asyncio.to_thread(_select, Path(request.root), list(request.globs)))


async def read_file(_: object, request: FilesReadRequest) -> FilesReadResponse:
    """Read Up to `length` Bytes From `offset`; Fewer at the End of the File."""
    return FilesReadResponse(data=await asyncio.to_thread(_read, request.path, request.offset, request.length))


# === Private Functions === #


def _select(root: Path, globs: list[str]) -> list[SourceFile]:
    if not globs:
        file = _file(root, "")
        return [] if file is None else [file]
    recursive = any("/" in glob or "**" in glob for glob in globs)
    patterns = [alternative for glob in globs for alternative in _alternatives(glob)]
    files = []
    directories = [""]
    while directories:
        directory = directories.pop()
        try:
            entries = list(os.scandir(root / directory))
        except FileNotFoundError:
            continue
        for entry in entries:
            path = f"{directory}/{entry.name}" if directory else entry.name
            if entry.is_dir(follow_symlinks=False) and not entry.is_junction():
                if recursive:
                    directories.append(path)
            elif entry.is_file(follow_symlinks=False) and any(PurePosixPath(path).full_match(pattern) for pattern in patterns):
                file = _file(Path(entry.path), path)
                if file is not None:
                    files.append(file)
    return sorted(files, key=lambda file: file.path)


def _alternatives(glob: str) -> list[str]:
    # Expand `{a,b}` the Way globset Does, Since full_match Has No Alternation.
    start = glob.find("{")
    end = glob.find("}", start)
    if start < 0 or end < 0:
        return [glob]
    options = glob[start + 1 : end].split(",")
    return [expanded for option in options for expanded in _alternatives(glob[:start] + option + glob[end + 1 :])]


def _file(path: Path, relative: str) -> SourceFile | None:
    try:
        status = path.lstat()
    except FileNotFoundError:
        return None
    if not stat.S_ISREG(status.st_mode):
        return None
    modified = Timestamp()
    modified.FromNanoseconds(status.st_mtime_ns)
    # Volume and File Index, Little-Endian, as the Rust SDK and Host Encode Them.
    identity = status.st_dev.to_bytes(8, "little") + (status.st_ino & (2**64 - 1)).to_bytes(8, "little")
    return SourceFile(path=relative, size=status.st_size, modified=modified, identity=identity)


def _read(path: str, offset: int, length: int) -> bytes:
    with open(path, "rb") as file:
        file.seek(offset)
        return file.read(length)


# === Entry Point === #
