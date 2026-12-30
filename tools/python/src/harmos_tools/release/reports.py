# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Collect Nightly Measurements And Test Results"""

# === Imports === #

# Standard Library Imports
import json
import math
from pathlib import Path
from xml.etree import ElementTree

# Third Party Imports
# Local Imports
from ..build import paths
from ..test import report
from . import policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #

SCHEMA = "benchmarks.v1"

# === Types === #

# === Classes === #

# === Public Functions === #


def measurements(rows: list[dict], tier: str, revision: str, threshold: float) -> dict:
    """Publish Native Rows In The Shared Schema; Only Micro Benchmarks Carry A Regression Limit."""
    benchmarks = []
    for row in rows:
        values = [row["value"], *(row[key] for key in ("low", "high", "baseline") if row.get(key) is not None)]
        if not all(isinstance(value, (int, float)) and math.isfinite(value) for value in values):
            raise policy.ToolError(
                f"non-finite benchmark measurement: {row['bench']} {row['case']} {row['metric']}; "
                "Regenerate native reports with unique identities and finite measurements"
            )
        benchmarks.append(
            {
                "tier": tier,
                "platform": paths.target(),
                "bench": row["bench"],
                "case": row["case"],
                "metric": row["metric"],
                "unit": row["unit"],
                "adapter": row.get("adapter"),
                "value": row["value"],
                "low": row.get("low"),
                "high": row.get("high"),
                "samples": row.get("samples"),
                "baseline": row.get("baseline"),
                "revision": revision,
                "threshold_percent": threshold if tier == "micro" else None,
            }
        )
    return {"schema": SCHEMA, "benchmarks": benchmarks}


def regression(row: dict) -> float | None:
    """The Percentage a Row Costs Over Its Baseline; None Without a Positive Baseline or a Regression Limit."""
    baseline = row["baseline"]
    if baseline is None or baseline <= 0 or row["threshold_percent"] is None:
        return None
    return (row["value"] - baseline) / baseline * 100


def identity(row: dict) -> tuple[str, str, str, str, str, str]:
    """The Stable Key Of One Published Row Across Runs, Channels And Repositories."""
    return row["tier"], row["platform"], row["bench"], row["case"], row["metric"], row["unit"]


def collect(directory: Path) -> tuple[dict, list[Path]]:
    """Collect This Run's Downloaded Reports Without Requiring Successful Jobs."""
    source = directory / "target/nightly-reports"
    if source.is_symlink() or source.exists() and not source.is_dir():
        raise policy.ToolError(
            "nightly reports require a regular directory; Regenerate native reports with unique identities and finite measurements"
        )
    benchmarks = []
    coverage = []
    errors = []
    files = sorted(path for path in source.rglob("*") if path.is_file())
    for path in files:
        if path.is_symlink():
            raise policy.ToolError(
                "nightly reports must not contain linked files; Regenerate native reports with unique identities and finite measurements"
            )
        try:
            if path.name.startswith("benchmarks-") and path.suffix == ".json":
                benchmarks.extend(json.loads(path.read_text(encoding="utf-8"))["benchmarks"])
            if path.name == "coverage.xml":
                root = ElementTree.fromstring(path.read_bytes())
                parts = path.relative_to(source).parts
                language = next((part for part in parts if part in {"rust", "python", "typescript"}), "unknown")
                coverage.append(
                    {
                        "language": language,
                        "line_percent": float(root.attrib["line-rate"]) * 100,
                        "report": path.relative_to(source).as_posix(),
                    }
                )
        except (ValueError, KeyError, ElementTree.ParseError) as error:
            errors.append({"report": path.relative_to(source).as_posix(), "error": str(error)})
    identities = [identity(row) for row in benchmarks]
    if len(identities) != len(set(identities)):
        raise policy.ToolError(
            "duplicate benchmark identity in nightly reports; Regenerate native reports with unique identities and finite measurements"
        )
    return {"coverage": coverage, "benchmarks": benchmarks, "errors": errors}, files


def summary(directory: Path) -> dict | None:
    """Count the Tests of This Run's Reports by System and Layer; None Without Any Report."""
    collected, files = collect(directory)
    suites = []
    for path in files:
        # The Coverage Lane Runs the Same Tests Again.
        if path.name != "junit.xml" or "coverage" in path.parts:
            continue
        layer, _, language = path.parent.name.rpartition("-")
        outcomes = [case.outcome for case in report.cases(path.read_text(encoding="utf-8"), layer, language, "")]
        counts = {outcome: outcomes.count(outcome) for outcome in ("passed", "failed", "skipped")}
        suites.append({"system": path.parent.parent.name, "language": language, "layer": layer, "tests": len(outcomes), **counts})
    if not suites:
        return None
    suites.sort(key=lambda row: (row["system"], row["language"], row["layer"]))
    coverage = [{"language": row["language"], "line_percent": round(row["line_percent"], 2)} for row in collected["coverage"]]
    return {"suites": suites, "coverage": coverage}


def stage(directory: Path, shared: Path, version: str) -> Path:
    """Publish Available Measurements In The Release Inventory; Raw Reports Stay in the Pipeline."""
    collected, _ = collect(directory)
    index = shared / "benchmarks.json"
    policy.write_json(index, {"schema": SCHEMA, "version": version, "benchmarks": sorted(collected["benchmarks"], key=identity)})
    return index


def table(summary: dict, results: dict, url: str) -> str:
    """A Compact Report Of Available Measurements And Every Suite Outcome."""
    lines = ["| Result | Measurement |", "|---|---|"]
    for row in summary["coverage"]:
        lines.append(f"| Coverage / {row['language']} | {row['line_percent']:.2f}% |")
    if not summary["coverage"]:
        lines.append("| Coverage | Unavailable; see suite results |")
    for row in summary["benchmarks"]:
        change = regression(row)
        if change is not None and change > row["threshold_percent"]:
            name = " / ".join(row[key] for key in ("bench", "case", "metric")).replace("|", "\\|").replace("\n", " ")
            lines.append(f"| Benchmark / {name} | +{change:.1f}% (limit {row['threshold_percent']:g}%) |")
    for row in summary.get("errors", []):
        name = row["report"].replace("|", "\\|")
        lines.append(f"| Report / {name} | Incomplete; see suite results |")
    for name, job in sorted(results.items()):
        lines.append(f"| Suite / {name} | {job['result']} |")
    lines.append(f"| Run | [Workflow Results]({url}) |")
    return "\n".join(lines)


# === Private Functions === #

# === Entry Point === #
