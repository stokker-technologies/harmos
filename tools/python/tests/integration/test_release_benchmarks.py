# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Publish Benchmark Rows In One Schema, Even When The Runner Fails"""

# === Imports === #

# Standard Library Imports
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

# Third Party Imports
# Local Imports
import harmos_tools.build.paths
import harmos_tools.test.archive
import harmos_tools.test.benchmark
import harmos_tools.test.evidence
import harmos_tools.test.execution
import harmos_tools.test.policy
from harmos_tools.release import reports

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# === Types === #

# === Classes === #


class BenchmarkRelease(unittest.TestCase):
    def test_tiers_select_bench_targets_by_owner_and_collect_system_rows(self) -> None:
        temporary_directory = tempfile.TemporaryDirectory()
        try:
            directory = Path(temporary_directory.name)
            messages = harmos_tools.build.paths.output(directory, "build", "bench") / "bench/compiler.json"
            messages.parent.mkdir(parents=True)
            messages.write_text(
                "\n".join(
                    json.dumps(
                        {
                            "reason": "compiler-artifact",
                            "target": {"kind": ["bench"], "name": name},
                            "manifest_path": manifest,
                            "executable": f"target/{name}",
                        }
                    )
                    for name, manifest in (("query", "crates/harmos-storage/Cargo.toml"), ("storage", "benches/Cargo.toml"))
                )
            )
            row = {
                "adapter": "memory",
                "case": "ingest.2m",
                "metric": "time",
                "unit": "s",
                "value": 1.5,
                "low": 1.4,
                "high": 1.7,
                "samples": 3,
            }

            def measured(command: list[str], cwd: Path, environment: dict[str, str]) -> tuple[int, int]:
                Path(environment["BENCH_OUTPUT"]).write_text(json.dumps(row) + "\n")
                return 0, 4096

            with (
                patch.object(harmos_tools.test.archive, "fixtures"),
                patch.object(harmos_tools.test.execution, "measured", side_effect=measured) as execute,
            ):
                rows, status = harmos_tools.test.benchmark.rust(directory, "system", False, [], {})
            self.assertEqual(status, 0)
            self.assertEqual(execute.call_count, 1)
            self.assertEqual(Path(execute.call_args.args[0][0]).name, "storage")
            self.assertNotIn("--baseline-lenient", execute.call_args.args[0])
            self.assertEqual(
                rows,
                [
                    {"bench": "storage", **row},
                    {"bench": "storage", "case": "process", "metric": "resident_peak", "unit": "bytes", "value": 4096},
                ],
            )
        finally:
            temporary_directory.cleanup()

    def test_release_inventory_keeps_one_sorted_schema_across_tiers(self) -> None:
        temporary_directory = tempfile.TemporaryDirectory()
        try:
            directory = Path(temporary_directory.name)
            micro = reports.measurements(
                [
                    {
                        "bench": "query",
                        "case": "payload_decode/columnar/40000",
                        "metric": "time",
                        "unit": "ns",
                        "value": 9.0,
                        "baseline": 8.0,
                    }
                ],
                "micro",
                "a" * 40,
                10,
            )
            system = reports.measurements(
                [{"bench": "storage", "case": "ingest.2m", "metric": "time", "unit": "s", "value": 1.5, "adapter": "memory"}],
                "system",
                "a" * 40,
                10,
            )
            for name, document in (("benchmarks-micro.json", micro), ("benchmarks-system.json", system)):
                path = directory / "target/nightly-reports" / name.removesuffix(".json") / name
                path.parent.mkdir(parents=True)
                path.write_text(json.dumps(document))
            shared = directory / "shared"
            shared.mkdir()
            reports.stage(directory, shared, "nightly")
            index = json.loads((shared / "benchmarks.json").read_text())
            self.assertEqual((index["schema"], index["version"]), ("benchmarks.v1", "nightly"))
            self.assertEqual([(row["tier"], row["bench"]) for row in index["benchmarks"]], [("micro", "query"), ("system", "storage")])
            self.assertEqual([row["threshold_percent"] for row in index["benchmarks"]], [10, None])
            self.assertEqual({row["platform"] for row in index["benchmarks"]}, {harmos_tools.build.paths.target()})
            duplicate = directory / "target/nightly-reports/again/benchmarks-system.json"
            duplicate.parent.mkdir(parents=True)
            duplicate.write_text(json.dumps(system))
            with self.assertRaises(reports.policy.ToolError):
                reports.collect(directory)
        finally:
            temporary_directory.cleanup()

    def test_baselines_survive_runner_replacement_but_not_platform_toolchain_or_codegen_changes(self) -> None:
        identity = {
            "platform": ["linux", "x86_64", "image-1", "cpu-1"],
            "runner": "one",
            "profile": "bench",
            "codegen": {"release": {}, "bench": {"codegen-units": 1}},
            "arguments": [],
            "rustc": "1",
        }
        same = harmos_tools.test.benchmark.baseline_identity(identity)
        replaced = {**identity, "platform": ["linux", "x86_64", "image-2", "cpu-2"], "runner": "two"}
        self.assertEqual(harmos_tools.test.benchmark.baseline_identity(replaced), same)
        for changed in ({"platform": ["windows", "x86_64"]}, {"rustc": "2"}, {"codegen": {"release": {}, "bench": {}}}):
            self.assertNotEqual(harmos_tools.test.benchmark.baseline_identity({**identity, **changed}), same)

    def test_native_measurements_survive_runner_failure_and_stay_finite(self) -> None:
        temporary_directory = tempfile.TemporaryDirectory()
        try:
            directory = Path(temporary_directory.name)
            rules = harmos_tools.test.policy.Policy(limits={}, deadlines={}, overrides=(), bench_regression_percent=10)
            rows = [{"bench": "query", "case": "read", "metric": "time", "unit": "ns", "value": 120.0, "baseline": 100.0}]
            with (
                patch.dict(os.environ, {"GITHUB_SHA": "a" * 40}),
                patch.object(harmos_tools.test.policy, "load", return_value=rules),
                patch.object(harmos_tools.test.evidence, "preflight"),
                patch.object(harmos_tools.test.archive, "_toolchain", return_value={}),
                patch.object(harmos_tools.test.benchmark, "_codegen", return_value={}),
                patch.object(harmos_tools.test.benchmark, "rust", return_value=(rows, 1)),
            ):
                self.assertEqual(harmos_tools.test.benchmark.run(directory, "micro", True, []), 1)
            document = json.loads((directory / "target/benchmarks/benchmarks-micro.json").read_text())
            self.assertEqual(document["schema"], "benchmarks.v1")
            self.assertEqual(document["benchmarks"][0]["baseline"], 100.0)
            self.assertEqual(document["benchmarks"][0]["revision"], "a" * 40)
            # A Bench Binary That Ran No Case Still Reports Its Process Memory, Which Is No Result.
            peak = [{"bench": "query", "case": "process", "metric": "resident_peak", "unit": "bytes", "value": 4096}]
            for produced in (peak, []):
                with self.assertRaises(harmos_tools.test.policy.TestError):
                    with (
                        patch.object(harmos_tools.test.policy, "load", return_value=rules),
                        patch.object(harmos_tools.test.evidence, "preflight"),
                        patch.object(harmos_tools.test.archive, "_toolchain", return_value={}),
                        patch.object(harmos_tools.test.benchmark, "_codegen", return_value={}),
                        patch.object(harmos_tools.test.benchmark, "rust", return_value=(produced, 0)),
                    ):
                        harmos_tools.test.benchmark.run(directory, "micro", False, [])
            self.assertEqual(json.loads((directory / "target/benchmarks/benchmarks-micro.json").read_text())["benchmarks"], [])
            # A Zero Baseline Has No Regression Percentage Instead of Dividing by Zero.
            zero = reports.measurements([{**rows[0], "baseline": 0.0}], "micro", "a" * 40, 10)["benchmarks"][0]
            self.assertIsNone(reports.regression(zero))
            for value, baseline in ((float("nan"), 1.0), (1.0, float("inf"))):
                with self.assertRaises(reports.policy.ToolError):
                    reports.measurements(
                        [{"bench": "query", "case": "x", "metric": "time", "unit": "ns", "value": value, "baseline": baseline}],
                        "micro",
                        "a" * 40,
                        10,
                    )
        finally:
            temporary_directory.cleanup()

    def test_micro_counts_instructions_and_only_a_comparison_fails_on_regression(self) -> None:
        temporary_directory = tempfile.TemporaryDirectory()
        try:
            directory = Path(temporary_directory.name)
            message = {"executable": "target/release/deps/merge", "manifest_path": "crates/harmos-query/Cargo.toml"}
            commands = []

            def measured(command: list[str], _cwd: Path, environment: dict) -> tuple[int, None]:
                commands.append(command)
                case = Path(environment["GUNGRAUN_HOME"]) / "merge/merge/time_merge.record_range"
                case.mkdir(parents=True)
                values = {"new": 1100, "old": 1000}
                summary = {"group": "merge", "function_name": "time_merge", "id": "record_range"}
                summary["profiles"] = [{"data": {"total": {"metrics": {"Ir": {"values": values}}}}}]
                (case / "summary.json").write_text(json.dumps(summary))
                return 0, None

            with patch.object(harmos_tools.test.execution, "measured", side_effect=measured):
                rows, code = harmos_tools.test.benchmark._instructions(
                    directory, message, "merge", Path("crates/harmos-query/merge"), "identity", False, []
                )
            self.assertEqual(code, 0)
            self.assertIn("--baseline=dev", commands[0])
            row = {"bench": "merge", "case": "merge/time_merge/record_range", "metric": "instructions", "unit": "count"}
            self.assertEqual(rows, [{**row, "value": 1100, "baseline": 1000}])
            rules = harmos_tools.test.policy.Policy(limits={}, deadlines={}, overrides=(), bench_regression_percent=2)
            for refresh, expected in ((False, 1), (True, 0)):
                with (
                    self.subTest(refresh=refresh),
                    patch.object(harmos_tools.test.policy, "load", return_value=rules),
                    patch.object(harmos_tools.test.evidence, "preflight"),
                    patch.object(harmos_tools.test.archive, "_toolchain", return_value={}),
                    patch.object(harmos_tools.test.benchmark, "_codegen", return_value={}),
                    patch.object(harmos_tools.test.benchmark, "rust", return_value=(rows, 0)),
                ):
                    self.assertEqual(harmos_tools.test.benchmark.run(directory, "micro", refresh, []), expected)
        finally:
            temporary_directory.cleanup()


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
