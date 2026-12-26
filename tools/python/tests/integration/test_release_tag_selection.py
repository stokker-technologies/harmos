# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Release Tag Selection."""

# === Imports === #

# Standard Library Imports
import contextlib
import io
import json
import os
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch

# Third Party Imports
# Local Imports
import harmos_tools.release.open_review
import harmos_tools.release.policy
import harmos_tools.release.registry
import harmos_tools.release.source
import harmos_tools.release.tag
from harmos_tools.release import policy, prepare, review

# Type Checking Imports


# === Public Exports === #

# === Constants === #

ROOT = Path(__file__).resolve().parents[4]

OLD = "b" * 40

NEW = "a" * 40

LATER = "c" * 40


# === Types === #

# === Classes === #


class ReleaseTagTests(unittest.TestCase):
    def setUp(self) -> None:
        self.action = vars(review)
        self.project = (ROOT / "tools/project.toml").read_text(encoding="utf-8")
        self.tag = "v" + tomllib.loads(self.project)["version"]["value"]
        self.review: dict = {
            "number": 211,
            "merged": True,
            "merged_at": "2026-11-10T00:00:00Z",
            "merge_commit_sha": NEW,
            "head": {"sha": OLD, "ref": "release/" + self.tag, "repo": {"full_name": "owner/product"}},
            "base": {"ref": "dev", "repo": {"full_name": "owner/product"}},
        }
        self.environment = {
            "GITHUB_EVENT_NAME": "workflow_run",
            "GITHUB_REF": "refs/heads/dev",
            "GITHUB_SHA": LATER,
            "GITHUB_REPOSITORY": "owner/product",
            "GITHUB_WORKFLOW_REF": "owner/product/.github/workflows/release.yml@refs/heads/dev",
        }

    def command(self, *args: str) -> str:
        if args == ("git", "rev-parse", "HEAD"):
            return LATER
        if args == ("git", "ls-remote", "--tags", "origin", "refs/tags/" + self.tag):
            return ""
        if args == ("git", "merge-base", "--is-ancestor", NEW, LATER):
            return ""
        if args == ("git", "show", f"{NEW}:tools/project.toml"):
            return self.project
        raise AssertionError(args)

    def mode(self, event: str, completion: dict | None = None, runs: tuple[dict, ...] = (), reviews: tuple[dict, ...] = ()) -> dict:
        def pages(endpoint: str, key: str | None = None) -> list[dict]:
            return list(runs) if endpoint.startswith("actions/") else list(reviews or (self.review,))

        temporary_directory = tempfile.TemporaryDirectory()
        try:
            path = Path(temporary_directory.name) / "event.json"
            path.write_text(json.dumps({"workflow_run": completion or {}}), encoding="utf-8")
            with (
                patch.dict(os.environ, {**self.environment, "GITHUB_EVENT_NAME": event, "GITHUB_EVENT_PATH": str(path)}),
                patch.dict(self.action["github_release_mode"].__globals__, command=self.command, pages=pages),
            ):
                return self.action["github_release_mode"]()
        finally:
            temporary_directory.cleanup()

    def test_only_the_review_validation_run_tags_its_target(self) -> None:
        validation = {
            "head_sha": OLD,
            "event": "pull_request",
            "display_title": "CI / Validation",
            "status": "completed",
            "conclusion": "success",
            "pull_requests": [{"number": 211}],
        }
        older = {**self.review, "merged_at": "2026-11-09T00:00:00Z", "merge_commit_sha": OLD}
        tagged = {"mode": "tag", "sha": NEW}
        self.assertEqual(self.mode("workflow_run", validation, reviews=(self.review, older)), tagged)
        self.assertEqual(self.mode("workflow_dispatch", runs=(validation,)), tagged)
        unrelated = (
            {"display_title": "CI / Closed Review"},
            {"head_sha": LATER},
            {"event": "push"},
            {"conclusion": "failure"},
            {"pull_requests": [{"number": 212}]},
        )
        for mutation in unrelated:
            with self.subTest(mutation=mutation):
                self.assertEqual(self.mode("workflow_run", {**validation, **mutation}), {"mode": "skip", "sha": ""})
                # A Dispatch Prepares The Untagged Version Again Instead Of Tagging Unvalidated Evidence.
                self.assertEqual(self.mode("workflow_dispatch", runs=({**validation, **mutation},)), {"mode": "prepare", "sha": ""})
        self.assertEqual(self.mode("workflow_dispatch"), {"mode": "prepare", "sha": ""})
        failed = {**validation, "conclusion": "failure"}
        for pending in ({"status": "queued", "conclusion": None}, {"status": "in_progress", "conclusion": None}):
            running = {**validation, **pending}
            with self.subTest(pending=pending), contextlib.redirect_stdout(io.StringIO()) as printed:
                # A Running Validation Restarts Release On Completion; A Dispatch Neither Tags Nor Prepares Again.
                self.assertEqual(self.mode("workflow_dispatch", runs=(failed, running)), {"mode": "skip", "sha": ""})
                self.assertEqual(printed.getvalue(), f"{self.tag} review validation is still running; wait for it\n")
                self.assertEqual(self.mode("workflow_dispatch", runs=(validation, running)), tagged)

    def test_dev_validation_refreshes_the_standing_review_or_tags_its_merge(self) -> None:
        validation = {
            "head_sha": OLD,
            "event": "pull_request",
            "display_title": "CI / Validation",
            "status": "completed",
            "conclusion": "success",
            "pull_requests": [{"number": 211}],
        }
        dev = {"head_sha": LATER, "event": "push", "display_title": "CI / Validation", "status": "completed", "conclusion": "success"}
        # A Manually Merged Release Review Validated Before Its Merge, So dev's Validation Tags It.
        self.assertEqual(self.mode("workflow_run", dev, runs=(validation,)), {"mode": "tag", "sha": NEW})
        # Without A Merged Release Review, dev's Own Green Validation Refreshes The Standing Review.
        self.assertEqual(self.mode("workflow_run", dev, reviews=({**self.review, "merged_at": None},)), {"mode": "prepare", "sha": ""})
        for mutation in ({"head_sha": NEW}, {"conclusion": "failure"}, {"display_title": "CI / Closed Review"}):
            with self.subTest(mutation=mutation):
                self.assertEqual(
                    self.mode("workflow_run", {**dev, **mutation}, reviews=({**self.review, "merged_at": None},)),
                    {"mode": "skip", "sha": ""},
                )

    def test_untagged_version_is_prepared_again_until_nothing_warrants_one(self) -> None:
        with patch.object(prepare.policy, "execute", return_value="") as execute:
            self.assertEqual(prepare.planned_version(ROOT, "1.2.3"), "1.2.3")
        execute.assert_called_once_with(ROOT, ["git", "tag", "--list", "v1.2.3"], capture=True)
        # A Released Version Without A Warranting Commit Is The One Refusal The Preflight Skips.
        with patch.object(prepare.policy, "execute", side_effect=["v1.2.3", "v1.2.3", ""]), self.assertRaises(prepare.Unwarranted):
            prepare.planned_version(ROOT, "1.2.3")

    def test_dispatch_without_prepared_release_prepares(self) -> None:
        with (
            patch.dict(os.environ, {**self.environment, "GITHUB_EVENT_NAME": "workflow_dispatch"}),
            patch.dict(self.action["github_release_mode"].__globals__, command=self.command, pages=lambda *args: []),
        ):
            self.assertEqual(self.action["github_release_mode"](), {"mode": "prepare", "sha": ""})
            with patch.dict(self.action["github_release_mode"].__globals__, command=lambda *args: LATER):
                self.assertEqual(self.action["github_release_mode"](), {"mode": "prepare", "sha": ""})

    def test_prepared_release_events_require_exact_merged_review(self) -> None:
        settings = {"provider": "github", "repository": "owner/product"}
        for event in ("workflow_run", "workflow_dispatch"):
            for event_sha in (NEW, LATER):
                with (
                    self.subTest(event=event, event_sha=event_sha),
                    patch.dict(os.environ, {**self.environment, "GITHUB_EVENT_NAME": event, "GITHUB_SHA": event_sha}),
                    patch.object(harmos_tools.release.policy, "execute", return_value="") as execute,
                    patch.object(harmos_tools.release.registry, "pages", return_value=[self.review]),
                    patch.object(harmos_tools.release.registry, "document", return_value=self.review),
                    patch.object(harmos_tools.release.source, "release_tag", return_value=self.tag),
                ):
                    self.assertEqual(harmos_tools.release.tag.resolve_event(ROOT, settings, NEW), self.review)
                    if event_sha == NEW:
                        execute.assert_not_called()
                    else:
                        execute.assert_called_once_with(ROOT, ["git", "merge-base", "--is-ancestor", NEW, LATER])
                        with (
                            patch.object(harmos_tools.release.policy, "execute", side_effect=policy.ToolError("not an ancestor")),
                            self.assertRaises(policy.ToolError),
                        ):
                            harmos_tools.release.tag.resolve_event(ROOT, settings, NEW)
                    for mutation in (
                        {"merge_commit_sha": LATER},
                        {"merged_at": None},
                        {"merged": False},
                        {"head": {**self.review["head"], "ref": "feature/ordinary"}},
                        {"base": {**self.review["base"], "ref": "main"}},
                        {"head": {**self.review["head"], "repo": {"full_name": "fork/product"}}},
                    ):
                        with (
                            self.subTest(mutation=mutation),
                            patch.object(harmos_tools.release.registry, "pages", return_value=[{**self.review, **mutation}]),
                            patch.object(harmos_tools.release.registry, "document", return_value={**self.review, **mutation}),
                            self.assertRaises(policy.ToolError),
                        ):
                            harmos_tools.release.tag.resolve_event(ROOT, settings, NEW)
                    for invalid in (
                        {"GITHUB_EVENT_NAME": "push"},
                        {"GITHUB_REF": "refs/heads/feature"},
                        {"GITHUB_WORKFLOW_REF": "owner/product/.github/workflows/ci.yml@refs/heads/dev"},
                    ):
                        with patch.dict(os.environ, invalid), self.assertRaises(policy.ToolError):
                            harmos_tools.release.tag.resolve_event(ROOT, settings, NEW)


