# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Transport Required Declared Job Artifacts"""

# === Imports === #

# Standard Library Imports
import argparse
import glob
import json
import os
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path, PurePosixPath

# Third Party Imports
# Local Imports
from ..build.paths import target
from ..process import spawn_flags

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #

# === Public Functions === #


def pack(directory: Path, archive: Path, patterns: list[str], profile: str, native: str) -> None:
    root = directory.resolve()
    owned = root / "target"
    if not archive.resolve().is_relative_to(owned / "ci"):
        raise ValueError(
            "artifact archive escapes its owned transport directory; "
            "Correct the workflow artifact paths and regenerate the selected artifacts"
        )
    selected: set[str] = set()
    for pattern in patterns:
        pattern = pattern.replace("{profile}", profile).replace("{target}", native)
        if not pattern.startswith("target/") or any(part in (".", "..") for part in pattern.split("/")) or "\\" in pattern:
            raise ValueError("unsafe artifact path; Correct the workflow artifact paths and regenerate the selected artifacts")
        matches = glob.glob(pattern.rstrip("/"), root_dir=root, recursive=True)
        if not matches:
            raise ValueError(
                f"required artifact output is missing: {pattern}; Correct the workflow artifact paths and regenerate the selected artifacts"
            )
        for name in matches:
            path = root / name
            if not path.resolve().is_relative_to(owned):
                raise ValueError(
                    "artifact path escapes the repository; Correct the workflow artifact paths and regenerate the selected artifacts"
                )
            for child in [path] if path.is_file() else [path, *path.rglob("*")]:
                if child.is_symlink() and not child.resolve().is_relative_to(owned):
                    raise ValueError(
                        "artifact link escapes the repository; Correct the workflow artifact paths and regenerate the selected artifacts"
                    )
            selected.add(Path(name).as_posix())
    if not selected:
        raise ValueError("artifact has no required outputs; Correct the workflow artifact paths and regenerate the selected artifacts")
    archive.parent.mkdir(parents=True, exist_ok=True)
    # Run the Native Command
    command = [
        _tar(),
        "--force-local",
        "--use-compress-program",
        "zstd -T0",
        "-cf",
        str(archive),
        "--",
        *sorted(selected),
    ]
    subprocess.run(
        command,
        cwd=root,
        stdin=sys.stdin,
        stdout=sys.stdout,
        stderr=sys.stderr,
        creationflags=spawn_flags(),
        check=True,
    )


def extract(directory: Path, archive: Path) -> None:
    root = directory.resolve()
    if not archive.resolve().is_relative_to(root / "target/ci"):
        raise ValueError(
            "artifact archive escapes its owned transport directory; "
            "Correct the workflow artifact paths and regenerate the selected artifacts"
        )
    # Run the Native Command
    command = ["zstd", "-dc", str(archive)]
    decompressor = subprocess.Popen(
        command,
        stdout=subprocess.PIPE,
        creationflags=spawn_flags(),
    )
    try:
        if decompressor.stdout is None:
            raise RuntimeError(
                "artifact decompressor has no output stream; Correct the workflow artifact paths and regenerate the selected artifacts"
            )
        try:
            source = tarfile.open(fileobj=decompressor.stdout, mode="r|")
            try:
                source.extractall(root, filter=_member)
            finally:
                source.close()
            while decompressor.stdout.read(1024 * 1024):
                pass
        finally:
            decompressor.stdout.close()
        status = decompressor.wait()
        if status:
            raise subprocess.CalledProcessError(status, "zstd")
    finally:
        if decompressor.stdout is not None:
            decompressor.stdout.close()
        if decompressor.stderr is not None:
            decompressor.stderr.close()
        if decompressor.stdin is not None:
            decompressor.stdin.close()
        decompressor.wait()
    archive.unlink()


def main() -> None:
    parser = argparse.ArgumentParser(description="Transport Declared Job Artifacts")
    parser.add_argument("operation", choices=("pack", "extract"))
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--paths")
    parser.add_argument("--profile", choices=("dev", "release", "bench"), default="dev")
    parser.add_argument("--target", choices=("native", "any"), default="native")
    options = parser.parse_args()
    if options.operation == "pack":
        # Read Structured Input
        text = bytes.fromhex(options.paths).decode()
        patterns = json.loads(text)
        pack(
            Path.cwd(),
            options.archive,
            patterns,
            options.profile,
            "any" if options.target == "any" else target(),
        )
    else:
        extract(Path.cwd(), options.archive)


# === Private Functions === #


def _tar() -> str:
    # Windows' Own tar Comes First on PATH, as the .NET Installer Needs; Archives Need the First GNU tar.
    candidates = (shutil.which("tar", path=directory) for directory in os.get_exec_path())
    found = next((path for path in candidates if path and _version(path).startswith("tar (GNU tar)")), None)
    if found is None:
        raise RuntimeError(
            "artifact transport requires GNU tar from the configured image; "
            "Correct the workflow artifact paths and regenerate the selected artifacts"
        )
    # Run the Native Command
    command = [found, "--help"]
    capabilities = subprocess.run(
        command,
        capture_output=True,
        text=True,
        creationflags=spawn_flags(),
        check=True,
    ).stdout
    if not all(option in capabilities for option in ("--force-local", "--use-compress-program")):
        raise RuntimeError(
            "configured tar lacks required GNU archive capabilities; "
            "Correct the workflow artifact paths and regenerate the selected artifacts"
        )
    return found


def _version(program: str) -> str:
    return subprocess.run([program, "--version"], capture_output=True, text=True, creationflags=spawn_flags(), check=True).stdout


def _member(member: tarfile.TarInfo, destination: str) -> tarfile.TarInfo:
    root = Path(destination).resolve()
    owned = root / "target"
    name = PurePosixPath(member.name)
    if name.is_absolute() or not name.parts or name.parts[0] != "target" or any(part == ".." for part in name.parts) or "\\" in member.name:
        raise ValueError(
            "artifact member escapes target outputs; Correct the workflow artifact paths and regenerate the selected artifacts"
        )
    if not (root / member.name).resolve().is_relative_to(owned):
        raise ValueError(
            "artifact member escapes target outputs; Correct the workflow artifact paths and regenerate the selected artifacts"
        )
    if member.issym() or member.islnk():
        link = PurePosixPath(member.linkname)
        origin = root / member.name if member.issym() else root / "anchor"
        resolved = origin.parent / member.linkname
        if link.is_absolute() or "\\" in member.linkname or not resolved.resolve().is_relative_to(owned):
            raise ValueError(
                "artifact link escapes target outputs; Correct the workflow artifact paths and regenerate the selected artifacts"
            )
    result = tarfile.data_filter(member, destination)
    if result is None:
        raise ValueError("artifact contains a disallowed member; Correct the workflow artifact paths and regenerate the selected artifacts")
    return result


# === Entry Point === #

if __name__ == "__main__":
    main()
