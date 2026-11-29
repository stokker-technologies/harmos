# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Rehearse Release / Prepare And The Tag Gate Before A Release, One Actionable Line Per Failure."""

# === Imports === #

# Standard Library Imports
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Callable
from pathlib import Path

# Third Party Imports
# Local Imports
import harmos_tools.release.crates
import harmos_tools.release.source

from ..process import spawn_flags
from . import pins, policy, prepare, registry, review, version

# Type Checking Imports

# === Public Exports === #

# === Constants === #

FAILURES = (policy.ToolError, OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError)

# === Types === #

# === Classes === #

# === Public Functions === #


def packaging(directory: Path) -> list[str]:
    """Prepare HEAD In A Throwaway Worktree, Then Run Every Check Release / Prepare And Publication Depend On."""
    failures: list[str] = []

    def step(label: str, action: Callable[[], object], hint: str = "") -> bool:
        print(f"== Preflight / {label}", flush=True)
        try:
            action()
        except FAILURES as error:
            failures.append(f"{label}: {hint or error}")
            return False
        return True

    crates = harmos_tools.release.crates
    tree = worktree(directory)
    # The Worktree's Cargo Builds Share This Checkout's Target.
    previous = _override({"CARGO_TARGET_DIR": os.environ.get("CARGO_TARGET_DIR") or str(directory / "target")})
    try:
        settings = policy.policy(tree, "release")
        current = harmos_tools.release.source.release_tag(tree)[1:]
        print("== Preflight / Prepare", flush=True)
        try:
            prepare.refresh(tree, settings, prepare.planned_version(tree, current))
        except prepare.Unwarranted:
            print(
                f"v{current} is released and no commit since warrants a new version; nothing to release, Prepare rehearsal skipped",
                flush=True,
            )
            return failures
        except FAILURES as error:
            return [f"Prepare: {error}"]
        step("Version", lambda: version.run(tree, "check"))
        for lock in harmos_tools.release.source.tracked(tree, "*uv.lock"):
            command = ["uv", "lock", "--check", "--project", Path(lock).parent.as_posix()]
            step(f"Lock {lock}", lambda command=command: policy.execute(tree, command), stale(lock))
        for lock in harmos_tools.release.source.tracked(tree, "*Cargo.lock"):
            manifest = (Path(lock).parent / "Cargo.toml").as_posix()
            command = ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", manifest]
            step(f"Lock {lock}", lambda command=command: policy.execute(tree, command, capture=True), stale(lock))
        findings: list[str] = []
        step("Manifests", lambda: findings.extend(crates.audit(tree)))
        failures.extend(f"Manifests: {finding}" for finding in findings)
        # A Git Pin Refuses The Strict Dry Run Only; Packaging Without Verification Still Proves Every Manifest.
        if step("Pins", lambda: pins.check(tree)):
            step("Crates", lambda: crates.rehearse(tree, skip_published=False))
        else:
            for name in crates.publication_order(crates.publishable(tree)):
                command = ["cargo", "package", "--no-verify", "--exclude-lockfile", "--allow-dirty", "--package", name]
                step(
                    f"Package {name}",
                    lambda command=command: policy.execute(tree, command),
                    f"{name} does not package; Fix the error above",
                )
        # The Same Wheel Build As `mise -C sdk/python run build`, Inside The Throwaway Worktree.
        command = [sys.executable, "-m", "build", "--wheel", "--no-isolation", "--outdir", "target/build/dev/any/python", "sdk/python"]
        step("Python SDK", lambda: policy.execute(tree, command))
    finally:
        _restore(previous)
        remove(directory, tree)
    return failures


