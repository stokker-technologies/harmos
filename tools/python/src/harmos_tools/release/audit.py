# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Check Every Locked Dependency Against the Known Vulnerabilities of osv.dev."""

# === Imports === #

# Standard Library Imports
import argparse
import json
import subprocess
import sys
import tomllib
from datetime import UTC, date, datetime
from pathlib import Path

# Third Party Imports
# Local Imports
from ..process import spawn_flags
from . import policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #

RESULT = "target/audit/audit.json"
EXCEPTIONS = "tools/config/audit-exceptions.toml"
LOCKFILES = ("*Cargo.lock", "*uv.lock", "*pnpm-lock.yaml", "*packages.lock.json")
# RustSec Marks These Records as Information About a Package, Not as a Vulnerability in It.
NOTICES = frozenset({"unmaintained", "notice"})
# osv-scanner Exits With 1 When It Finds a Vulnerability.
COMPLETED = (0, 1)

# === Types === #

# === Classes === #

# === Public Functions === #


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", action="store_true", help="Write the Result Without Failing on a Vulnerability")
    options = parser.parse_args(arguments)
    try:
        run(policy.root(), record=options.record)
    except (policy.ToolError, OSError, ValueError, KeyError, TypeError) as error:
        print(f"audit: {error}", file=sys.stderr)
        return 1
    return 0


def run(directory: Path, *, record: bool = False, today: date | None = None) -> dict:
    """Write the Audit Result, Then Refuse Vulnerabilities Without a Current Exception."""
    accepted = exceptions(directory)
    lockfiles = policy.execute(directory, ["git", "ls-files", "--", *LOCKFILES], capture=True).split()
    report = _scan(directory, lockfiles)
    result = evaluate(directory, report, lockfiles, accepted, today or datetime.now(UTC).date())
    policy.write_json(directory / RESULT, result)
    for item in result["notices"]:
        print(f"Notice: {_line(item)}")
    for item in result["vulnerabilities"]:
        print(f"{'Accepted' if item['exception'] else 'Vulnerable'}: {_line(item)}")
    refused = [item for item in result["vulnerabilities"] if item["exception"] is None]
    if refused and not record:
        raise policy.ToolError(
            f"{len(refused)} known vulnerabilities have no current exception: {', '.join(item['id'] for item in refused)}; "
            f"Update the dependency, or ask the owner to accept it in {EXCEPTIONS}"
        )
    print(f"Audited {len(lockfiles)} Lock Files: {len(result['vulnerabilities'])} Vulnerabilities, {len(result['notices'])} Notices")
    return result


def exceptions(directory: Path) -> list[dict]:
    """Read the Accepted Vulnerabilities, Each With a Reason, an Owner and an End Date."""
    document = tomllib.loads((directory / EXCEPTIONS).read_text(encoding="utf-8"))
    entries = document.pop("exception", [])
    if document:
        raise policy.ToolError(f"{EXCEPTIONS} holds only [[exception]] tables; Remove {', '.join(sorted(document))}")
    for entry in entries:
        missing = [
            field for field in ("id", "package", "version", "reason", "owner") if not isinstance(entry.get(field), str) or not entry[field]
        ]
        if type(entry.get("expires")) is not date:
            missing.append("expires")
        if missing:
            raise policy.ToolError(f"{EXCEPTIONS}: {entry.get('id', 'an exception')} needs {', '.join(missing)}")
    return entries


def evaluate(directory: Path, report: dict, lockfiles: list[str], accepted: list[dict], today: date) -> dict:
    """Name Each Finding Once With Every Lock File That Holds It, and Match It Against the Exceptions."""
    scanned = set()
    findings: dict[tuple[str, str, str], dict] = {}
    for source in report["results"]:
        lockfile = Path(source["source"]["path"]).resolve().relative_to(directory.resolve()).as_posix()
        scanned.add(lockfile)
        for entry in source["packages"]:
            package = entry["package"]
            records = {record["id"]: record for record in entry.get("vulnerabilities", [])}
            for group in entry.get("groups", []):
                found = _finding(package, group, [records[identifier] for identifier in group["ids"]])
                finding = findings.setdefault((found["id"], found["package"], found["version"]), found)
                finding["lockfiles"].append(lockfile)
    if scanned != set(lockfiles):
        raise policy.ToolError(f"the audit skipped {', '.join(sorted(set(lockfiles) - scanned))}; Inspect the osv-scanner output")
    result = {
        "date": datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "source": "https://osv.dev",
        "lockfiles": lockfiles,
        "vulnerabilities": [],
        "notices": [],
    }
    for _, finding in sorted(findings.items()):
        if finding.pop("notice"):
            result["notices"].append(finding)
        else:
            result["vulnerabilities"].append({**finding, "exception": _exception(finding, accepted, today)})
    return result


# === Private Functions === #


def _scan(directory: Path, lockfiles: list[str]) -> dict:
    command = ["osv-scanner", "scan", "source", "--all-packages", "--format", "json"]
    for lockfile in lockfiles:
        command += ["--lockfile", str(directory / lockfile)]
    result = subprocess.run(
        command, check=False, cwd=directory, capture_output=True, text=True, encoding="utf-8", timeout=600, creationflags=spawn_flags()
    )
    if result.returncode not in COMPLETED:
        raise policy.ToolError(f"osv-scanner failed with exit code {result.returncode}: {result.stderr.strip()}")
    return json.loads(result.stdout)


def _finding(package: dict, group: dict, records: list[dict]) -> dict:
    kinds = {
        (affected.get("database_specific") or {}).get("informational") for record in records for affected in record.get("affected", [])
    }
    fixed = {
        event["fixed"]
        for record in records
        for affected in record.get("affected", [])
        for versions in affected.get("ranges", [])
        for event in versions["events"]
        if versions.get("type") != "GIT" and "fixed" in event
    }
    identifier = records[0]["id"]
    return {
        "id": identifier,
        "aliases": sorted({*group["ids"], *(group.get("aliases") or [])} - {identifier}),
        "package": package["name"],
        "version": package["version"],
        "ecosystem": package["ecosystem"],
        "summary": records[0].get("summary") or "No summary published",
        "url": f"https://osv.dev/vulnerability/{identifier}",
        "fixed": sorted(fixed),
        "lockfiles": [],
        "notice": bool(kinds & NOTICES),
    }


def _exception(finding: dict, accepted: list[dict], today: date) -> dict | None:
    """An Exception Covers One Vulnerability in One Exact Version, Until Its End Date."""
    for entry in accepted:
        named = entry["id"] in {finding["id"], *finding["aliases"]}
        if named and (entry["package"], entry["version"]) == (finding["package"], finding["version"]) and entry["expires"] > today:
            return {"reason": entry["reason"], "owner": entry["owner"], "expires": entry["expires"].isoformat()}
    return None


def _line(finding: dict) -> str:
    fixed = f", fixed in {', '.join(finding['fixed'])}" if finding["fixed"] else ""
    return f"{finding['id']} {finding['package']} {finding['version']}: {finding['summary']}{fixed} ({', '.join(finding['lockfiles'])})"


# === Entry Point === #

if __name__ == "__main__":
    raise SystemExit(main())
