# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Stage Both Release Channels From Clean Packages And Update Run-Owned Reports"""

# === Imports === #

# Standard Library Imports
import hashlib
import io
import json
import os
import shutil
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import harmos_tools.release.source

# Third Party Imports
# Local Imports
from harmos_tools.release import assets, audit, compliance, conformance, layout, nightly, policy, rehearse, reports, version

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #


class ReleaseLayout(unittest.TestCase):
    def test_clean_packages_publish_exact_channel_inventories_and_owned_reports(self) -> None:
        temporary_directory = tempfile.TemporaryDirectory()
        temporary = temporary_directory.name
        try:
            directory = Path(temporary)
            targets = {"linux-x86_64": "x86_64-unknown-linux-gnu", "windows-x86_64": "x86_64-pc-windows-msvc"}
            settings = {
                "product": "harmos",
                "provider": "github",
                "repository": "owner/repo",
                "targets": list(targets),
                "target_triples": targets,
            }
            proto = directory / "proto/harmos/plugin/v1"
            proto.mkdir(parents=True)
            (proto / "plugin.proto").write_text('syntax = "proto3";')
            (proto / "behaviour.md").write_text("Fixture Behaviour")
            for tree in ("model", "host"):
                source = directory / "proto/harmos" / tree / "v1"
                source.mkdir(parents=True)
                (source / "messages.proto").write_text('syntax = "proto3";')
            for target, abi in targets.items():
                packaged = directory / "target/package/release" / target
                host = packaged / "rust" / layout.conformance_name(directory, settings, target, "1.2.3")
                host.parent.mkdir(parents=True)
                host.write_bytes(b"reference host archive")
                for name in ("THIRD-PARTY-NOTICES", f"crates/{abi}/workspace.cdx.json", "python/any/sdk.cdx.json"):
                    output = packaged / "compliance" / name
                    output.parent.mkdir(parents=True, exist_ok=True)
                    if name.startswith("python/"):
                        policy.write_json(output, {"components": [{"name": "fixture", "version": "1.0"}]})
                        self.assertNotIn(b"\r", output.read_bytes())
                    else:
                        output.write_text("{}")
            for name in ("LICENSE", "NOTICE", ".github/SECURITY.md", audit.EXCEPTIONS, audit.RESULT):
                (directory / name).parent.mkdir(parents=True, exist_ok=True)
                (directory / name).write_text("{}")
            shared = directory / assets.ASSETS / "any"
            core = {layout.conformance_name(directory, settings, target, "1.2.3") for target in targets}
            core.update({"harmos-proto-1.2.3.zip", "harmos-compliance-1.2.3.zip", "benchmarks.json", "SHA256SUMS"})
            with (
                patch.object(harmos_tools.release.source, "release_tag", return_value="v1.2.3"),
                patch.object(version, "run"),
                patch.object(harmos_tools.release.source, "native", return_value="absent"),
            ):
                # Refuse A File At The Staging Root Before Creating The Clean Output Tree.
                release_root = directory / assets.ASSETS
                release_root.write_bytes(b"wrong shape")
                with self.assertRaises(policy.ToolError):
                    assets.stage(directory, settings, "v1.2.3", list(targets), "release")
                release_root.unlink()
                # Rehearse Both Channels On An Initially Absent Output Tree.
                for channel in ("stable", "nightly"):
                    rehearse.stage(directory, settings, profile="release", targets=list(targets), channel=channel)
                    uploads = layout.uploads(directory, staged=True)
                    self.assertEqual({item["name"] for item in uploads}, core)
                    assets.checksums(shared / "SHA256SUMS", {item["name"]: item for item in uploads})
                    archive = zipfile.ZipFile(shared / "harmos-proto-1.2.3.zip")
                    try:
                        self.assertEqual(
                            set(archive.namelist()),
                            {
                                "harmos/model/v1/messages.proto",
                                "harmos/host/v1/messages.proto",
                                "harmos/plugin/v1/plugin.proto",
                                "harmos/plugin/v1/behaviour.md",
                            },
                        )
                    finally:
                        archive.close()
                    archive = zipfile.ZipFile(shared / "harmos-compliance-1.2.3.zip")
                    try:
                        self.assertEqual(
                            set(archive.namelist()),
                            {
                                "README.md",
                                "licenses/LICENSE",
                                "licenses/NOTICE",
                                *(f"licenses/THIRD-PARTY-NOTICES-{abi}" for abi in targets.values()),
                                *(f"components/harmos-conformance-{abi}.cdx.json" for abi in targets.values()),
                                "components/harmos-python.cdx.json",
                                "security/SECURITY.md",
                                "security/audit.json",
                                "security/exceptions.toml",
                            },
                        )
                        self.assertIn("no test results were available", archive.read("README.md").decode())
                    finally:
                        archive.close()
                # A Release Without an Audit Result Is Never Staged.
                result = directory / audit.RESULT
                recorded = result.read_bytes()
                result.unlink()
                with self.assertRaisesRegex(policy.ToolError, "mise run audit"):
                    assets.stage(directory, settings, "v1.2.3", list(targets), "release")
                result.write_bytes(recorded)
                # A Real Dependency Difference Still Refuses Shared Compliance.
                inventory = directory / "target/package/release/windows-x86_64/compliance/python/any/sdk.cdx.json"
                original = inventory.read_bytes()
                policy.write_json(inventory, {"components": [{"name": "fixture", "version": "2.0"}]})
                with self.assertRaises(policy.ToolError):
                    assets.stage(directory, settings, "v1.2.3", list(targets), "release")
                inventory.write_bytes(original)
                # A File Occupying A Required Directory Fails Locally.
                shutil.rmtree(shared)
                shared.write_bytes(b"wrong shape")
                with self.assertRaises(policy.ToolError):
                    assets.stage(directory, settings, "v1.2.3", list(targets), "release")
                shared.unlink()
                report_root = directory / "target/nightly-reports"
                report_root.write_bytes(b"wrong shape")
                with self.assertRaises((policy.ToolError, NotADirectoryError)):
                    reports.collect(directory)
                report_root.unlink()
                assets.stage(directory, settings, "v1.2.3", list(targets), "release", channel="nightly")
            # Available Measurements And Failed Suites Update An Existing Publication.
            report_root = directory / "target/nightly-reports"
            coverage = report_root / "results-coverage-release-unix/rust/coverage.xml"
            coverage.parent.mkdir(parents=True)
            coverage.write_text('<coverage line-rate="0.75"/>')
            rows = [
                {"bench": "query", "case": "read", "metric": "time", "unit": "ns", "value": 120.0, "baseline": 100.0},
                {"bench": "query", "case": "first", "metric": "time", "unit": "ns", "value": 40.0},
            ]
            measurements = reports.measurements(rows, "micro", "a" * 40, 10)
            policy.write_json(report_root / "results-bench_micro/benchmarks-micro.json", measurements)
            junit = report_root / "results-test_rust_unit-release-windows/tests/release/windows-x86_64/unit-rust/junit.xml"
            junit.parent.mkdir(parents=True)
            junit.write_text(
                "<testsuite name='x'><testcase name='a'/><testcase name='b'><failure/></testcase><testcase name='c'><skipped/></testcase></testsuite>"
            )
            # The Coverage Lane Repeats the Same Tests, So It Is Not Counted.
            (coverage.parent.parent / "coverage/rust").mkdir(parents=True)
            shutil.copyfile(junit, coverage.parent.parent / "coverage/rust/junit.xml")
            original_notes = "| CI Run | [7](https://example.test/runs/7) |\n\n<!-- original-notes -->"
            current = {
                "id": 9,
                "body": original_notes,
                "tag_name": "nightly",
                "target_commitish": "a" * 40,
                "draft": False,
                "prerelease": True,
            }
            drafts = {}
            draft_assets = {}
            initial_manifest = (directory / assets.ASSETS / "upload.json").read_bytes()
            remote = {item["name"]: (directory / item["path"]).read_bytes() for item in layout.uploads(directory)}

            def pages(settings: dict, endpoint: str, **kwargs: object) -> list[dict]:
                if endpoint == "releases":
                    return []
                owner = endpoint.removesuffix("/assets")
                assets = remote if owner == f"releases/{current['id']}" else draft_assets[owner]
                return [
                    {
                        "id": endpoint.removesuffix("/assets") + "/" + name,
                        "name": name,
                        "size": len(data),
                        "state": "uploaded",
                        "digest": "sha256:" + hashlib.sha256(data).hexdigest(),
                    }
                    for name, data in assets.items()
                ]

            def request(settings: dict, endpoint: str, method: str = "GET", payload: dict | None = None, **kwargs: object) -> bytes | None:
                owner, name = endpoint.removeprefix("releases/assets/").rsplit("/", 1)
                assets = remote if owner == f"releases/{current['id']}" else draft_assets[owner]
                return assets[name]

            def document(settings: dict, endpoint: str, method: str = "GET", payload: dict | None = None, **kwargs: object) -> dict | None:
                payload = payload or {}
                if endpoint == "git/ref/tags/nightly":
                    return {"object": {"sha": "a" * 40}}
                if method == "POST":
                    identifier = 10 + len(drafts)
                    staged = {"id": identifier, **payload}
                    drafts[f"releases/{identifier}"] = staged
                    draft_assets[f"releases/{identifier}"] = {}
                    return dict(staged)
                if method == "PATCH" and payload.get("draft") is False:
                    staged = drafts[endpoint]
                    staged.update(payload)
                    current.update(staged)
                    remote.clear()
                    remote.update(draft_assets[endpoint])
                return dict(current)

            def upload(directory: Path, settings: dict, endpoint: str, item: dict) -> None:
                draft_assets[endpoint][item["name"]] = (directory / item["path"]).read_bytes()

            with (
                patch.dict(os.environ, {"GITHUB_RUN_ID": "7"}),
                patch.object(nightly.policy, "policy", return_value=settings),
                patch.object(nightly.registry, "pages", side_effect=pages),
                patch.object(nightly.registry, "request", side_effect=request),
                patch.object(nightly.registry, "document", side_effect=document),
                patch.object(nightly, "_upload", side_effect=upload),
                patch.object(nightly, "_github_source", return_value=("a" * 40, "7", "https://example.test/runs/7")),
                patch.object(harmos_tools.release.source, "revision", return_value="a" * 40),
                patch.object(harmos_tools.release.source, "release_tag", return_value="v1.2.3"),
                patch.object(nightly, "_workflows_moved", return_value=False),
            ):
                for _ in range(2):
                    nightly.report(
                        directory, {"test": {"result": "failure"}, "coverage": {"result": "success"}}, "https://example.test/runs/7"
                    )
                    self.assertEqual(current["body"].count("<!-- nightly-results -->"), 1)
                    self.assertTrue(current["body"].startswith(original_notes))
                    self.assertEqual(
                        json.loads(remote["benchmarks.json"]),
                        {
                            "schema": "benchmarks.v1",
                            "version": "1.2.3",
                            "benchmarks": sorted(measurements["benchmarks"], key=reports.identity),
                        },
                    )
                    archive = zipfile.ZipFile(io.BytesIO(remote["harmos-compliance-1.2.3.zip"]))
                    try:
                        self.assertEqual(archive.namelist().count(compliance.SUMMARY), 1)
                        summary = json.loads(archive.read(compliance.SUMMARY))
                        self.assertIn("licenses/NOTICE", archive.namelist())
                        self.assertNotIn("no test results", archive.read("README.md").decode())
                    finally:
                        archive.close()
                    self.assertEqual(
                        summary,
                        {
                            "suites": [
                                {
                                    "system": "windows-x86_64",
                                    "language": "rust",
                                    "layer": "unit",
                                    "tests": 3,
                                    "passed": 1,
                                    "failed": 1,
                                    "skipped": 1,
                                }
                            ],
                            "coverage": [{"language": "rust", "line_percent": 75.0}],
                        },
                    )
                    inventory = layout.uploads(directory, staged=True)
                    self.assertEqual({item["name"] for item in inventory}, core)
                    assets.checksums(shared / "SHA256SUMS", {item["name"]: item for item in inventory})
                # Verification Also Works After Reports Replace Their Initial Digests.
                (directory / assets.ASSETS / "upload.json").write_bytes(initial_manifest)
                with (
                    patch.object(nightly, "_github_source", return_value=("a" * 40, "7", "https://example.test/runs/7")),
                    patch.object(nightly, "_tag", return_value="a" * 40),
                    patch.object(conformance, "verify") as native,
                ):
                    nightly.verify(directory)
                    native.assert_called_once()
                    core_name = "harmos-proto-1.2.3.zip"
                    original = remote[core_name]
                    remote[core_name] = b"changed"
                    with self.assertRaises(policy.ToolError):
                        nightly.verify(directory)
                    remote[core_name] = original
                previous = dict(remote)
                with self.assertRaises(policy.ToolError):
                    nightly.report(directory, {}, "https://example.test/runs/8")
                self.assertEqual(remote, previous)
                current["body"] = "| CI Run | [8](https://example.test/runs/8) |"
                nightly.report(directory, {}, "https://example.test/runs/7")
                self.assertEqual(remote, previous)
        finally:
            temporary_directory.cleanup()


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
