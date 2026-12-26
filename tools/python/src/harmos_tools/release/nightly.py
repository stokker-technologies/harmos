# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Publish Existing Release Packages To The Mutable Nightly Prerelease."""

# === Imports === #

# Standard Library Imports
import hashlib
import json
import os
import re
import sys
import tomllib
import urllib.parse
from datetime import UTC, datetime
from pathlib import Path

# Third Party Imports
# Local Imports
from .. import temporary
from . import assets, conformance, layout, policy, registry, rehearse, reports, requirements, source

# Type Checking Imports

# === Public Exports === #

# === Constants === #

TAG = "nightly"
TITLE = "Nightly"
PROFILE = "release"
SUMMARY = (
    "Nightly release-profile build of the open release review branch (or `dev` when none is open), replaced by each nightly run. "
    "Not a stable release: unsigned, published before the nightly suite finishes, and may be broken."
)
GITHUB_EVENTS = frozenset({"schedule", "workflow_dispatch"})
GITLAB_SOURCES = frozenset({"schedule", "web", "api"})
# GitHub Release Immutability Freezes Tags And Assets, Which A Mutable Prerelease Cannot Survive.
IMMUTABLE = (
    "the nightly release is immutable; the repository owner must disable "
    "Settings > General > Releases > Enable release immutability before nightly can publish"
)

# === Types === #

# === Classes === #

# === Public Functions === #


def publish(directory: Path) -> None:
    settings = policy.policy(directory, "release")
    if settings.get("nightly") is not True:
        raise policy.ToolError(
            "release.nightly must opt in to nightly publication; Enable release.nightly in tools/project.toml before publication"
        )
    github = settings["provider"] == "github"
    sha, identifier, url = _github_source() if github else _gitlab_source()
    matching = re.fullmatch(r"[0-9a-f]{40,64}", sha) and identifier.isdecimal() and source.revision(directory) == sha
    if not matching:
        raise policy.ToolError(
            f"{TAG} checkout must match the source CI commit; "
            "Inspect the Nightly provider response and repair its publication inputs or credentials"
        )

    source_run = f"[{identifier}]({url})"
    endpoint = f"releases/tags/{TAG}" if github else f"releases/{TAG}"
    previous = registry.document(settings, endpoint, channel=True)
    previous_notes = (previous or {}).get("body" if github else "description", "")
    credentials = policy.CredentialScope(settings, profile=PROFILE)
    try:
        requirements.refuse_overrides(directory)
        content = _notes(directory, settings, sha, source_run, previous_notes)
        rehearse.stage(
            directory, settings, profile=PROFILE, targets=list(settings.get("targets", [])), channel="nightly", release_notes=content
        )
    finally:
        credentials.close()

    files = layout.uploads(directory, staged=True)
    notes = json.loads((directory / assets.ASSETS / assets.SHARED / "release.json").read_text(encoding="utf-8"))["notes"]
    if github:
        _github(directory, settings, files, sha, identifier, notes)
    else:
        _gitlab(settings, files, sha, identifier, notes)


