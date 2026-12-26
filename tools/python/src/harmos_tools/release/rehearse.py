# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Own Release Rehearse."""

# === Imports === #

# Standard Library Imports
from pathlib import Path

import harmos_tools.release.assets
import harmos_tools.release.conformance

# Third Party Imports
# Local Imports
import harmos_tools.release.crates
import harmos_tools.release.python_registry
import harmos_tools.release.requirements
import harmos_tools.release.source

from . import layout, policy, version

# Type Checking Imports

# === Public Exports === #

# === Constants === #


# === Types === #

# === Classes === #

# === Public Functions === #


def run(
    directory: Path,
    settings: dict,
    *,
    target: str | None = None,
    profile: str = "release",
    stage_only: bool = False,
    channel: str = "stable",
) -> None:
    """Stage Selected Local Packages Or Every Hosted Target And Dry-Run Every Registry, Without Publishing Credentials."""
    hosted = harmos_tools.release.source.continuous_integration()
    if profile not in {"dev", "release"}:
        raise policy.ToolError(
            "rehearsal profile must be dev or release; "
            "Build complete packages for the selected profile and declared release targets before rehearsal"
        )
    if hosted and (profile != "release" or stage_only):
        raise policy.ToolError(
            "hosted rehearsal requires complete release-profile verification; "
            "Build complete packages for the selected profile and declared release targets before rehearsal"
        )
    if hosted and target not in (None, "all"):
        raise policy.ToolError(
            "hosted rehearsal requires all declared release targets; "
            "Build complete packages for the selected profile and declared release targets before rehearsal"
        )
    target = target or ("all" if hosted else "native")
    selected = harmos_tools.release.source.native_target(settings) if target == "native" else target
    if selected != "all" and selected not in settings.get("targets", []):
        raise policy.ToolError(
            f"undeclared release target: {selected}; "
            "Build complete packages for the selected profile and declared release targets before rehearsal"
        )
    targets = list(settings.get("targets", [])) if selected == "all" else [selected]
    credentials = policy.CredentialScope(settings, profile=profile)
    try:
        harmos_tools.release.requirements.refuse_overrides(directory)
        revision = harmos_tools.release.source.revision(directory) if stage_only else None
        stage(directory, settings, profile=profile, targets=targets, channel=channel, source_revision=revision)
        if not stage_only:
            # On Stable The Crate Dry Run Refuses Git Pins; Nightly Reports Them As Pending.
            harmos_tools.release.crates.rehearse(directory, skip_published=False, channel=channel)
            harmos_tools.release.python_registry.publish(directory, settings, dry_run=True)
    finally:
        credentials.close()
    print(f"release {'staging' if stage_only else 'rehearsal'} passed using staged {profile}-profile packages on the {channel} channel")


def stage(
    directory: Path,
    settings: dict,
    *,
    profile: str,
    targets: list[str],
    channel: str,
    source_revision: str | None = None,
    release_notes: str | None = None,
) -> None:
    """Stage Every Target's Packages Like A Release And Run The Native Downloads From Them, Offline."""
    tag = harmos_tools.release.source.release_tag(directory)
    version.run(directory, "check")
    root = harmos_tools.release.assets.staging_root(directory)
    missing = [selected for selected in targets if not (directory / "target/package" / profile / selected).is_dir()]
    if missing:
        raise policy.ToolError(
            f"{profile} packages are missing for release targets: {', '.join(missing)}; "
            "Build complete packages for the selected profile and declared release targets before rehearsal"
        )
    harmos_tools.release.assets.stage(
        directory, settings, tag, targets, profile=profile, source_revision=source_revision, release_notes=release_notes, channel=channel
    )
    files = layout.uploads(directory, staged=True)
    harmos_tools.release.assets.checksums(
        root / harmos_tools.release.assets.SHARED / harmos_tools.release.assets.SUMS, {item["name"]: item for item in files}
    )
    native = harmos_tools.release.source.native()
    if native in targets:
        # The staged bytes themselves run, from an isolated directory, exactly as a user's download would.
        harmos_tools.release.conformance.verify(directory, settings, profile, native, root)
    print(
        f"staged {len(files) - 1} download(s) and {harmos_tools.release.assets.SUMS} for {', '.join(targets)} in {root.relative_to(directory)}"
    )


# === Private Functions === #

# === Entry Point === #
