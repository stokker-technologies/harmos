# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Own Release Assets."""

# === Imports === #

# Standard Library Imports
import hashlib
import shutil
import zipfile
from pathlib import Path

# Third Party Imports
# Local Imports
from ..package import run
from . import compliance, layout, policy, reports

# Type Checking Imports

# === Public Exports === #

# === Constants === #

SUMS = "SHA256SUMS"
SIGNATURE = "SHA256SUMS.minisig"
STATE = "published.json"
ASSETS = "target/release-assets"
SHARED = "any"

# === Types === #

# === Classes === #

# === Public Functions === #


def inventory(directory: Path, settings: dict, selected: str, tag: str, profile: str | None = None) -> list[dict]:
    """Resolve The Platform's Reference Host Archive From Its Existing Package."""
    profile = policy.profile() if profile is None else profile
    name = layout.conformance_name(directory, settings, selected, tag[1:])
    relative = f"target/package/{profile}/{selected}/rust/{name}"
    run.regular(directory, relative)
    return [{"name": name, "path": relative, "target": selected}]


def stage(
    directory: Path,
    settings: dict,
    tag: str,
    targets: list[str],
    profile: str | None = None,
    *,
    channel: str = "stable",
) -> list[dict]:
    """Replace Release Staging With The Exact Channel Inventory From Existing Packages."""
    if channel not in {"stable", "nightly"}:
        raise policy.ToolError(
            "release channel must be stable or nightly; Rebuild and stage the declared release packages before verifying their inventory"
        )
    if not targets:
        raise policy.ToolError(
            "release staging requires at least one packaged target; "
            "Rebuild and stage the declared release packages before verifying their inventory"
        )
    profile = policy.profile() if profile is None else profile
    root = staging_root(directory)
    if root.is_symlink() or root.exists() and not root.is_dir():
        raise policy.ToolError(
            f"release staging requires a regular directory: {root}; "
            "Rebuild and stage the declared release packages before verifying their inventory"
        )
    # Validate Directory Shapes Before Removing Any Owned Staging.
    for owned in [*targets, SHARED]:
        destination = policy.inside(root, owned)
        if destination == root or destination.is_symlink() or destination.exists() and not destination.is_dir():
            raise policy.ToolError(
                f"release staging requires a regular directory: {destination}; "
                "Rebuild and stage the declared release packages before verifying their inventory"
            )
    for owned in [*targets, SHARED]:
        destination = policy.inside(root, owned)
        if destination.exists():
            shutil.rmtree(destination)
        destination.mkdir(parents=True)
    shared = root / SHARED
    files = []
    for selected in targets:
        for asset in inventory(directory, settings, selected, tag, profile):
            destination = root / selected / asset["name"]
            shutil.copyfile(run.regular(directory, asset["path"]), destination)
            files.append(describe(root, destination))
    protocol = shared / f"harmos-proto-{tag[1:]}.zip"
    source = directory / "proto"
    definitions = sorted(source.rglob("*.proto"))
    if not definitions:
        raise policy.ToolError(
            "protocol archive requires definitions; Rebuild and stage the declared release packages before verifying their inventory"
        )
    behaviour = run.regular(directory, "proto/harmos/plugin/v1/behaviour.md")
    archive = zipfile.ZipFile(protocol, "w", compression=zipfile.ZIP_DEFLATED)
    try:
        for path in [*definitions, behaviour]:
            original = run.regular(source, path.relative_to(source).as_posix())
            archive.write(original, original.relative_to(source).as_posix())
    finally:
        archive.close()
    files.append(describe(root, protocol))
    # Stable Releases Carry the Results of the Nightly That Built Their Review Branch.
    tests = reports.summary(directory)
    files.append(describe(root, compliance.stage(directory, shared, settings, tag[1:], targets, profile, tests)))
    files.append(describe(root, reports.stage(directory, shared, tag[1:])))
    (shared / SUMS).write_text("".join(f"{item['sha256']}  {item['name']}\n" for item in files), encoding="utf-8")
    files.append(describe(root, shared / SUMS))
    layout.upload_manifest(directory, root, files)
    return files


def checksums(path: Path, inventory: dict) -> None:
    expected = {name: item["sha256"] for name, item in inventory.items() if name not in {SUMS, SIGNATURE}}
    actual = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        digest, separator, name = line.partition("  ")
        if not separator or name in actual:
            raise policy.ToolError(
                "invalid or duplicate SHA256SUMS entry; Rebuild and stage the declared release packages before verifying their inventory"
            )
        actual[name] = digest
    if actual != expected:
        raise policy.ToolError(
            "SHA256SUMS differs from upload.json; Rebuild and stage the declared release packages before verifying their inventory"
        )


def read(root: Path, item: dict) -> bytes:
    data = policy.inside(root, item["path"]).read_bytes()
    if hashlib.sha256(data).hexdigest() != item["sha256"]:
        raise policy.ToolError(
            f"staged release bytes changed: {item['name']}; "
            "Rebuild and stage the declared release packages before verifying their inventory"
        )
    return data


def describe(root: Path, path: Path) -> dict:
    data = path.read_bytes()
    return {"name": path.name, "path": path.relative_to(root).as_posix(), "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}


def staging_root(directory: Path) -> Path:
    return policy.inside(directory, ASSETS)


def package(settings: dict) -> str:
    """The GitLab Generic Package That Carries The Release Downloads."""
    return settings.get("package", settings["product"])


# === Private Functions === #

# === Entry Point === #
