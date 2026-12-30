# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***
"""Sign the Release Checksums With the Organization's minisign Key."""

# === Imports === #

# Standard Library Imports
import os
import re
from pathlib import Path

# Third Party Imports
# Local Imports
from .. import temporary
from . import assets, layout, policy

# Type Checking Imports

# === Public Exports === #

# === Constants === #

# The Secret Holds Only the Key Line of a minisign Secret Key File Without a Password.
SECRET = "STKR_SIGNING_KEY"
# An Ed25519 Key Starts With RW, an SLH-DSA Key With U0.
PUBLIC_KEY = r"(?:RW|U0)[A-Za-z0-9+/]{54}"

# === Types === #

# === Classes === #

# === Public Functions === #


def public_key(settings: dict) -> str | None:
    """The Public Key That Published Checksums Must Verify Against; Without One, Releases Ship Unsigned."""
    key = settings.get("signing_public_key")
    if key is not None and (not isinstance(key, str) or re.fullmatch(PUBLIC_KEY, key) is None):
        raise policy.ToolError("release.signing_public_key must be the key line of a minisign public key file")
    return key


def check(directory: Path, settings: dict) -> None:
    """Prove Before Anything Is Tagged That the Stored Key Belongs to the Declared Public Key."""
    pair = _pair(settings)
    if pair is None:
        return
    scratch = temporary.Directory()
    try:
        (scratch.path / assets.SUMS).write_text("signing key check\n", encoding="utf-8")
        _minisign(directory, scratch.path, *pair, f"{settings['product']} signing key check")
    finally:
        scratch.close()
    print("The Signing Key Belongs to release.signing_public_key")


def sign(directory: Path, settings: dict, tag: str) -> None:
    """Sign the Staged SHA256SUMS and Add the Signature to the Uploads."""
    pair = _pair(settings)
    if pair is None:
        return
    files = [item for item in layout.uploads(directory, staged=True) if item["name"] != assets.SIGNATURE]
    root = assets.staging_root(directory)
    shared = root / assets.SHARED
    _minisign(directory, shared, *pair, f"{settings['product']} {tag}")
    staged = [{**item, "path": Path(item["path"]).relative_to(assets.ASSETS).as_posix()} for item in files]
    layout.upload_manifest(directory, root, [*staged, assets.describe(root, shared / assets.SIGNATURE)])
    print(f"{assets.SUMS} Signed and Verified")


def verify(directory: Path, settings: dict, root: Path) -> None:
    """Check SHA256SUMS in One Directory Against the Declared Public Key."""
    key = public_key(settings)
    if key is not None:
        _verify(directory, key, root)


# === Private Functions === #


def _pair(settings: dict) -> tuple[str, str] | None:
    """The Stored Secret Key and the Declared Public Key, or Nothing When No Key Is Declared."""
    key = public_key(settings)
    if key is None:
        print("No release.signing_public_key Is Declared; Releases Ship Unsigned")
        return None
    secret = os.environ.get(SECRET)
    if not secret:
        raise policy.ToolError(f"release.signing_public_key is declared, but the {SECRET} secret is missing; Store it in the repository")
    return secret, key


def _minisign(directory: Path, root: Path, secret: str, key: str, comment: str) -> None:
    """Sign SHA256SUMS in One Directory, Then Check the Signature Against the Public Key."""
    scratch = temporary.Directory()
    try:
        source = scratch.path / "signing.key"
        source.touch(mode=0o600)
        source.write_text(f"untrusted comment: minisign secret key\n{secret.strip()}\n", encoding="utf-8", newline="\n")
        sums, signature = str(root / assets.SUMS), str(root / assets.SIGNATURE)
        policy.execute(directory, ["minisign", "-S", "-W", "-q", "-s", str(source), "-m", sums, "-x", signature, "-t", comment])
    finally:
        scratch.close()
    _verify(directory, key, root)


def _verify(directory: Path, key: str, root: Path) -> None:
    signature = root / assets.SIGNATURE
    if not signature.is_file():
        raise policy.ToolError(f"{assets.SIGNATURE} is missing; Sign the release before publishing it")
    policy.execute(directory, ["minisign", "-V", "-q", "-P", key, "-m", str(root / assets.SUMS), "-x", str(signature)])


# === Entry Point === #
