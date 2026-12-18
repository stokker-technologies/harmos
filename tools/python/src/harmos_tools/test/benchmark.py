# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Run One Benchmark Tier And Publish Its Rows In The Shared Schema."""

# === Imports === #

# Standard Library Imports
import hashlib
import json
import math
import os
import platform
import sys
import time
import tomllib
from collections.abc import Sequence
from pathlib import Path

# Third Party Imports
# Local Imports
import harmos_tools.release.policy
import harmos_tools.test.evidence
import harmos_tools.test.execution

from ..build import paths
from . import archive, policy, report

# Type Checking Imports

# === Public Exports === #

# === Constants === #

CRITERION = report.BENCHMARKS / "criterion"
# Micro Benchmarks Count Instructions Under Callgrind, So A Pull Request Compares Exactly Against The `dev` Baseline.
GUNGRAUN = report.BENCHMARKS / "gungraun"
MALLOC_TUNABLES = "glibc.malloc.mxfast=0"
BASELINE = "dev"
# System Benchmarks Live In The Root Benchmark Crate; Every Other Bench Target Is A Micro Benchmark.
SYSTEM = Path("benches/Cargo.toml")

# === Types === #

# === Classes === #

# === Public Functions === #


def run(directory: Path, tier: str, refresh: bool, extra: Sequence[str]) -> int:
    """Measure One Tier; Micro Instruction Counts Fail Past The `dev` Baseline Limit, System Rows Are A Published Trend."""
    rules = policy.load(directory)
    harmos_tools.test.evidence.preflight(directory, tier, "rust", "bench")
    identity = {
        "platform": [sys.platform, platform.machine(), platform.platform(), platform.processor()],
        "runner": os.environ.get("RUNNER_NAME", os.environ.get("CI_RUNNER_ID", platform.node())),
        "profile": "bench",
        "codegen": _codegen(directory),
        "arguments": list(extra),
        "rustc": archive._toolchain(directory),
    }
    rows, status = rust(directory, tier, refresh, extra, identity)

    from ..release import reports

    revision = os.environ.get("GITHUB_SHA") or os.environ.get("CI_COMMIT_SHA") or archive.revision(directory) or "unknown"
    document = reports.measurements(rows, tier, revision, rules.bench_regression_percent)
    harmos_tools.release.policy.write_json(directory / report.BENCHMARKS / f"benchmarks-{tier}.json", document)
    if not rows:
        raise policy.TestError(
            f"no {tier} benchmark produced results; Rebuild the native benchmark artifacts with mise run build -- --artifact bench"
        )
    regressed = False
    for row in document["benchmarks"]:
        if row["baseline"] is None or row["threshold_percent"] is None:
            continue
        change = (row["value"] - row["baseline"]) / row["baseline"] * 100
        if math.isfinite(change) and change > row["threshold_percent"]:
            # A Refresh Records What dev Now Costs; Only A Comparison Against It Can Fail.
            regressed = not refresh
            print(f"benchmark regression: {row['bench']} {row['case']}: {change:.1f}% over {row['threshold_percent']}%")
    print(f"bench {tier}: {len(rows)} rows; see {report.BENCHMARKS}")
    return 0 if status == 0 and not regressed else 1