def verify(directory: Path) -> None:
    """Verify The Run-Owned Nightly Inventory And Every Remote Asset Digest."""
    settings = policy.policy(directory, "release")
    sha, identifier, url = _github_source()
    current = registry.document(settings, "releases/tags/nightly", channel=True)
    identity = f"| CI Run | [{identifier}]({url}) |"
    if not current or identity not in current["body"].splitlines():
        raise policy.ToolError(
            "Nightly verification belongs to a replaced publication; "
            "Verify the current Nightly publication instead of the replaced inventory"
        )
    if _tag(settings) != sha:
        raise policy.ToolError(
            "Nightly tag differs from the source commit; "
            "Inspect the Nightly provider response and repair its publication inputs or credentials"
        )
    files = layout.uploads(directory)
    endpoint = f"releases/{current['id']}"
    remote = {item["name"]: item for item in registry.pages(settings, endpoint + "/assets", channel=True)}
    if set(remote) != {item["name"] for item in files}:
        raise policy.ToolError(
            "Nightly verification inventory differs; Inspect the Nightly provider response and repair its publication inputs or credentials"
        )
    verified = []
    downloads_directory = temporary.Directory()
    downloads = downloads_directory.path
    try:
        for item in files:
            data = registry.request(settings, f"releases/assets/{remote[item['name']]['id']}", binary=True, channel=True)
            if data is None:
                raise policy.ToolError(
                    "Nightly download is unavailable; "
                    "Inspect the Nightly provider response and repair its publication inputs or credentials"
                )
            digest = hashlib.sha256(data).hexdigest()
            mutable = item["name"] in {"release.json", "benchmarks.json", assets.SUMS} or item["name"].startswith("harmos-reports-")
            if not mutable and (digest != item["sha256"] or len(data) != item["size"]):
                raise policy.ToolError(
                    "Nightly download differs from the publication inventory; "
                    "Inspect the Nightly provider response and repair its publication inputs or credentials"
                )
            (downloads / item["name"]).write_bytes(data)
            verified.append({**item, "sha256": digest, "size": len(data)})
        assets.checksums(downloads / assets.SUMS, {item["name"]: item for item in verified})
        _verify_assets(settings, endpoint, verified, "published inventory differs")
        conformance.verify(directory, settings, PROFILE, source.native_target(settings), downloads)
    finally:
        downloads_directory.close()


def report(directory: Path, results: dict, url: str) -> bool:
    """Append Run-Owned Results And Replace Reports, Index And Checksums Together."""
    settings = policy.policy(directory, "release")
    sha, identifier, source_url = _github_source()
    if url != source_url or source.revision(directory) != sha:
        raise policy.ToolError(
            "Nightly report must match the source CI commit and run; "
            "Inspect the Nightly provider response and repair its publication inputs or credentials"
        )
    current = registry.document(settings, "releases/tags/nightly", channel=True)
    identity = f"| CI Run | [{identifier}]({url}) |"
    if not current or identity not in current["body"].splitlines() or _tag(settings) != sha:
        print("A Newer Run Replaced Nightly; Leaving Its Reports Unchanged")
        return False
    files = layout.uploads(directory)
    endpoint = f"releases/{current['id']}"
    remote = {item["name"]: item for item in registry.pages(settings, endpoint + "/assets", channel=True)}
    if set(remote) != {item["name"] for item in files}:
        raise policy.ToolError(
            "Nightly report asset names differ from publication inventory; "
            "Inspect the Nightly provider response and repair its publication inputs or credentials"
        )
    sums_data = registry.request(settings, f"releases/assets/{remote[assets.SUMS]['id']}", binary=True, channel=True)
    if sums_data is None:
        raise policy.ToolError(
            "Nightly checksums are unavailable; Inspect the Nightly provider response and repair its publication inputs or credentials"
        )
    checksums = dict(line.split("  ", 1)[::-1] for line in sums_data.decode("utf-8").splitlines())
    root = directory / assets.ASSETS
    for item in files:
        data = registry.request(settings, f"releases/assets/{remote[item['name']]['id']}", binary=True, channel=True)
        if data is None:
            raise policy.ToolError(
                "Nightly report input is unavailable; "
                "Inspect the Nightly provider response and repair its publication inputs or credentials"
            )
        digest = hashlib.sha256(data).hexdigest()
        mutable = item["name"] in {"release.json", "benchmarks.json", assets.SUMS} or item["name"].startswith("harmos-reports-")
        if item["name"] != assets.SUMS and digest != checksums.get(item["name"]):
            raise policy.ToolError(
                "Nightly report input checksum differs; "
                "Inspect the Nightly provider response and repair its publication inputs or credentials"
            )
        if not mutable and (digest != item["sha256"] or len(data) != item["size"]):
            raise policy.ToolError(
                "Nightly report input digest differs; "
                "Inspect the Nightly provider response and repair its publication inputs or credentials"
            )
        destination = policy.inside(directory, item["path"])
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes(data)
    shared = root / assets.SHARED
    # Read Structured Input
    text = (shared / "release.json").read_text(encoding="utf-8")
    document = json.loads(text)
    version = document["downloads"]["version"]
    summary, _ = reports.collect(directory)
    marker = "<!-- nightly-results -->"
    notes = current["body"].split(marker, 1)[0].rstrip()
    notes += "\n\n" + marker + "\n" + reports.table(summary, results, url) + "\n"
    replaced = {f"harmos-reports-{version}.zip", "benchmarks.json", "release.json", assets.SUMS}
    inventory = [assets.describe(root, directory / item["path"]) for item in files if item["name"] not in replaced]
    documentation = assets.documentation_archive(directory, root, f"v{version}", "nightly")
    if documentation is not None:
        inventory = [item for item in inventory if item["name"] != documentation.name]
        inventory.append(assets.describe(root, documentation))
    attached = any(item["name"] == "harmos-docs-nightly.zip" for item in inventory)
    notes += f"\nDocumentation Archive: {'Attached' if attached else 'Unavailable; see documentation build results'}.\n"
    for destination in reports.stage(directory, shared, version):
        inventory.append(assets.describe(root, destination))
    document["notes"] = notes
    document["downloads"] = layout.downloads(
        settings,
        version=version,
        channel="nightly",
        tag=TAG,
        published=document["pub_date"],
        files=inventory,
        sums="".join(f"{item['sha256']}  {item['name']}\n" for item in inventory),
    )
    policy.write_json(shared / "release.json", document)
    inventory.append(assets.describe(root, shared / "release.json"))
    (shared / assets.SUMS).write_text("".join(f"{item['sha256']}  {item['name']}\n" for item in inventory), encoding="utf-8")
    inventory.append(assets.describe(root, shared / assets.SUMS))
    layout.upload_manifest(directory, root, inventory)
    uploads = layout.uploads(directory, staged=True)
    # The Workflow Serializes This Update With Publication; Recheck Identity Before Mutating Assets.
    latest = registry.document(settings, "releases/tags/nightly", channel=True)
    if latest is None or latest["id"] != current["id"] or identity not in latest["body"].splitlines():
        print("A Newer Run Replaced Nightly; Leaving Its Reports Unchanged")
        return False
    return _github(directory, settings, uploads, sha, identifier, notes)


