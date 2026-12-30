# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Run Explicit Release Operations."""

# === Imports === #

# Standard Library Imports
import argparse
import json
import sys
from pathlib import Path

# Third Party Imports
# Local Imports
import harmos_tools.release.crates
import harmos_tools.release.python_registry

from . import assets, finalize, identity, open_review, policy, prepare, publish, registry, rehearse, signing, source, tag, verify

# Type Checking Imports

# === Public Exports === #

# === Constants === #

VERBS = [
    "prepare",
    "review",
    "rehearse",
    "identity",
    "tag",
    "crates",
    "key",
    "stage",
    "sign",
    "publish",
    "python",
    "finalize",
    "verify",
    "guard",
    "assets",
]


# === Types === #

# === Classes === #

# === Public Functions === #


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("verb", choices=VERBS)
    parser.add_argument("--target", help="Rehearse native, one declared release target, or all targets; hosted runs require all.")
    parser.add_argument("--profile", choices=("dev", "release"), help="Local rehearsal package profile; defaults to release.")
    parser.add_argument("--stage-only", action="store_true", help="Local rehearsal staging without registry dry-runs.")
    parser.add_argument("--channel", choices=("stable", "nightly"), default="stable", help="Rehearsal release channel.")
    options = parser.parse_args(arguments)
    try:
        run(
            policy.root(),
            options.verb,
            target=options.target,
            profile=options.profile,
            stage_only=options.stage_only,
            channel=options.channel,
        )
    except prepare.Unwarranted as error:
        print(f"release: {error}", file=sys.stderr)
        return prepare.UNWARRANTED
    except (policy.ToolError, OSError, ValueError, KeyError, TypeError) as error:
        print(f"release: {error}", file=sys.stderr)
        return 1
    return 0


def run(
    directory: Path,
    verb: str,
    *,
    target: str | None = None,
    profile: str | None = None,
    stage_only: bool = False,
    channel: str = "stable",
) -> None:
    if verb != "rehearse" and (target is not None or profile is not None or stage_only or channel != "stable"):
        raise policy.ToolError(
            "--target, --profile, --stage-only and --channel are supported only by rehearsal; "
            "Select the supported release operation and pass only its declared arguments"
        )
    settings = policy.policy(directory, "release")
    match verb:
        case "prepare":
            prepare.run(directory, settings)
        case "review":
            open_review.run(directory, settings)
        case "rehearse":
            rehearse.run(directory, settings, target=target, profile=profile or "release", stage_only=stage_only, channel=channel)
        case "identity":
            identity.run(directory, settings)
        case "tag":
            tag.run(directory, settings)
        case "crates":
            harmos_tools.release.crates.publish(directory)
        case "key":
            signing.check(directory, settings)
        case "stage":
            publish.stage(directory, settings)
        case "sign":
            signing.sign(directory, settings, source.release_tag(directory))
        case "publish":
            publish.run(directory, settings)
        case "python":
            harmos_tools.release.python_registry.publish(directory, settings, dry_run=False)
        case "finalize":
            finalize.run(directory, settings)
        case "verify":
            verify.run(directory, settings)
        case "guard":
            registry.require_tag(directory, source.release_tag(directory))
        case "assets":
            inventory = assets.inventory(directory, settings, source.native_target(settings), source.release_tag(directory))
            print(json.dumps(inventory, indent=2))
        case _:
            raise policy.ToolError(f"Select a supported release operation: {verb}")


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    raise SystemExit(main())
