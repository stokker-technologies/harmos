# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Follow A Nightly Revision From Freshness To Its Owned Result Report."""

# === Imports === #

# Standard Library Imports
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

# Third Party Imports
# Local Imports
import harmos_tools.ci.nightly_freshness
import harmos_tools.ci.nightly_report
from harmos_tools.ci import tasks
from harmos_tools.release import nightly, review

# Type Checking Imports


# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #


class NightlyRunTests(unittest.TestCase):
    def test_revision_is_built_once_and_receives_only_its_own_results(self) -> None:
        temporary_directory = tempfile.TemporaryDirectory()
        temporary = temporary_directory.name
        try:
            output = Path(temporary) / "output"
            environment = {
                "GITHUB_EVENT_NAME": "schedule",
                "GITHUB_REF": "refs/heads/dev",
                "GITHUB_REPOSITORY": "owner/repo",
                "GITHUB_RUN_ID": "7",
                "GITHUB_SHA": "a" * 40,
                "GITHUB_OUTPUT": str(output),
                "RUN_URL": "https://example.test/actions/runs/7",
            }
            with (
                patch.dict(os.environ, environment, clear=True),
                patch.object(harmos_tools.ci.nightly_freshness.subprocess, "run") as lookup,
                patch.object(review, "request") as request,
                patch.object(review, "pages", return_value=[]) as pages,
            ):
                # Plan The First Scheduled Build Without A Published Tag.
                lookup.return_value = SimpleNamespace(returncode=1, stdout="HTTP/2.0 404", stderr="")
                self.assertEqual(tasks.main(["ci", "nightly-freshness"]), 0)
                self.assertEqual(output.read_text().splitlines()[-1], "build=true")
                request.assert_not_called()

                # Skip The Revision Already Published And Build A Changed Revision.
                lookup.return_value = SimpleNamespace(returncode=0, stdout="", stderr="")
                for published, expected in (("a" * 40, False), ("b" * 40, True)):
                    request.return_value = {"object": {"sha": published}}
                    self.assertEqual(tasks.main(["ci", "nightly-freshness"]), 0)
                    self.assertEqual(output.read_text().splitlines()[-1], f"build={str(expected).lower()}")

                # Refuse Unavailable Or Malformed Provider Evidence.
                previous = output.read_bytes()
                for failure in ("HTTP 403", "HTTP 429", "HTTP 500", "connection refused"):
                    lookup.return_value = SimpleNamespace(returncode=1, stdout="", stderr=failure)
                    with self.assertRaises(RuntimeError):
                        tasks.main(["ci", "nightly-freshness"])
                    self.assertEqual(output.read_bytes(), previous)
                lookup.return_value = SimpleNamespace(returncode=0, stdout="", stderr="")
                request.side_effect = subprocess.CalledProcessError(1, "gh")
                with self.assertRaises(subprocess.CalledProcessError):
                    tasks.main(["ci", "nightly-freshness"])
                request.side_effect = None

                # Dispatch Manually And Let The Oldest Run Own The Revision.
                os.environ["GITHUB_EVENT_NAME"] = "workflow_dispatch"
                lookup.reset_mock()
                for status in ("in_progress", "queued"):
                    for identifier, expected in ((6, False), (7, True), (8, True)):
                        pages.side_effect = lambda endpoint, key, status=status, identifier=identifier: (
                            [{"id": identifier}] if f"status={status}" in endpoint else []
                        )
                        self.assertEqual(tasks.main(["ci", "nightly-freshness"]), 0)
                        self.assertEqual(output.read_text().splitlines()[-1], f"build={str(expected).lower()}")
                pages.side_effect = None
                pages.return_value = [{"id": 7}]
                self.assertEqual(tasks.main(["ci", "nightly-freshness"]), 0)
                self.assertEqual(output.read_text().splitlines()[-1], "build=true")
                lookup.assert_not_called()
                pages.side_effect = subprocess.CalledProcessError(1, "gh")
                with self.assertRaises(subprocess.CalledProcessError):
                    tasks.main(["ci", "nightly-freshness"])
                os.environ["GITHUB_REF"] = "refs/heads/feature"
                with self.assertRaises(ValueError):
                    tasks.main(["ci", "nightly-freshness"])

            # An Open Release Review Takes The Build: Dev Dispatches Nightly Onto It Unless Its Head Is Published.
            review_head = "c" * 40
            reviews = [{"head": {"ref": "release/v1.2.3", "sha": review_head}}]
            with (
                patch.dict(os.environ, environment, clear=True),
                patch.object(harmos_tools.ci.nightly_freshness.subprocess, "run") as run,
                patch.object(review, "request") as request,
                patch.object(review, "pages", side_effect=lambda endpoint, key: reviews if endpoint.startswith("pulls") else []),
            ):
                run.return_value = SimpleNamespace(returncode=0, stdout="", stderr="")
                for published, dispatched in (("b" * 40, True), (review_head, False)):
                    run.reset_mock()
                    request.return_value = {"object": {"sha": published}}
                    self.assertEqual(tasks.main(["ci", "nightly-freshness"]), 0)
                    self.assertEqual(output.read_text().splitlines()[-1], "build=false")
                    posts = [call.args[0] for call in run.call_args_list if "POST" in call.args[0]]
                    self.assertEqual(bool(posts), dispatched)
                    if dispatched:
                        self.assertIn("ref=release/v1.2.3", posts[0])
                os.environ.update(
                    {"GITHUB_REF": "refs/heads/release/v1.2.3", "GITHUB_SHA": review_head, "GITHUB_EVENT_NAME": "workflow_dispatch"}
                )
                self.assertEqual(tasks.main(["ci", "nightly-freshness"]), 0)
                self.assertEqual(output.read_text().splitlines()[-1], "build=true")

            # Publish Through The Same Channel-Aware Entry Point As Stable Releases.
            with patch.object(nightly, "publish") as publish:
                self.assertEqual(tasks.main(["release:publish", "--channel", "nightly"]), 0)
                publish.assert_called_once_with(Path.cwd())

            # Only A Successful Report Replacement Publishes A New Manifest.
            results = {"test": {"result": "failure"}}
            with (
                patch.dict(os.environ, {**environment, "NEEDS": json.dumps(results)}, clear=True),
                patch.object(nightly, "report") as report,
                patch.object(harmos_tools.ci.nightly_report.policy, "root", return_value=Path(temporary)),
            ):
                for published in (True, False):
                    report.return_value = published
                    self.assertEqual(tasks.main(["ci", "nightly-report"]), 0)
                    self.assertEqual(output.read_text().splitlines()[-1], f"published={str(published).lower()}")
                    report.assert_called_with(Path(temporary), results, environment["RUN_URL"])
        finally:
            temporary_directory.cleanup()

    def test_stable_release_reuses_the_newest_nightly_results_of_its_review(self) -> None:
        runs = {"head_sha=h": [{"id": 4}, {"id": 9}], "branch=release%2Fv1.2.3": [{"id": 3}]}
        artifacts = {4: [{"name": "results-bench_micro", "expired": False}], 9: [{"name": "results-x", "expired": True}], 3: []}

        def pages(endpoint: str, key: str) -> list[dict]:
            if key == "artifacts":
                return artifacts[int(endpoint.split("/")[2])]
            return next((value for query, value in runs.items() if query in endpoint), [])

        with patch.object(review, "pages", side_effect=pages):
            self.assertEqual(review.nightly_run("h", "release/v1.2.3"), "4")
            artifacts[4] = []
            artifacts[3] = [{"name": "results-bench_system", "expired": False}]
            self.assertEqual(review.nightly_run("h", "release/v1.2.3"), "3")
            artifacts[3] = []
            self.assertEqual(review.nightly_run("h", "release/v1.2.3"), "")


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
