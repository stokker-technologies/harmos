# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Sign the Checksums Only With the Declared Key, and Never Upload Without It."""

# === Imports === #

# Standard Library Imports
import contextlib
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

# Third Party Imports
# Local Imports
import harmos_tools.release.source
from harmos_tools.release import assets, layout, policy, publish, registry, signing

# Type Checking Imports

# === Public Exports === #

# === Constants === #


# === Types === #

# === Classes === #


class ReleaseSigning(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.secret, self.public = self.key("release")
        self.unsigned = {"product": "harmos"}
        self.settings = {**self.unsigned, "signing_public_key": self.public}
        self.shared = self.root / assets.ASSETS / assets.SHARED
        self.shared.mkdir(parents=True)
        (self.shared / "harmos.zip").write_bytes(b"download")
        item = assets.describe(self.shared.parent, self.shared / "harmos.zip")
        (self.shared / assets.SUMS).write_text(f"{item['sha256']}  {item['name']}\n", encoding="utf-8")
        layout.upload_manifest(self.root, self.shared.parent, [item, assets.describe(self.shared.parent, self.shared / assets.SUMS)])
        # Release Commands Inherit the Output, so It Needs a Real File.
        output = self.enterContext((self.root / "output.log").open("w", encoding="utf-8"))
        self.enterContext(contextlib.redirect_stdout(output))

    def key(self, name: str) -> tuple[str, str]:
        secret, public = self.root / f"{name}.key", self.root / f"{name}.pub"
        command = ["minisign", "-G", "-W", "-s", str(secret), "-p", str(public)]
        subprocess.run(command, check=True, capture_output=True, stdin=subprocess.DEVNULL)
        return secret.read_text(encoding="utf-8").splitlines()[1], public.read_text(encoding="utf-8").splitlines()[1]

    def names(self) -> list[str]:
        return [item["name"] for item in layout.uploads(self.root, staged=True)]

    def test_signature_joins_the_uploads_once_and_catches_changed_checksums(self) -> None:
        with patch.dict(os.environ, {signing.SECRET: self.secret}):
            signing.check(self.root, self.settings)
            for _ in range(2):
                signing.sign(self.root, self.settings, "v1.2.3")
                self.assertEqual(self.names(), ["harmos.zip", assets.SUMS, assets.SIGNATURE])
        assets.checksums(self.shared / assets.SUMS, {item["name"]: item for item in layout.uploads(self.root)})
        signing.verify(self.root, self.settings, self.shared)
        (self.shared / assets.SUMS).write_text("changed", encoding="utf-8")
        with self.assertRaises(policy.ToolError):
            signing.verify(self.root, self.settings, self.shared)

    def test_undeclared_key_ships_unsigned(self) -> None:
        signing.check(self.root, self.unsigned)
        signing.sign(self.root, self.unsigned, "v1.2.3")
        signing.verify(self.root, self.unsigned, self.shared)
        self.assertEqual(self.names(), ["harmos.zip", assets.SUMS])

    def test_missing_or_foreign_secret_is_refused(self) -> None:
        for secret in ({}, {signing.SECRET: self.key("other")[0]}):
            with patch.dict(os.environ, secret), self.assertRaises(policy.ToolError):
                signing.check(self.root, self.settings)
        with self.assertRaisesRegex(policy.ToolError, "minisign public key"):
            signing.public_key({"signing_public_key": "untrusted comment"})

    def test_unsigned_staging_is_never_uploaded_under_a_declared_key(self) -> None:
        with (
            patch.object(harmos_tools.release.source, "release_tag", return_value="v1.2.3"),
            patch.object(harmos_tools.release.source, "revision", return_value="a" * 40),
            patch.object(registry, "require_tag"),
            patch.object(registry, "draft") as draft,
            self.assertRaisesRegex(policy.ToolError, assets.SIGNATURE),
        ):
            publish.run(self.root, self.settings)
        draft.assert_not_called()


# === Public Functions === #

# === Private Functions === #

# === Entry Point === #