def rust(directory: Path, tier: str, refresh: bool, extra: Sequence[str], identity: dict) -> tuple[list[dict], int]:
    messages = paths.output(directory, "build", "bench") / "bench/compiler.json"
    if not messages.is_file():
        raise policy.TestError("missing benchmark compiler metadata; run mise run build -- --artifact bench first")
    archive.fixtures(directory, "bench", [messages.relative_to(directory).as_posix()])
    compatibility = baseline_identity(identity)
    rows: list[dict] = []
    status = 0
    for line in messages.read_text(encoding="utf-8").splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        target = message.get("target", {})
        name = target.get("name", "")
        if not (message.get("reason") == "compiler-artifact" and "bench" in target.get("kind", []) and message.get("executable")):
            continue
        manifest = Path(message["manifest_path"])
        if (manifest == SYSTEM) != (tier == "system"):
            continue
        owner = manifest.parent / name
        if manifest.is_absolute() or ".." in owner.parts:
            raise policy.TestError("benchmark owner escapes the repository; Rebuild the native benchmark artifacts")
        if tier == "micro":
            counted, code = _instructions(directory, message, name, owner, compatibility, refresh, extra)
            rows.extend(counted)
            status = status or code
            continue
        home = report.native_directory(directory, CRITERION / compatibility / owner)
        _refuse_links(home)
        output = home / "rows.jsonl"
        output.unlink(missing_ok=True)
        since = time.time()
        environment = dict(os.environ, CRITERION_HOME=str(home), BENCH_OUTPUT=str(output))
        environment.pop("STKR_TEST_REPORT_DIR", None)
        command = [str(directory / message["executable"]), "--bench"]
        code, peak = harmos_tools.test.execution.measured([*command, *extra], directory / manifest.parent, environment)
        status = status or code
        _refuse_links(home)
        for path in sorted(home.rglob("new/estimates.json")):
            if path.stat().st_mtime < since:
                continue
            benchmark = json.loads(path.with_name("benchmark.json").read_text(encoding="utf-8"))
            median = json.loads(path.read_text(encoding="utf-8"))["median"]
            rows.append(
                {
                    "bench": name,
                    "case": benchmark.get("full_id", path.parent.parent.name),
                    "metric": "time",
                    "unit": "ns",
                    "value": median["point_estimate"],
                    "low": median["confidence_interval"]["lower_bound"],
                    "high": median["confidence_interval"]["upper_bound"],
                }
            )
        if output.is_file():
            rows.extend({"bench": name, **json.loads(entry)} for entry in output.read_text(encoding="utf-8").splitlines() if entry)
        if peak is not None:
            rows.append({"bench": name, "case": "process", "metric": "resident_peak", "unit": "bytes", "value": peak})
    return rows, status


def baseline_identity(identity: dict) -> str:
    """Partition Baselines by Platform, Toolchain and Arguments, Independently of Runner Replacement."""
    compatible = {key: value for key, value in identity.items() if key not in {"runner", "platform"}}
    compatible["platform"] = identity.get("platform", [])[:2]
    return hashlib.sha256(json.dumps(compatible, sort_keys=True).encode()).hexdigest()


# === Private Functions === #


def _codegen(directory: Path) -> dict:
    """The Release And Bench Profiles The Benches Build With; Counts Under Other Codegen Settings Are Not Comparable."""
    profiles = tomllib.loads((directory / "Cargo.toml").read_text(encoding="utf-8")).get("profile", {})
    return {name: profiles.get(name, {}) for name in ("release", "bench")}


def _instructions(
    directory: Path, message: dict, name: str, owner: Path, compatibility: str, refresh: bool, extra: Sequence[str]
) -> tuple[list[dict], int]:
    """Count One Micro Target Under Callgrind; A Refresh Saves The `dev` Baseline, Otherwise Rows Compare Against It."""
    home = report.native_directory(directory, GUNGRAUN / compatibility / owner)
    _refuse_links(home)
    since = time.time()
    environment = dict(os.environ, GUNGRAUN_HOME=str(home))
    environment.pop("STKR_TEST_REPORT_DIR", None)
    command = [
        str(directory / message["executable"]),
        "--bench",
        "--save-summary=json",
        "--callgrind-args=--cache-sim=no",
        # glibc consolidates fastbins whenever a large request finds them non-empty, and what
        # the setup left in them varies run to run; without fastbins the counts repeat.
        f"--envs=GLIBC_TUNABLES={MALLOC_TUNABLES}",
        f"--save-baseline={BASELINE}" if refresh else f"--baseline={BASELINE}",
        *extra,
    ]
    code, _ = harmos_tools.test.execution.measured(command, directory / Path(message["manifest_path"]).parent, environment)
    _refuse_links(home)
    rows = []
    for path in sorted(home.rglob("summary.json")):
        if path.stat().st_mtime < since:
            continue
        summary = json.loads(path.read_text(encoding="utf-8"))
        counted = summary["profiles"][0]["data"]["total"]["metrics"]["Ir"]["values"]
        rows.append(
            {
                "bench": name,
                "case": "/".join(filter(None, (summary["group"], summary["function_name"], summary.get("id")))),
                "metric": "instructions",
                "unit": "count",
                "value": counted["new"],
                "baseline": counted.get("old"),
            }
        )
    return rows, code


def _refuse_links(home: Path) -> None:
    if any(path.is_symlink() or path.is_junction() for path in home.rglob("*")):
        raise policy.TestError("native benchmark files must not be linked; Rebuild the native benchmark artifacts")


# === Entry Point === #
