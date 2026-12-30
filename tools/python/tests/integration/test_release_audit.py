# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Stop a Release at a Known Vulnerability Without a Current Exception."""

# === Imports === #

# Standard Library Imports
import contextlib
import io
import tempfile
import unittest
from datetime import date
from pathlib import Path
from unittest.mock import patch

# Third Party Imports
# Local Imports
from harmos_tools.release import audit, policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #

TODAY = date(2026, 12, 30)
EXCEPTION = """[[exception]]
id = "{id}"
package = "example"
version = "1.0.0"
reason = "Never Reached"
owner = "Owner"
expires = {expires}
"""

# === Types === #

# === Classes === #


class ReleaseAudit(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        self.exceptions = self.root / audit.EXCEPTIONS
        self.exceptions.parent.mkdir(parents=True)
        self.exceptions.write_text("")
        for lockfile in ("Cargo.lock", "sub/Cargo.lock"):
            (self.root / lockfile).parent.mkdir(exist_ok=True)
            (self.root / lockfile).write_text("")

    def audit(self, *lockfiles: str, record: bool = False, informational: str | None = None) -> dict:
        details = {"informational": informational} if informational else {}
        versions = [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "1.0.1"}]}]
        found = {
            "package": {"name": "example", "version": "1.0.0", "ecosystem": "crates.io"},
            "groups": [{"ids": ["RUSTSEC-1"], "aliases": ["CVE-1", "RUSTSEC-1"]}],
            "vulnerabilities": [{"id": "RUSTSEC-1", "summary": "Broken", "affected": [{"ranges": versions, "database_specific": details}]}],
        }
        report = {"results": [{"source": {"path": str(self.root / lockfile)}, "packages": [found]} for lockfile in lockfiles]}
        with (
            patch.object(policy, "execute", return_value="Cargo.lock\nsub/Cargo.lock\n"),
            patch.object(audit, "_scan", return_value=report),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            return audit.run(self.root, record=record, today=TODAY)

    def test_vulnerability_stops_until_a_current_exception_names_it(self) -> None:
        both = ("Cargo.lock", "sub/Cargo.lock")
        with self.assertRaisesRegex(policy.ToolError, "RUSTSEC-1"):
            self.audit(*both)
        # The Result Is Written Even When the Audit Fails, and Recording Never Fails.
        self.assertTrue((self.root / audit.RESULT).is_file())
        (finding,) = self.audit(*both, record=True)["vulnerabilities"]
        self.assertEqual((finding["lockfiles"], finding["fixed"], finding["exception"]), (list(both), ["1.0.1"], None))
        for identifier in ("RUSTSEC-1", "CVE-1"):
            self.exceptions.write_text(EXCEPTION.format(id=identifier, expires="2027-01-31"))
            (finding,) = self.audit(*both)["vulnerabilities"]
            self.assertEqual(finding["exception"], {"reason": "Never Reached", "owner": "Owner", "expires": "2027-01-31"})
        for identifier, expires in (("RUSTSEC-1", "2026-12-30"), ("RUSTSEC-2", "2027-01-31")):
            self.exceptions.write_text(EXCEPTION.format(id=identifier, expires=expires))
            with self.subTest(identifier=identifier), self.assertRaises(policy.ToolError):
                self.audit(*both)

    def test_unmaintained_packages_are_reported_without_stopping(self) -> None:
        result = self.audit("Cargo.lock", "sub/Cargo.lock", informational="unmaintained")
        self.assertEqual((len(result["notices"]), result["vulnerabilities"]), (1, []))
        with self.assertRaises(policy.ToolError):
            self.audit("Cargo.lock", "sub/Cargo.lock", informational="unsound")

    def test_skipped_lock_files_and_incomplete_exceptions_are_refused(self) -> None:
        with self.assertRaisesRegex(policy.ToolError, "sub/Cargo.lock"):
            self.audit("Cargo.lock", record=True)
        self.exceptions.write_text('[[exception]]\nid = "RUSTSEC-1"\npackage = "example"\n')
        with self.assertRaisesRegex(policy.ToolError, "version, reason, owner, expires"):
            self.audit("Cargo.lock", "sub/Cargo.lock", record=True)


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