# === Private Functions === #


def _github_source() -> tuple[str, str, str]:
    """The Commit, Run Identifier And Run URL Of A Scheduled Or Dispatched Dev Or Release Review Run."""
    event_name = os.environ.get("GITHUB_EVENT_NAME")
    if event_name not in GITHUB_EVENTS:
        raise policy.ToolError(
            f"nightly cannot publish from a {event_name} event; Run Nightly from its configured schedule or manual pipeline event"
        )
    reference = os.environ.get("GITHUB_REF", "")
    if reference != "refs/heads/dev" and not reference.startswith("refs/heads/release/v"):
        raise policy.ToolError("nightly publishes only from dev or a release review branch; Run Nightly from dev")
    identifier = os.environ["GITHUB_RUN_ID"]
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    return os.environ["GITHUB_SHA"], identifier, f"{server}/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{identifier}"


def _gitlab_source() -> tuple[str, str, str]:
    """The Commit, Pipeline Identifier And Pipeline URL Of An Eligible GitLab Source."""
    source = os.environ.get("PIPELINE_SOURCE") or os.environ.get("CI_PIPELINE_SOURCE")
    eligible = source in GITLAB_SOURCES and os.environ.get("CI_COMMIT_BRANCH") == "dev"
    if not eligible or os.environ.get("CI_DEFAULT_BRANCH") != "dev":
        raise policy.ToolError(
            f"GitLab nightly requires a {'/'.join(sorted(GITLAB_SOURCES))} pipeline on default dev; "
            "Run the configured scheduled or web pipeline on dev"
        )
    return os.environ["CI_COMMIT_SHA"], os.environ["CI_PIPELINE_ID"], os.environ["CI_PIPELINE_URL"]


def _superseded(release: dict | None, identifier: str, field: str) -> bool:
    previous = re.search(r"(?m)^\| CI Run \| \[([0-9]+)\]", (release or {}).get(field, ""))
    return previous is not None and int(previous[1]) > int(identifier)


