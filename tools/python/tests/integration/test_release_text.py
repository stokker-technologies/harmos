# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Name Every Staged Download in the Release Text and Open the Changelog With Security."""

# === Imports === #

# Standard Library Imports
import unittest

# Third Party Imports
# Local Imports
from harmos_tools.release import policy, text

# Type Checking Imports

# === Public Exports === #

# === Constants === #

SETTINGS = {"product": "harmos", "provider": "github", "repository": "owner/repo"}
BASE = "https://github.com/owner/repo/releases/download/v1.2.3/"

# === Types === #

# === Classes === #


class ReleaseText(unittest.TestCase):
    def test_table_has_a_column_for_each_system_and_spans_shared_files(self) -> None:
        names = [
            "harmos-conformance-1.2.3-x86_64-unknown-linux-gnu.tar.gz",
            "harmos-conformance-1.2.3-x86_64-pc-windows-msvc.zip",
            "harmos-conformance-1.2.3-aarch64-apple-darwin.tar.gz",
            "SHA256SUMS.minisig",
            "SHA256SUMS",
            "harmos-proto-1.2.3.zip",
        ]
        table = text.downloads(SETTINGS, "v1.2.3", "1.2.3", names)
        self.assertEqual(
            table.splitlines(),
            [
                "<table>",
                "<tr><th></th><th>Windows x64</th><th>macOS arm64</th><th>Linux x64</th></tr>",
                "<tr><td><b>Conformance Tool</b></td>"
                f'<td><a href="{BASE}{names[1]}">.zip</a></td>'
                f'<td><a href="{BASE}{names[2]}">.tar.gz</a></td>'
                f'<td><a href="{BASE}{names[0]}">.tar.gz</a></td></tr>',
                '<tr><td><b>Checksums</b></td><td colspan="3">'
                f'<a href="{BASE}SHA256SUMS">SHA256SUMS</a><br><a href="{BASE}SHA256SUMS.minisig">.minisig</a></td></tr>',
                f'<tr><td><b>Protocol</b></td><td colspan="3"><a href="{BASE}{names[5]}">.zip</a></td></tr>',
                "</table>",
            ],
        )
        for unknown in ("release.json", "harmos-docs-1.2.3.zip", "harmos-proto-1.2.2.zip"):
            with self.subTest(unknown=unknown), self.assertRaises(policy.ToolError):
                text.downloads(SETTINGS, "v1.2.3", "1.2.3", [unknown])

    def test_changelog_opens_with_security(self) -> None:
        added = "### Added\n\n- New (#1)"
        self.assertEqual(text.changes(f"## [1.2.3] - 2026-12-30\n\n\n{added}\n", []), f"### Security\n\nNone to report.\n\n{added}\n")
        self.assertEqual(text.changes("", []), "### Security\n\nNone to report.\n")
        finding = {"id": "CVE-1", "url": "https://osv.dev/CVE-1", "package": "example", "version": "1.0.0", "summary": "Broken"}
        accepted = {**finding, "exception": {"reason": "Never reached.", "owner": "Owner", "expires": "2027-01-31"}}
        fixed = "### Security\n\n- Update example (#2)"
        self.assertEqual(
            text.changes(f"## [1.2.3] - 2026-12-30\n\n{fixed}\n\n{added}\n", [accepted, {**finding, "exception": None}]),
            f"{fixed}\n"
            "- Open in example 1.0.0: Broken ([CVE-1](https://osv.dev/CVE-1)). Accepted until 2027-01-31: Never reached.\n"
            f"- Open in example 1.0.0: Broken ([CVE-1](https://osv.dev/CVE-1)). Not fixed yet.\n\n{added}\n",
        )


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
