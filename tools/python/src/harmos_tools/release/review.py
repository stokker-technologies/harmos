# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Find A Green Review Of This Exact Tree And Restore Its Package Artifacts."""

# === Imports === #

# Standard Library Imports
import http.client
import io
import json
import os
import re
import subprocess
import tomllib
import urllib.parse
import urllib.request
import zipfile
from collections.abc import Callable
from datetime import UTC, datetime
from pathlib import Path
from typing import IO, Literal, overload

# Third Party Imports
# Local Imports
from ..process import spawn_flags
from . import policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #


OID = re.compile(r"[0-9a-f]{40}(?:[0-9a-f]{24})?")
REQUIRED = "Check / CI / Required"
VALIDATION = "CI / Validation"

# === Types === #

# === Classes === #


class ProviderRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(
        self, req: urllib.request.Request, fp: IO[bytes], code: int, msg: str, headers: http.client.HTTPMessage, newurl: str
    ) -> urllib.request.Request | None:
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        origin = urllib.parse.urlsplit(req.full_url)
        destination = urllib.parse.urlsplit(newurl)
        if destination.scheme != "https":
            raise ValueError("insecure artifact redirect; Configure the artifact provider to redirect over HTTPS")
        if redirected is not None and (origin.scheme, origin.netloc) != (destination.scheme, destination.netloc):
            redirected.remove_header("PRIVATE-TOKEN")
        return redirected


# === Public Functions === #


def command(*args: str) -> str:
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=120, creationflags=spawn_flags()).stdout.strip()


@overload
def request(endpoint: str, *, binary: Literal[True]) -> bytes: ...


@overload
def request(endpoint: str, *, collection: Literal[True]) -> list[dict]: ...


@overload
def request(endpoint: str, *, binary: Literal[False] = False, collection: Literal[False] = False) -> dict: ...


def request(endpoint: str, *, binary: bool = False, collection: bool = False) -> dict | list[dict] | bytes:
    if os.environ.get("GITHUB_ACTIONS"):
        data = command("gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{endpoint}").encode()
    else:
        token = os.environ["RELEASE_TOKEN"]
        if not token:
            raise ValueError("provider token unavailable; Configure the provider token for the validation evidence API")
        base = os.environ["CI_API_V4_URL"]
        project = urllib.parse.quote(os.environ["CI_PROJECT_ID"], safe="")
        native = urllib.request.Request(f"{base}/projects/{project}/{endpoint}", headers={"PRIVATE-TOKEN": token})
        response = urllib.request.build_opener(ProviderRedirect()).open(native, timeout=60)
        try:
            data = response.read()
        finally:
            response.close()
    if binary:
        return data
    document = json.loads(data)
    if collection:
        if not isinstance(document, list) or any(not isinstance(item, dict) for item in document):
            raise TypeError("provider collection must contain objects; Check the configured provider endpoint and its response schema")
        return document
    if not isinstance(document, dict):
        raise TypeError("provider response must be an object; Check the configured provider endpoint and its response schema")
    return document


def pages(endpoint: str, key: str | None = None) -> list[dict]:
    values = []
    for page in range(1, 101):
        separator = "&" if "?" in endpoint else "?"
        address = f"{endpoint}{separator}per_page=100&page={page}"
        response = request(address) if key is not None else request(address, collection=True)
        if key is not None and not isinstance(response, dict):
            raise TypeError("provider page must be an object; Check the configured provider endpoint and its pagination response schema")
        batch = response[key] if key is not None and isinstance(response, dict) else response
        if not isinstance(batch, list):
            raise TypeError("invalid provider page; Check the configured provider endpoint and its pagination response schema")
        values.extend(batch)
        if len(batch) < 100:
            return values
    raise ValueError("provider pagination limit; Narrow the provider evidence query to the intended release review")


def job_named(job: dict, name: str) -> bool:
    """Whether A Provider Job Or Check Carries This Name, Also Behind Reusable-Workflow Caller Prefixes."""
    title = job.get("name", "")
    return title == name or title.endswith(" / " + name)


def same_tree(head: object, tree: str) -> bool:
    if not isinstance(head, str) or OID.fullmatch(head) is None:
        return False
    command("git", "fetch", "--quiet", "--no-tags", "--no-write-fetch-head", "origin", head)
    return command("git", "rev-parse", "--verify", head + "^{tree}") == tree


