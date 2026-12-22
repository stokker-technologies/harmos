# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Check Every Published Crate From Its Packaged Files, With All Features."""

# === Imports === #

# Standard Library Imports
import re
import shutil
import tarfile
import time
from pathlib import Path

# Third Party Imports
# Local Imports
from ..build import cargo
from ..release import crates, policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #

# === Public Functions === #


def check(directory: Path) -> None:
    """Compile The Packaged Sources Outside Their Repository Folders, Reusing The Workspace's Compiled Dependencies."""
    packages = crates.publishable(directory)
    selection = [argument for name in packages for argument in ("--package", name)]
    # Archives And Sources Stay Under target/, Where No Relative Path Reaches A Repository File.
    root = directory / "target/packaged"
    shutil.rmtree(root, ignore_errors=True)
    archives = root / "archives"
    command = ["cargo", "package", "--locked", "--allow-dirty", "--no-verify", "--target-dir", str(archives), *selection]
    policy.execute(directory, command)
    # Archived Files All Carry One Fixed Time, Which Would Hide A Change From Cargo.
    now = time.time()
    folders = {}
    for name, package in packages.items():
        folder = f"{name}-{package['version']}"
        bundle = tarfile.open(archives / "package" / f"{folder}.crate")
        try:
            bundle.extractall(root, filter=lambda member, path: tarfile.data_filter(member, path).replace(mtime=now))
        finally:
            bundle.close()
        folders[name] = folder
    # The Same Profiles And Lock File Keep Every Registry Dependency Identical To The Workspace Lint's.
    text = (directory / "Cargo.toml").read_text(encoding="utf-8")
    profiles = re.findall(r"(?ms)^\[profile\..*?(?=^\[|\Z)", text)
    members = ", ".join(f'"{folder}"' for folder in folders.values())
    patches = "".join(f'{name} = {{ path = "{folder}" }}\n' for name, folder in folders.items())
    manifest = f'[workspace]\nresolver = "3"\nmembers = [{members}]\n\n[patch.crates-io]\n{patches}\n{"".join(profiles)}'
    (root / "Cargo.toml").write_text(manifest, encoding="utf-8", newline="\n")
    shutil.copy2(directory / "Cargo.lock", root / "Cargo.lock")
    arguments = ["--workspace", "--lib", "--all-features", "--manifest-path", str(root / "Cargo.toml")]
    if cargo.focused(directory, "check", arguments):
        raise policy.ToolError("a packaged crate does not compile; Move every file it reads into the crate's own folder")


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    check(policy.root())