class ReleaseReviewRefreshTests(unittest.TestCase):
    def refresh(self, reviews: list[dict]) -> tuple[list, MagicMock]:
        module = harmos_tools.release.open_review
        registry = harmos_tools.release.registry
        calls: list = []
        temporary_directory = tempfile.TemporaryDirectory()
        self.addCleanup(temporary_directory.cleanup)
        target = Path(temporary_directory.name) / "target/release-notes.md"
        with (
            patch.dict(os.environ, {"GITHUB_ACTIONS": "true", "RELEASE_TOKEN": "token"}),
            patch.object(module.harmos_tools.release.source, "release_tag", return_value="v1.2.4"),
            patch.object(module.version, "run"),
            patch.object(module.policy, "execute"),
            patch.object(module.policy, "inside", return_value=target),
            patch.object(module, "commit", side_effect=lambda *args: calls.append(("commit", args[2]))),
            patch.object(module, "notes", return_value="notes"),
            patch.object(registry, "open_releases", return_value=reviews),
            patch.object(registry, "close_review", side_effect=lambda settings, review: calls.append(("close", review["number"]))),
            patch.object(registry, "delete_branch", side_effect=lambda settings, branch: calls.append(("delete", branch))),
            patch.object(registry, "update_review", side_effect=lambda settings, review, *args: calls.append(("update", review["number"]))),
            patch.object(module.subprocess, "run") as create,
        ):
            create.return_value.returncode = 0
            module.run(ROOT, {"provider": "github", "repository": "owner/product"})
        return calls, create

    def test_standing_review_is_refreshed_in_place_and_never_merged_automatically(self) -> None:
        calls, create = self.refresh([{"number": 7, "head": {"ref": "release/v1.2.4"}}])
        self.assertEqual(calls, [("commit", "release/v1.2.4"), ("update", 7)])
        create.assert_not_called()

    def test_refreshing_reopens_the_review_github_closed_when_its_branch_restarted(self) -> None:
        registry = harmos_tools.release.registry
        with patch.object(registry, "document") as document:
            registry.update_review({"provider": "github"}, {"number": 7}, "chore(release): prepare v1.2.4", "notes")
        document.assert_called_once_with(
            {"provider": "github"},
            "pulls/7",
            "PATCH",
            {"title": "chore(release): prepare v1.2.4", "body": "notes", "state": "open"},
        )

    def test_a_newer_version_supersedes_the_standing_review(self) -> None:
        calls, create = self.refresh([{"number": 6, "head": {"ref": "release/v1.2.3"}}])
        self.assertEqual(calls, [("close", 6), ("delete", "release/v1.2.3"), ("commit", "release/v1.2.4")])
        self.assertEqual(create.call_args.args[0][:3], ["gh", "pr", "create"])


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