def github_review_run(run: dict, review: dict) -> bool:
    if run.get("head_sha") != review["head"]["sha"]:
        return False
    associations = run.get("pull_requests")
    if associations:
        return any(pr.get("number") == review["number"] for pr in associations)
    # GitHub Can Drop The Association After The Merged Source Branch Is Deleted.
    repository = review["head"].get("repo", {}).get("id")
    return (
        associations == []
        and isinstance(repository, int)
        and repository > 0
        and run.get("event") == "pull_request"
        and run.get("head_branch") == review["head"]["ref"]
        and run.get("head_repository", {}).get("id") == repository
        and run.get("repository", {}).get("id") == review.get("base", {}).get("repo", {}).get("id")
        and isinstance(run.get("repository", {}).get("id"), int)
    )


def github_validation_run(runs: list[dict], jobs_for: Callable[[int], list[dict]]) -> tuple[dict, list[dict]]:
    for run in sorted(runs, key=lambda item: item["id"], reverse=True):
        if run.get("display_title") in ("CI / Closed Review", "CI / Draft Review"):
            continue
        if run.get("display_title") != VALIDATION or run.get("status") != "completed" or run.get("conclusion") != "success":
            raise ValueError("review run is not green validation")
        jobs = jobs_for(run["id"])
        gates = [job for job in jobs if job_named(job, REQUIRED)]
        if len(gates) != 1 or gates[0].get("conclusion") != "success":
            raise ValueError("review required gate is not green")
        if not jobs or any(job.get("conclusion") not in ("success", "skipped") for job in jobs):
            raise ValueError("review jobs are not green")
        return run, jobs
    raise ValueError("review has no validation run")


def github_merged_reviews(sha: str) -> list[dict]:
    return [
        review
        for review in pages(f"commits/{sha}/pulls")
        if review.get("merged_at") and review.get("merge_commit_sha") == sha and review.get("base", {}).get("ref") == "dev"
    ]


