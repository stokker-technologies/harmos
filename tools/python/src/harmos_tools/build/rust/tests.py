# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Build The Independent Rust Test Archive And Fixtures"""

# === Imports === #

# Standard Library Imports
import argparse
import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path

# Third Party Imports
# Local Imports
import harmos_tools.build.fixtures
from harmos_tools.process import spawn_flags

from ... import csharp, temporary
from ...ci import summary
from ...test import archive
from .. import cargo, paths
from ..fixtures import GUESTS, ROOT, TARGET

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #

# === Public Functions === #


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("dev", "release"), default="dev")
    parser.add_argument("--features")
    parser.add_argument("--extended", action="store_true")
    parser.add_argument("--csharp-fixture", action="store_true")
    options = parser.parse_args()
    if options.csharp_fixture:
        fixtures = paths.output(ROOT, "build", options.profile) / "fixtures"
        csharp_fixture(options.profile, fixtures, {}, {})
        return
    scratch_directory = temporary.Directory()
    scratch = scratch_directory.path
    try:
        build(options.profile, scratch, features=options.features, extended=options.extended)
    finally:
        scratch_directory.close()


def build(profile: str, scratch: Path, *, features: str | None = None, extended: bool = False) -> None:
    fixtures = paths.output(ROOT, "build", profile) / "fixtures"
    os.environ["CARGO_TARGET_DIR"] = str(TARGET)
    arguments = ["--features", features] if features else []
    if extended:
        arguments = ["--all-features"]
    cargo.archive(ROOT, profile, arguments)
    # Staging Starts From An Empty Fixture Directory, So The Stamp Names Only What This Build Produced.
    shutil.rmtree(fixtures, ignore_errors=True)
    fixtures.mkdir(parents=True)
    files: dict[str, str] = {}

    compiler_profile = "test"
    binaries = {}
    messages = archive.location(ROOT, profile).with_name(archive.MESSAGES)
    artifacts = list(cargo.artifacts(ROOT, messages))
    for message in artifacts:
        fixture = Path(message["manifest_path"]) == ROOT / "tools/conformance/Cargo.toml"
        if not fixture or message["target"]["kind"] != ["bin"] or not message.get("executable"):
            continue
        executable = message["executable"]
        assert executable is not None
        source = Path(executable)
        destination = fixtures / "bin" / source.name
        harmos_tools.build.fixtures.copy(source, destination, files)
        binaries[message["target"]["name"]] = destination.relative_to(fixtures).as_posix()

    # Build and Retain the Two Native-Language SDK Programs Used by Installation Stories.
    csharp_fixture(profile, fixtures, files, binaries)
    # Run the Native Command
    command = [sys.executable, "-m", "harmos_tools.ci.tasks", "build", "--language", "cpp", "--profile", profile]
    subprocess.run(command, cwd=Path.cwd(), check=True, stdout=sys.stdout, stderr=sys.stderr, creationflags=spawn_flags())
    suffix = ".exe" if os.name == "nt" else ""
    cpp = ROOT / "target/cpp" / ("tests" if profile == "dev" else "release")
    source = cpp / f"harmos-cpp-conformance{suffix}"
    harmos_tools.build.fixtures.copy(source, fixtures / "bin" / source.name, files)
    binaries["harmos-cpp-conformance"] = f"bin/{source.name}"
    for dependency in cpp.glob("*.dll"):
        harmos_tools.build.fixtures.copy(dependency, fixtures / "bin" / dependency.name, files)

    phase = summary.Phase("Fixture Driver")
    try:
        tool = harmos_tools.build.fixtures.executable(artifacts, "fixture-driver")
    finally:
        phase.close()

    sandbox = "harmos-sandbox-guest"
    manifest = GUESTS[sandbox]
    phase = summary.Phase("Guest Fixture")
    try:
        capture = harmos_tools.build.fixtures.capture(
            sandbox, manifest.parent, compiler_profile, ["-p", sandbox, "--target", "wasm32-unknown-unknown"], scratch
        )
    finally:
        phase.close()
    built, receipt = harmos_tools.build.fixtures.collect(tool, manifest, sandbox, "guest", compiler_profile, capture, scratch)
    artifact, build = harmos_tools.build.fixtures.stage_build(built, receipt, sandbox, files, fixtures)
    phase = summary.Phase("Offline Inputs")
    try:
        inputs = harmos_tools.build.fixtures.offline_inputs(fixtures / "inputs")
    finally:
        phase.close()
    # Artifact Transfer Drops File Modes, So The Stamp Names The Staged Inputs Consumers Must Mark Executable Again.
    selected_inputs = (path for path in inputs.rglob("*") if path.is_file() and path.stat().st_mode & stat.S_IXUSR)
    executables = [path.relative_to(fixtures).as_posix() for path in selected_inputs]
    executables.sort()
    archive.stamp(
        ROOT,
        profile,
        sorted(files),
        {
            "artifacts": {sandbox: artifact, **binaries},
            "inspections": {sandbox: artifact},
            "libraries": {},
            "builds": {sandbox: build},
            "build_roots": {sandbox: str(ROOT)},
            "vendor": "inputs/vendor",
            "wheels": "inputs/wheels",
            "requirements": "inputs/requirements.txt",
            "executables": sorted(binaries.values()),
            "input_executables": executables,
        },
    )


def csharp_fixture(profile: str, fixtures: Path, files: dict[str, str], binaries: dict[str, str]) -> None:
    # Build the Solution Through Its SDK Task.
    # Run the Native Command
    command = [sys.executable, "-m", "harmos_tools.ci.tasks", "build", "--language", "csharp", "--profile", profile]
    subprocess.run(command, cwd=ROOT, check=True, stdout=sys.stdout, stderr=sys.stderr, creationflags=spawn_flags())
    # Stage the Executable and Runtime Closure from the MSBuild Output Manifest.
    plugin = csharp.executable(ROOT, profile)
    for source in plugin.parent.iterdir():
        if source.is_file():
            harmos_tools.build.fixtures.copy(source, fixtures / "csharp" / source.name, files)
    binaries["harmos-csharp-conformance-plugin"] = f"csharp/{plugin.name}"


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    main()
