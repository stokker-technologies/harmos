# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Write the Release Text: a Download Table Made From the Staged Files, Then the Changelog."""

# === Imports === #

# Standard Library Imports
import json
import re
from pathlib import Path

# Third Party Imports
# Local Imports
from ..package import changelog
from . import assets, audit, layout, policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #

SYSTEMS = {"windows": "Windows", "darwin": "macOS", "linux": "Linux"}
PROCESSORS = {"x86_64": "x64", "aarch64": "arm64", "universal": "Universal"}
# Rows Follow This Order; a Row Without Files Is Left Out.
ROWS = {
    "conformance": "Conformance Tool",
    "checksums": "Checksums",
    "proto": "Protocol",
    "benchmarks": "Benchmarks",
    "compliance": "Compliance",
}

# === Types === #

# === Classes === #

# === Public Functions === #


def release(directory: Path, settings: dict, tag: str, channel: str = "stable", *, tagged: bool | None = None) -> str:
    """The Text of One Release, Whose Table Names Exactly the Staged Uploads."""
    names = [item["name"] for item in layout.uploads(directory, staged=True)]
    table = downloads(settings, tag if channel == "stable" else channel, tag[1:], names)
    findings = json.loads((directory / audit.RESULT).read_text(encoding="utf-8"))["vulnerabilities"]
    return f"## Downloads\n\n{table}\n## Changelog\n\n{changes(changelog.notes(directory, tag, tagged=tagged), findings)}"


def downloads(settings: dict, tag: str, version: str, names: list[str]) -> str:
    """One Column per System and Processor; a File for Every System Spans Them All."""
    rows: dict[str, dict[tuple[str, str] | None, list[str]]] = {}
    for name in sorted(names):
        row, column, label = _entry(settings, version, name)
        link = f'<a href="{layout.download_url(settings, tag, name)}">{label}</a>'
        rows.setdefault(row, {}).setdefault(column, []).append(link)
    order = [(system, processor) for system in SYSTEMS for processor in PROCESSORS]
    columns = [column for column in order if any(column in cells for cells in rows.values())]
    heads = "".join(f"<th>{SYSTEMS[system]} {PROCESSORS[processor]}</th>" for system, processor in columns)
    lines = ["<table>", f"<tr><th></th>{heads}</tr>"]
    for row in ROWS:
        if row not in rows:
            continue
        cells = rows[row]
        if None in cells:
            body = f'<td colspan="{max(len(columns), 1)}">{"<br>".join(cells[None])}</td>'
        else:
            body = "".join(f"<td>{'<br>'.join(cells.get(column, []))}</td>" for column in columns)
        lines.append(f"<tr><td><b>{ROWS[row]}</b></td>{body}</tr>")
    return "\n".join([*lines, "</table>"]) + "\n"


def changes(notes: str, findings: list[dict]) -> str:
    """The Changelog Without Its Version Heading, Always Opening With Security."""
    body = re.sub(r"\A## .*\n", "", notes).strip()
    body = re.sub(r"\n{3,}", "\n\n", body)
    heading = "### Security\n"
    fixed, rest = "", body
    if body.startswith(heading):
        fixed, separator, rest = body.removeprefix(heading).partition("\n### ")
        rest = separator.strip() + " " + rest if separator else ""
    lines = [fixed.strip()] if fixed.strip() else []
    lines += [_open(item) for item in findings]
    security = "\n".join(lines) or "None to report."
    return "\n\n".join(part for part in (heading.strip(), security, rest) if part) + "\n"


# === Private Functions === #


def _entry(settings: dict, version: str, name: str) -> tuple[str, tuple[str, str] | None, str]:
    """The Row, the Column and the Link Text of One Download."""
    if name in (assets.SUMS, assets.SIGNATURE):
        return "checksums", None, name if name == assets.SUMS else ".minisig"
    if name == "benchmarks.json":
        return "benchmarks", None, ".json"
    match = re.fullmatch(rf"{re.escape(settings['product'])}-([a-z]+)-{re.escape(version)}(?:-(.+?))?(\.zip|\.tar\.gz)", name)
    if match and match[1] in ROWS:
        if match[2] is None:
            return match[1], None, match[3]
        target = re.fullmatch(r"([a-z0-9_]+)-[a-z0-9]+-([a-z]+)(?:-[a-z]+)?", match[2])
        if target and target[1] in PROCESSORS and target[2] in SYSTEMS:
            return match[1], (target[2], target[1]), match[3]
    raise policy.ToolError(f"unsupported release download: {name}; Give it a row in the release text")


def _open(finding: dict) -> str:
    accepted = finding["exception"]
    state = f"Accepted until {accepted['expires']}: {accepted['reason']}" if accepted else "Not fixed yet."
    return f"- Open in {finding['package']} {finding['version']}: {finding['summary']} ([{finding['id']}]({finding['url']})). {state}"


# === Entry Point === #
