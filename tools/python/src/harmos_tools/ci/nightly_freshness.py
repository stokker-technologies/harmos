# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Decide Whether Nightly Builds, And Which Branch It Builds.

Nightly builds the standing `release/v*` review branch when one is open: it is the latest green `dev` plus the
version bump, so a stable release can reuse that nightly's results unchanged. The schedule fires on `dev`, which
dispatches Nightly onto the review branch and builds nothing itself; without an open review, `dev` builds.
"""

# === Imports === #

# Standard Library Imports
import os
import re
import subprocess
from pathlib import Path

# Third Party Imports
# Local Imports
from ..process import spawn_flags

# Type Checking Imports

# === Public Exports === #

# === Constants === #

DEV = "refs/heads/dev"
REVIEW = "refs/heads/release/v"

# === Types === #

# === Classes === #

# === Public Functions === #


def run() -> int:
    from ..release.review import pages

    reference = os.environ["GITHUB_REF"]
    if reference != DEV and not reference.startswith(REVIEW):
        raise ValueError("nightly requires dev or a release review branch; Run Nightly from dev")
    head = os.environ["GITHUB_SHA"]
    build = True
    if reference == DEV:
        reviews = [
            review for review in pages("pulls?state=open&base=dev", None) if review.get("head", {}).get("ref", "").startswith("release/v")
        ]
        if len(reviews) == 1:
            branch, head = reviews[0]["head"]["ref"], reviews[0]["head"]["sha"]
            if _published() != head:
                _command(
                    "gh",
                    "api",
                    "-X",
                    "POST",
                    f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/workflows/nightly.yml/dispatches",
                    "-f",
                    f"ref={branch}",
                )
                print(f"Nightly dispatched onto {branch} at {head}")
            build = False
    if build and os.environ["GITHUB_EVENT_NAME"] == "schedule":
        build = _published() != head
    for status in ("in_progress", "queued"):
        runs = pages(f"actions/workflows/nightly.yml/runs?head_sha={head}&status={status}", "workflow_runs")
        if any(int(run["id"]) < int(os.environ["GITHUB_RUN_ID"]) for run in runs):
            build = False
            break
    output = Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8")
    try:
        output.write(f"build={str(build).lower()}\n")
    finally:
        output.close()
    return 0


# === Private Functions === #


def _published() -> str | None:
    """The Commit Of The Current Nightly Tag; A Missing Tag Is The First Nightly, Other Failures Fail Closed."""
    from ..release.review import request

    result = subprocess.run(
        ["gh", "api", "--include", f"repos/{os.environ['GITHUB_REPOSITORY']}/git/ref/tags/nightly"],
        check=False,
        capture_output=True,
        text=True,
        creationflags=spawn_flags(),
    )
    if result.returncode and not re.search(r"HTTP/\S+ 404", result.stdout) and "HTTP 404" not in result.stderr:
        raise RuntimeError("nightly tag lookup failed; Run Nightly from dev and verify access to its remote tag")
    return None if result.returncode else request("git/ref/tags/nightly")["object"]["sha"]


def _command(*arguments: str) -> None:
    subprocess.run(list(arguments), check=True, creationflags=spawn_flags())


# === Entry Point === #
