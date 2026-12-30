# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Assemble the Compliance Archive: Licenses, Component Lists, Security and Tests."""

# === Imports === #

# Standard Library Imports
import json
import zipfile
from pathlib import Path

# Third Party Imports
# Local Imports
from ..package import run
from . import audit, layout, policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #

README = "README.md"
SUMMARY = "tests/summary.json"
PYTHON = "python/any/sdk.cdx.json"

# === Types === #

# === Classes === #

# === Public Functions === #


def name(settings: dict, version: str) -> str:
    return f"{settings['product']}-compliance-{version}.zip"


def stage(directory: Path, shared: Path, settings: dict, version: str, targets: list[str], profile: str, tests: dict | None) -> Path:
    """Collect the Packaged Notices and Component Lists With the Audit Result and the Test Summary."""
    if not (directory / audit.RESULT).is_file():
        raise policy.ToolError(f"{audit.RESULT} is missing; Run mise run audit -- --record")
    members = {
        "licenses/LICENSE": run.regular(directory, "LICENSE"),
        "licenses/NOTICE": run.regular(directory, "NOTICE"),
        "security/SECURITY.md": run.regular(directory, ".github/SECURITY.md"),
        "security/audit.json": run.regular(directory, audit.RESULT),
        "security/exceptions.toml": run.regular(directory, audit.EXCEPTIONS),
    }
    python = None
    for selected in targets:
        source = directory / "target/package" / profile / selected / "compliance"
        if not source.is_dir() or source.is_symlink():
            raise policy.ToolError(
                f"missing regular compliance directory: {source}; "
                "Rebuild and stage the declared release packages before verifying their inventory"
            )
        abi = layout.triple(directory, settings, selected)
        members[f"licenses/THIRD-PARTY-NOTICES-{abi}"] = run.regular(source, "THIRD-PARTY-NOTICES")
        members[f"components/harmos-conformance-{abi}.cdx.json"] = run.regular(source, f"crates/{abi}/workspace.cdx.json")
        # Python's Locked Inventory Is Shared, So Every Target Must Agree on It.
        inventory = run.regular(source, PYTHON)
        if python is not None and inventory.read_bytes() != python.read_bytes():
            raise policy.ToolError(
                f"Python component lists differ between {targets[0]} and {selected}; "
                "Rebuild and stage the declared release packages before verifying their inventory"
            )
        python = python or inventory
        members["components/harmos-python.cdx.json"] = inventory
    destination = shared / name(settings, version)
    _write(destination, {member: path.read_bytes() for member, path in members.items()}, version, tests)
    return destination


def update(path: Path, version: str, tests: dict) -> None:
    """Replace the Test Summary of a Published Archive, Keeping Every Other Member."""
    archive = zipfile.ZipFile(path)
    try:
        members = {member: archive.read(member) for member in archive.namelist() if member not in {README, SUMMARY}}
    finally:
        archive.close()
    _write(path, members, version, tests)


# === Private Functions === #


def _write(path: Path, members: dict[str, bytes], version: str, tests: dict | None) -> None:
    contents = {README: _readme(version, tests).encode("utf-8"), **members}
    if tests is not None:
        contents[SUMMARY] = (json.dumps(tests, indent=2) + "\n").encode("utf-8")
    archive = zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED)
    try:
        for member, data in contents.items():
            archive.writestr(member, data)
    finally:
        archive.close()


def _readme(version: str, tests: dict | None) -> str:
    lines = [
        f"# Harmos {version} Compliance",
        "",
        "| File | Holds |",
        "| --- | --- |",
        "| `licenses/LICENSE`, `licenses/NOTICE` | The license and notice of Harmos |",
        "| `licenses/THIRD-PARTY-NOTICES-<target>` | The licenses of the libraries used, for each system |",
        "| `components/harmos-conformance-<target>.cdx.json` | The Rust components (CycloneDX), for each system |",
        "| `components/harmos-python.cdx.json` | The components of the Python SDK (CycloneDX) |",
        "| `security/audit.json` | The known vulnerabilities in the locked dependencies, checked for this release |",
        "| `security/exceptions.toml` | The vulnerabilities accepted for now, each with a reason, an owner and an end date |",
        "| `security/SECURITY.md` | How to report a vulnerability, and which versions get fixes |",
    ]
    if tests is not None:
        lines.append("| `tests/summary.json` | The Rust tests run and passed on each system, and the line coverage |")
    lines += [
        "",
        "The Rust component lists cover everything in the lock file, including build and development dependencies.",
        "",
        "## Left Out",
        "",
    ]
    if tests is None:
        lines.append("- `tests/`: no test results were available when this archive was built.")
    lines += [
        "- Results of the C#, C++ and Python SDK tests: they run before every release, but the pipeline keeps no counts.",
        "- A component list for the C# SDK: its package on NuGet names its dependencies.",
        "- Raw coverage and profiler output: it stays in the pipeline.",
    ]
    return "\n".join(lines) + "\n"


# === Entry Point === #