def github_release_mode() -> dict[str, str]:
    sha = command("git", "rev-parse", "HEAD")
    if sha != os.environ["GITHUB_SHA"]:
        raise ValueError(
            "release decision checkout differs from event revision; "
            "Inspect the review revision and restore its complete successful validation evidence"
        )
    event = os.environ["GITHUB_EVENT_NAME"]
    completion = (
        json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))["workflow_run"] if event == "workflow_run" else {}
    )
    # dev's Own Green Validation Refreshes The Standing Release Review; A Dispatch Refreshes It On Demand.
    refresh = event == "workflow_dispatch" or (
        completion.get("event") == "push"
        and completion.get("head_sha") == sha
        and completion.get("display_title") == VALIDATION
        and completion.get("conclusion") == "success"
    )
    fallback = {"mode": "prepare" if refresh else "skip", "sha": ""}
    stream = (policy.root() / "tools/project.toml").open("rb")
    try:
        version = tomllib.load(stream)["version"]["value"]
    finally:
        stream.close()
    tag = f"v{version}"
    if command("git", "ls-remote", "--tags", "origin", f"refs/tags/{tag}"):
        return fallback
    repository = os.environ["GITHUB_REPOSITORY"]
    head = urllib.parse.quote(f"{repository.split('/')[0]}:release/{tag}", safe="")
    reviews = [
        review
        for review in pages(f"pulls?state=closed&base=dev&head={head}")
        if review.get("merged_at")
        and review.get("base", {}).get("ref") == "dev"
        and review.get("head", {}).get("ref") == f"release/{tag}"
        and all(review.get(side, {}).get("repo", {}).get("full_name") == repository for side in ("base", "head"))
    ]
    if not reviews:
        return fallback
    review = max(reviews, key=lambda item: item["merged_at"])
    target = review.get("merge_commit_sha", "")
    if OID.fullmatch(target) is None:
        return fallback
    try:
        command("git", "merge-base", "--is-ancestor", target, sha)
    except subprocess.CalledProcessError:
        return fallback
    target_version = tomllib.loads(command("git", "show", f"{target}:tools/project.toml"))["version"]["value"]
    if target_version != version:
        return fallback
    if completion.get("event") == "pull_request":
        # The Closed Review Run On The Same Head Completes Too; Only The Validation Run Carries Evidence.
        runs = [completion]
    else:
        # A Dispatch Or dev's Validation After The Merge Looks Up The Review's Own Validation.
        runs = pages(f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={review['head']['sha']}", "workflow_runs")
    runs = [run for run in runs if validation(run, review)]
    if any(run.get("status") == "completed" and run.get("conclusion") == "success" for run in runs):
        return {"mode": "tag", "sha": target}
    if any(run.get("status") != "completed" for run in runs):
        # Its Completion Starts Release Again, So Preparing Now Would Open A Second Release Commit.
        print(f"{tag} review validation is still running; wait for it", flush=True)
        return {"mode": "skip", "sha": ""}
    # A Dispatch Prepares The Untagged Version Again From dev, Without Reverting The Unvalidated Release Commit.
    return fallback


def validation(run: dict, review: dict) -> bool:
    """Whether A CI Run Is This Review's Validation Run, Never Its Closed Or Draft Review Run."""
    return github_review_run(run, review) and run.get("event") == "pull_request" and run.get("display_title") == VALIDATION


def lookup(sha: str = "HEAD") -> dict:
    tree = command("git", "rev-parse", sha + "^{tree}")
    sha = command("git", "rev-parse", sha)
    if OID.fullmatch(tree) is None:
        raise ValueError("invalid checkout tree; Inspect the review revision and restore its complete successful validation evidence")
    github = bool(os.environ.get("GITHUB_ACTIONS"))
    if github:
        reviews = github_merged_reviews(sha)
    else:
        reviews = [
            review
            for review in pages(f"repository/commits/{sha}/merge_requests")
            if review.get("state") == "merged"
            and sha in (review.get("merge_commit_sha"), review.get("squash_commit_sha"))
            and review.get("target_branch") == "dev"
        ]
    if len(reviews) != 1:
        raise ValueError(
            "no unambiguous merged review; Inspect the review revision and restore its complete successful validation evidence"
        )
    review = reviews[0]
    head = review["head"]["sha"] if github else review["sha"]
    branch = review["head"]["ref"] if github else review["source_branch"]
    if not same_tree(head, tree):
        raise ValueError("review tree differs")
    profile = "release" if branch.startswith("release/v") and os.environ.get("REVIEW_RELEASE") == "true" else "dev"
    tag = os.environ.get("GITHUB_REF", "").startswith("refs/tags/") or bool(os.environ.get("CI_COMMIT_TAG"))
    if tag and profile != "release":
        raise ValueError(
            "tag requires release-profile evidence; Inspect the review revision and restore its complete successful validation evidence"
        )
    # Read Structured Input
    text = os.environ.get("REVIEW_PACKAGES", "[]")
    required = json.loads(text)
    preparation = os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" if github else os.environ.get("CI_PIPELINE_SOURCE") == "web"
    if tag or preparation:
        required += json.loads(os.environ.get("REVIEW_BUILDS", "[]"))
    if github:
        runs = pages(f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={head}", "workflow_runs")
        runs = [run for run in runs if github_review_run(run, review)]
        run, _ = github_validation_run(runs, lambda identifier: pages(f"actions/runs/{identifier}/jobs?filter=latest", "jobs"))
        artifacts = pages(f"actions/runs/{run['id']}/artifacts", "artifacts")
        for name in required:
            matches = [artifact for artifact in artifacts if artifact.get("name") == name.replace("PROFILE", profile)]
            if len(matches) != 1 or matches[0].get("expired") is not False:
                raise ValueError("review package unavailable")
    else:
        review = request(f"merge_requests/{review['iid']}")
        run = review["head_pipeline"]
        if run.get("sha") != head or run.get("status") != "success" or run.get("source") != "merge_request_event":
            raise ValueError("review pipeline is not green")
        jobs = pages(f"pipelines/{run['id']}/jobs?include_retried=false")
        if any(job.get("name") == "Check / CI / Impact" for job in jobs):
            bridges = [bridge for bridge in pages(f"pipelines/{run['id']}/bridges") if job_named(bridge, REQUIRED)]
            if len(bridges) != 1 or bridges[0].get("status") != "success":
                raise ValueError("review child gate is not green")
            child = bridges[0].get("downstream_pipeline")
            if (
                not isinstance(child, dict)
                or child.get("sha") != head
                or child.get("status") != "success"
                or not isinstance(child.get("id"), int)
            ):
                raise ValueError("review child pipeline is not green for this exact revision")
            run = child
            jobs = pages(f"pipelines/{run['id']}/jobs?include_retried=false")
        if not jobs or any(job.get("status") not in ("success", "skipped", "manual") for job in jobs):
            raise ValueError("review jobs are not green")
        for name in required:
            matches = [job for job in jobs if job.get("name") == name]
            if len(matches) != 1 or matches[0].get("status") != "success" or not matches[0].get("artifacts_file", {}).get("filename"):
                raise ValueError("review package unavailable")
            expiry = matches[0].get("artifacts_expire_at")
            if expiry and datetime.fromisoformat(expiry) <= datetime.now(UTC):
                raise ValueError("review package expired")
    if not isinstance(run["id"], int) or run["id"] <= 0:
        raise ValueError("invalid review run ID; Inspect the review revision and restore its complete successful validation evidence")
    protected = os.environ.get("GITHUB_REF_PROTECTED") == "true" or os.environ.get("CI_COMMIT_REF_PROTECTED") == "true"
    if tag and not protected:
        raise ValueError(
            "release tag must be protected; Inspect the review revision and restore its complete successful validation evidence"
        )
    version = branch.removeprefix("release/") if profile == "release" else f"dev.{run['id']}+{head[:8]}"
    if re.fullmatch(r"(?:v\d+\.\d+\.\d+|dev\.\d+\+[0-9a-f]{8})", version) is None:
        raise ValueError("invalid review version; Inspect the review revision and restore its complete successful validation evidence")
    return {
        "validated": "true",
        "nightly_run": nightly_run(head, branch) if github and profile == "release" else "",
        "review_run": str(run["id"]),
        "review_profile": profile,
        "review_sha": head,
        "review_version": version,
        "stable_release": str(bool(tag and protected)).lower(),
    }


def nightly_run(head: str, branch: str) -> str:
    """The Newest Finished Nightly With Results For The Review Head, Else For Its Branch; A Release Reuses Them."""
    for query in (f"head_sha={head}", f"branch={urllib.parse.quote(branch, safe='')}"):
        runs = pages(f"actions/workflows/nightly.yml/runs?{query}&status=completed", "workflow_runs")
        for run in sorted(runs, key=lambda run: int(run["id"]), reverse=True):
            artifacts = pages(f"actions/runs/{run['id']}/artifacts", "artifacts")
            if any(artifact.get("name", "").startswith("results-") and artifact.get("expired") is False for artifact in artifacts):
                return str(run["id"])
    return ""


def restore() -> None:
    if os.environ.get("validated") != "true":
        return
    run = os.environ["review_run"]
    if not run.isdecimal():
        raise ValueError("invalid review pipeline; Inspect the review revision and restore its complete successful validation evidence")
    jobs = pages(f"pipelines/{run}/jobs?include_retried=false")
    for name in json.loads(os.environ["REVIEW_PACKAGES"]) + json.loads(os.environ.get("REVIEW_BUILDS", "[]")):
        matches = [job for job in jobs if job.get("name") == name and job.get("status") == "success"]
        if len(matches) != 1:
            raise ValueError("review package producer unavailable")
        data = request(f"jobs/{matches[0]['id']}/artifacts", binary=True)
        archive = zipfile.ZipFile(io.BytesIO(data))
        try:
            for member in archive.infolist():
                path = Path(member.filename)
                parent = member.is_dir() and member.filename in ("target/", "target/package/")
                if (
                    path.is_absolute()
                    or ".." in path.parts
                    or "\\" in member.orig_filename
                    or (member.external_attr >> 16) & 0o170000 == 0o120000
                ):
                    raise ValueError(
                        "unsafe package archive path; Inspect the review revision and restore its complete successful validation evidence"
                    )
                if not parent and not member.filename.startswith(("target/package/", "target/ci/")):
                    raise ValueError(
                        "unexpected package archive path; "
                        "Inspect the review revision and restore its complete successful validation evidence"
                    )
            archive.extractall()
        finally:
            archive.close()
    print(f"Reusing packages from review pipeline {run}")


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    print("::group::Review / Release", flush=True)
    try:
        if os.environ.get("REVIEW_RESTORE") == "true":
            restore()
        else:
            result = {
                "validated": "false",
                "nightly_run": "",
                "review_run": "",
                "review_profile": "",
                "review_sha": "",
                "review_version": "",
                "stable_release": "false",
            }
            try:
                result = lookup()
            except Exception as error:
                if os.environ.get("REVIEW_REQUIRED") == "true":
                    raise ValueError(
                        "required release review evidence unavailable; "
                        "Inspect the review revision and restore its complete successful validation evidence"
                    ) from error
                # Never print provider responses, commands or credentials on lookup failure.
                print(f"Review evidence unavailable ({type(error).__name__}); running the full pipeline")
            if not os.environ.get("GITHUB_ACTIONS"):
                version = (
                    os.environ.get("CI_COMMIT_TAG")
                    or f"dev.{os.environ.get('CI_PIPELINE_ID', '')}+{os.environ.get('CI_COMMIT_SHORT_SHA', '')}"
                )
                result["DEPLOY_EXPECTED_VERSION"] = result.get("review_version") or version
            output = os.environ.get("GITHUB_OUTPUT", "target/ci/validated.env")
            Path(output).parent.mkdir(parents=True, exist_ok=True)
            stream = open(output, "a", encoding="utf-8", newline="\n")
            try:
                stream.write("".join(f"{key}={value}\n" for key, value in result.items()))
            finally:
                stream.close()
            print(f"validated={result['validated']} review_run={result['review_run']}")
    finally:
        print("::endgroup::", flush=True)