def _notes(directory: Path, settings: dict, sha: str, source_run: str, previous: str) -> str:
    github = settings["provider"] == "github"
    repository = (settings.get("repository") or os.environ.get("GITHUB_REPOSITORY")) if github else settings["project_id"]
    base = "https://github.com" if github else settings.get("api_url", "https://gitlab.com/api/v4").removesuffix("/api/v4")
    project = f"{base}/{repository}"
    commit = f"{project}/commit/{sha}" if github else f"{project}/-/commit/{sha}"
    subject = policy.execute(directory, ["git", "log", "-1", "--format=%s", sha], capture=True).strip().replace("|", "\\|")
    version = policy.policy(directory, "version")["value"]
    lines = [
        SUMMARY,
        "",
        "| | |",
        "|---|---|",
        f"| Commit | [`{sha[:8]}`]({commit}) {subject} |",
        f"| Version | {version} ({TAG}) |",
    ]
    manifest = directory / "Cargo.toml"
    if manifest.is_file():
        # Read Structured Input
        text = manifest.read_text(encoding="utf-8")
        cargo = tomllib.loads(text)
        dependencies = {
            **cargo.get("workspace", {}).get("dependencies", {}),
            **cargo.get("dependencies", {}),
        }
        for name, dependency in sorted(dependencies.items()):
            if isinstance(dependency, dict) and "git" in dependency:
                url = dependency["git"].removesuffix(".git")
                revision = dependency.get("rev")
                pin = (
                    f"[`{revision[:8]}`]({url}/commit/{revision})" if revision else dependency.get("tag", dependency.get("branch", "HEAD"))
                )
                lines.append(f"| {name.replace('-', ' ').title()} | {pin} (git) |")
    lines.extend(
        [
            f"| Built | {datetime.now(UTC):%Y-%m-%d %H:%M UTC} |",
            f"| CI Run | {source_run} |",
            "",
            "### Use It",
            "",
        ]
    )
    if github:
        lines.extend(
            [
                "Tools through mise:",
                "",
                "```toml",
                f'[tools."github:{repository}"]',
                f'version = "{TAG}"',
                "```",
                "",
            ]
        )
    else:
        lines.extend(
            [
                f"Tools are available from the [channel downloads]({project}/-/releases/{TAG}).",
                "",
            ]
        )
    dependency = settings["product"] + ' = { git = "' + project + '", branch = "dev" }'
    lines.extend(["Libraries through Cargo:", "", "```toml", dependency, "```", ""])
    previous_commit = re.search(r"/commit/([0-9a-f]{40,64})\)", previous)
    if previous_commit and previous_commit[1] != sha:
        revision = previous_commit[1]
        try:
            present = policy.execute(
                directory,
                ["git", "rev-parse", "--verify", "--quiet", revision + "^{commit}"],
                capture=True,
            )
        except policy.ToolError:
            present = ""
        if present.strip() == revision:
            changes = policy.execute(
                directory,
                ["git", "log", "--format=- %s", "-20", f"{revision}..{sha}"],
                capture=True,
            )
            lines.extend(["### Changes Since The Previous Build", "", changes.strip(), ""])
    lines.append("The tag and source archives identify this build; use the commit link for its permanent revision.")
    return "\n".join(lines) + "\n"


