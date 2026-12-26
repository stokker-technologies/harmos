# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Check That Every Workflow Job Running A Release Task Receives A GitHub Token."""

# === Imports === #

# Standard Library Imports
import re
import sys
from pathlib import Path

# Third Party Imports
# Local Imports

# Type Checking Imports

# === Public Exports === #

# === Constants === #

GUARDED = re.compile(r"mise run (ci -- review|ci -- release-mode|release:[\w:-]+)")
TOKEN = re.compile(r"^\s*GH_TOKEN:", re.MULTILINE)
SECTION = re.compile(r"^([\w'-]+):")
JOB = re.compile(r"^  ([\w-]+):\s*$")

# === Types === #

# === Classes === #

# === Public Functions === #


def findings(text: str) -> list[str]:
    """Jobs Of One Workflow That Run A Guarded Task Without GH_TOKEN In The Job Or Workflow Environment."""
    sections: dict[str, list[str]] = {}
    section = None
    for line in text.splitlines():
        if match := SECTION.match(line):
            section = match.group(1)
            sections[section] = []
        elif section is not None:
            sections[section].append(line)
    inherited = TOKEN.search("\n".join(sections.get("env", []))) is not None
    jobs: dict[str, list[str]] = {}
    current = None
    for line in sections.get("jobs", []):
        if match := JOB.match(line):
            current = match.group(1)
            jobs[current] = []
        elif current is not None:
            jobs[current].append(line)
    selected = []
    for name, body in jobs.items():
        block = "\n".join(body)
        tasks = sorted(set(GUARDED.findall(block)))
        if tasks and not inherited and TOKEN.search(block) is None:
            selected.append(f"job {name} runs {', '.join(tasks)} without GH_TOKEN; Add GH_TOKEN: ${{{{ github.token }}}} to its env")
    return selected


def check(root: Path) -> list[str]:
    selected = []
    for path in sorted((root / ".github/workflows").glob("*.y*ml")):
        for finding in findings(path.read_text(encoding="utf-8")):
            selected.append(f"{path.relative_to(root).as_posix()}: {finding}")
    return selected


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    errors = check(Path.cwd())
    for error in errors:
        print(error, file=sys.stderr)
    raise SystemExit(bool(errors))