def tag_gate(directory: Path, number: int) -> list[str]:
    """Run The Release / Review And Release / Tag Evidence Checks Read-Only Against One Merged Release Review."""
    settings = policy.policy(directory, "release")
    if settings.get("provider") != "github":
        return ["Tag gate: the emulation reads GitHub evidence; Run Release / Tag on GitLab"]
    failures: list[str] = []
    previous = _override({"GH_TOKEN": os.environ.get("GH_TOKEN") or _gh_token()})
    try:
        pull = registry.document(settings, f"pulls/{number}") or {}
        branch = pull.get("head", {}).get("ref", "")
        sha = pull.get("merge_commit_sha") or ""
        if (
            pull.get("merged") is not True
            or pull.get("base", {}).get("ref") != "dev"
            or not branch.startswith(registry.RELEASE_BRANCH + "v")
        ):
            return [f"Review: #{number} is not a merged release/v<version> review into dev; Pass the number of one"]
        name = branch.removeprefix(registry.RELEASE_BRANCH)
        policy.execute(directory, ["git", "fetch", "--quiet", "--no-tags", "origin", sha])
        found = registry.release_review(settings, sha, branch)
        if found is None or found["number"] != number:
            failures.append(f"Review lookup: merge commit {sha} does not identify #{number} alone; Release / Tag would refuse it")
        existing = registry.remote_tag(settings, name)
        if existing not in (None, sha):
            failures.append(f"Tag: {name} already identifies {existing}; a release tag never moves")
        packages, builds = _review_evidence(directory)
        evidence = {
            "GITHUB_ACTIONS": "true",
            "GITHUB_REPOSITORY": settings["repository"],
            "GITHUB_REF": "refs/tags/" + name,
            # The Ruleset Protects The Tag Once It Exists; The Emulation Asserts Only The Review Evidence.
            "GITHUB_REF_PROTECTED": "true",
            "REVIEW_RELEASE": "true",
            "REVIEW_PACKAGES": packages,
            "REVIEW_BUILDS": builds,
        }
        emulated = _override(evidence)
        try:
            review.lookup(sha)
        except FAILURES as error:
            failures.append(f"CI evidence: {error}")
        finally:
            _restore(emulated)
        if found is not None:
            try:
                registry.rehearsed(directory, settings, found, sha)
            except FAILURES as error:
                failures.append(f"Rehearsal evidence: {error}")
    finally:
        _restore(previous)
    return failures


def stale(lock: str) -> str:
    return f"{lock} fails its lock check after Prepare; if it is stale, Add its refresh to [release] lock_commands in tools/project.toml"


def worktree(directory: Path) -> Path:
    """A Detached Worktree Of HEAD Under target/, Which remove() Deletes."""
    (directory / "target").mkdir(exist_ok=True)
    tree = Path(tempfile.mkdtemp(prefix="release-preflight-", dir=directory / "target")) / "tree"
    try:
        policy.execute(directory, ["git", "worktree", "add", "--quiet", "--detach", str(tree), "HEAD"])
    except policy.ToolError:
        shutil.rmtree(tree.parent, ignore_errors=True)
        raise
    return tree


def remove(directory: Path, tree: Path) -> None:
    removed = subprocess.run(["git", "worktree", "remove", "--force", str(tree)], cwd=directory, check=False, creationflags=spawn_flags())
    shutil.rmtree(tree.parent, ignore_errors=True)
    if removed.returncode:
        # Only A Worktree Whose Directory Is Gone Loses Its Record, Which Is Now This One.
        subprocess.run(["git", "worktree", "prune"], cwd=directory, check=False, creationflags=spawn_flags())


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--review", type=int, help="Emulate The Tag Gate For This Merged Release Review Instead")
    options = parser.parse_args(arguments)
    directory = policy.root()
    try:
        failures = packaging(directory) if options.review is None else tag_gate(directory, options.review)
    except FAILURES as error:
        failures = [f"Preflight: {error}"]
    for failure in failures:
        print(failure, file=sys.stderr)
    print(f"Preflight: {len(failures)} failure(s)" if failures else "Preflight: passed", flush=True)
    return int(bool(failures))


# === Private Functions === #


def _override(values: dict[str, str]) -> dict[str, str | None]:
    previous = {name: os.environ.get(name) for name in values}
    os.environ.update(values)
    return previous


def _restore(previous: dict[str, str | None]) -> None:
    for name, value in previous.items():
        if value is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = value


def _review_evidence(directory: Path) -> tuple[str, str]:
    """The Package And Build Evidence Release / Review Requires, Read From The Release Workflow."""
    workflow = harmos_tools.release.source.RELEASE_WORKFLOW
    text = (directory / ".github/workflows" / workflow).read_text(encoding="utf-8")
    values = []
    for name in ("REVIEW_PACKAGES", "REVIEW_BUILDS"):
        match = re.search(rf"^\s*{name}: '(\[.*\])'\s*$", text, re.MULTILINE)
        if match is None:
            raise policy.ToolError(f"Tag gate: {workflow} declares no {name} for Release / Review; Declare it on the Release / Review job")
        values.append(match.group(1))
    return values[0], values[1]


def _gh_token() -> str:
    result = subprocess.run(["gh", "auth", "token"], check=False, capture_output=True, text=True, creationflags=spawn_flags())
    if result.returncode or not result.stdout.strip():
        raise policy.ToolError("Tag gate: GitHub evidence is unreadable; Set GH_TOKEN or sign in with gh auth login")
    return result.stdout.strip()


# === Entry Point === #

if __name__ == "__main__":
    raise SystemExit(main())