def _github(
    directory: Path,
    settings: dict,
    files: list[dict],
    sha: str,
    identifier: str,
    notes: str,
) -> bool:
    previous = registry.document(settings, f"releases/tags/{TAG}", channel=True)
    if _superseded(previous, identifier, "body"):
        print("nightly already carries a newer run")
        return False
    if previous and previous.get("immutable"):
        raise policy.ToolError(IMMUTABLE)
    # The Job Token Cannot Create A Ref Whose Workflows Differ From Dev's Without The Workflows Permission.
    if _workflows_moved(settings, sha):
        print(f"{TAG} superseded by a dev workflow change; the next nightly publishes")
        return False

    # Stage A Complete Replacement As A Separate Draft; The Published Channel Stays Untouched Until The Swap.
    staged = registry.document(
        settings,
        "releases",
        "POST",
        {
            "tag_name": f"{TAG}-{identifier}",
            "target_commitish": sha,
            "name": TITLE,
            "body": notes,
            "prerelease": True,
            "draft": True,
            "make_latest": "false",
        },
        channel=True,
    )
    if staged is None:
        raise policy.ToolError(
            "release creation returned no document; Inspect the Nightly provider response and repair its publication inputs or credentials"
        )
    endpoint = f"releases/{staged['id']}"
    try:
        for item in files:
            _upload(directory, settings, endpoint, item)
        _verify_assets(settings, endpoint, files, "upload inventory is incomplete")
    except Exception:
        _discard(settings, (staged or {})["id"])
        raise

    # Swap: Move The Tag, Release It From The Previous Channel, Then Publish The Staged Draft.
    # Updating A Ref Across Workflow Changes Needs The Workflows Permission The Job Token Cannot Hold;
    # Recreating The Tag Does Not.
    reference = registry.document(settings, f"git/ref/tags/{TAG}", channel=True)
    original = (reference or {}).get("object", {}).get("sha")
    try:
        _point_tag(settings, original, sha)
        if previous:
            registry.document(settings, f"releases/{previous['id']}", "PATCH", {"draft": True}, channel=True)
        registry.document(
            settings,
            endpoint,
            "PATCH",
            {"tag_name": TAG, "target_commitish": sha, "draft": False},
            channel=True,
        )
        published = registry.document(settings, f"releases/tags/{TAG}", channel=True)
        if (
            not published
            or published.get("id") != (staged or {})["id"]
            or published.get("tag_name") != TAG
            or published.get("target_commitish") != sha
            or published.get("draft") is not False
            or published.get("prerelease") is not True
        ):
            raise policy.ToolError(
                f"{TAG} publication could not be verified at releases/tags/{TAG}; "
                "Inspect the Nightly provider response and repair its publication inputs or credentials"
            )
        _verify_assets(settings, f"releases/{published['id']}", files, "published asset inventory differs from the staged downloads")
    except Exception:
        _restore(settings, (staged or {})["id"], previous, original)
        raise
    if published.get("immutable"):
        raise policy.ToolError(IMMUTABLE)

    # Retire The Replaced Release And Every Draft Interrupted Runs Left Behind.
    for release in registry.pages(settings, "releases", channel=True):
        if release.get("id") != (staged or {})["id"] and (release.get("draft") is True and release.get("name") == TITLE):
            registry.request(settings, f"releases/{release['id']}", "DELETE", channel=True)
    return True


def _workflows_moved(settings: dict, sha: str) -> bool:
    """Whether Dev's Head Now Carries Different Workflow Files Than The Build Commit."""
    reference = registry.document(settings, "git/ref/heads/dev", channel=True)
    if reference is None:
        raise policy.ToolError("dev reference unavailable; Verify provider access to the dev branch reference")
    head = reference["object"]["sha"]
    return head != sha and _workflows(settings, head) != _workflows(settings, sha)


def _workflows(settings: dict, revision: str) -> str | None:
    entries = registry.document(settings, f"contents/.github?ref={revision}", channel=True, collection=True) or []
    return next((entry["sha"] for entry in entries if entry["name"] == "workflows" and entry["type"] == "dir"), None)


def _upload(directory: Path, settings: dict, endpoint: str, item: dict) -> None:
    """Upload One Download, Replacing A Partial Asset Of The Same Name Left By A Failed Attempt."""
    path = policy.inside(directory, item["path"])
    name = urllib.parse.quote(item["name"], safe="")
    for attempt in range(1, registry.RETRY_ATTEMPTS + 1):
        try:
            registry.request(
                settings,
                f"{endpoint}/assets?name={name}",
                "POST",
                path.read_bytes(),
                binary=True,
                upload=True,
                channel=True,
            )
            return
        except policy.ToolError:
            if attempt == registry.RETRY_ATTEMPTS:
                raise
            for asset in registry.pages(settings, f"{endpoint}/assets", channel=True):
                if asset["name"] == item["name"]:
                    registry.request(settings, f"releases/assets/{asset['id']}", "DELETE", channel=True)


def _verify_assets(settings: dict, endpoint: str, files: list[dict], failure: str) -> None:
    assets = registry.pages(settings, f"{endpoint}/assets", channel=True)
    actual = {asset["name"]: asset["size"] for asset in assets}
    expected = {item["name"]: item["size"] for item in files}
    if (
        len(assets) != len(files)
        or actual != expected
        or "SHA256SUMS" not in actual
        or any(asset.get("state") != "uploaded" for asset in assets)
    ):
        raise policy.ToolError(f"{TAG} {failure}; Inspect the Nightly provider response and repair its publication inputs or credentials")
    inventory = {item["name"]: item for item in files}
    for asset in assets:
        item = inventory[asset["name"]]
        if asset.get("digest") not in (None, "sha256:" + item["sha256"]):
            raise policy.ToolError(
                f"{TAG} upload digest differs; Inspect the Nightly provider response and repair its publication inputs or credentials"
            )
        registry.verify_download(settings, f"releases/assets/{asset['id']}", item, channel=True)


def _point_tag(settings: dict, current: str | None, sha: str) -> None:
    if current == sha:
        return
    if current is not None:
        registry.request(settings, f"git/refs/tags/{TAG}", "DELETE", channel=True)
    registry.document(settings, "git/refs", "POST", {"ref": f"refs/tags/{TAG}", "sha": sha}, channel=True)


def _discard(settings: dict, release: int) -> None:
    try:
        registry.request(settings, f"releases/{release}", "DELETE", channel=True)
    except policy.ToolError as error:
        print(f"nightly: the staged draft remains for the next run to retire: {error}", file=sys.stderr)


def _restore(settings: dict, staged: int, previous: dict | None, original: str | None) -> None:
    """Return The Channel To The Previous Release After A Failed Swap; Report What Could Not Be Undone."""
    steps = [lambda: registry.document(settings, f"releases/{staged}", "PATCH", {"draft": True}, channel=True)]
    if original is not None:
        steps.append(lambda: _point_tag(settings, _tag(settings), original))
    if previous:
        steps.append(
            lambda: registry.document(
                settings,
                f"releases/{previous['id']}",
                "PATCH",
                {"tag_name": TAG, "draft": False},
                channel=True,
            )
        )
    steps.append(lambda: _discard(settings, staged))
    for step in steps:
        try:
            step()
        except policy.ToolError as error:
            print(f"nightly: restoring the previous channel failed: {error}", file=sys.stderr)


def _tag(settings: dict) -> str | None:
    reference = registry.document(settings, f"git/ref/tags/{TAG}", channel=True)
    return (reference or {}).get("object", {}).get("sha")


def _gitlab(settings: dict, files: list[dict], sha: str, identifier: str, notes: str) -> None:
    endpoint = f"releases/{TAG}"
    release = registry.document(settings, endpoint, channel=True)
    if _superseded(release, identifier, "description"):
        return
    if release is None:
        registry.document(
            settings,
            "releases",
            "POST",
            {"tag_name": TAG, "ref": sha, "name": TITLE, "description": notes},
            channel=True,
        )
    # Links Address This Job's Unexpiring Staged Artifacts, Never A Moving Branch.
    links = registry.pages(settings, f"{endpoint}/assets/links", channel=True)
    for link in links:
        registry.document(settings, f"{endpoint}/assets/links/{link['id']}", "DELETE", channel=True)
    for item in files:
        path = urllib.parse.quote(item["path"], safe="/")
        url = os.environ["CI_JOB_URL"] + "/artifacts/raw/" + path
        registry.document(
            settings,
            f"{endpoint}/assets/links",
            "POST",
            {
                "name": item["name"],
                "url": url,
                "direct_asset_path": "/" + item["name"],
                "link_type": "package",
            },
            channel=True,
        )
    registry.document(
        settings,
        endpoint,
        "PUT",
        {"name": TITLE, "description": notes},
        channel=True,
    )


# === Entry Point === #


if __name__ == "__main__":
    try:
        publish(policy.root())
    except (policy.ToolError, OSError, ValueError, KeyError, TypeError) as error:
        print(f"nightly: {error}", file=sys.stderr)
        raise SystemExit(1) from error
