# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Prepare Native Tools And Stable Toolchain Roots Before Mise."""

# === Imports === #

# Standard Library Imports
import argparse
import contextlib
import ctypes
import hashlib
import http.client
import json
import os
import random
import re
import runpy
import shlex
import shutil
import ssl
import subprocess
import sys
import time
import tomllib
import urllib.error
import urllib.request
import zipfile
from collections.abc import Callable, Mapping
from pathlib import Path
from typing import BinaryIO

# Third Party Imports


# Local Imports


# Type Checking Imports

# === Public Exports === #

# === Constants === #


ZSTD_URL = "https://github.com/facebook/zstd/releases/download/v1.5.7/zstd-v1.5.7-win64.zip"
ZSTD_SHA256 = "acb4e8111511749dc7a3ebedca9b04190e37a17afeb73f55d4425dbf0b90fad9"
MISE_URL = "https://github.com/jdx/mise/releases/download/v2026.10.17/mise-v2026.10.17-windows-x64.zip"
MISE_SHA256 = "32bcfda5f72bf7cb189e18ba93c2798bffcb4a678fd004e3127780363f2d8c8c"
DOWNLOAD_ATTEMPTS = 6
DOWNLOAD_PAUSE_SECONDS = 2
DOWNLOAD_TIMEOUT_SECONDS = 120

# === Types === #

# === Classes === #

# === Public Functions === #


def spawn_flags(flags: int = 0) -> int:
    # Bootstrap Loads Before the Tooling Distribution Exists.
    policy = Path(__file__).resolve().parents[1] / "process/__init__.py"
    namespace = runpy.run_path(str(policy))
    return namespace["spawn_flags"](flags)


def roots(environment: Mapping[str, str], workspace: Path, home: Path) -> dict[str, str]:
    """Keep Installation Identity Independent Of The Runner's Per-Job Temp Directory."""
    data = Path(environment.get("MISE_DATA_DIR") or home / ".local/share/mise")
    cargo = Path(environment.get("CARGO_HOME") or home / ".cargo")
    rustup = Path(environment.get("RUSTUP_HOME") or home / ".rustup")
    return {
        "MISE_DATA_DIR": str(data),
        "CARGO_HOME": str(cargo),
        "RUSTUP_HOME": str(rustup),
        "MISE_RUSTUP_HOME": str(rustup),
        "MISE_CARGO_HOME": str(cargo),
        "MISE_ROOT_ID": hashlib.sha256(str(data.resolve()).encode()).hexdigest(),
        "WORKSPACE_ROOT_ID": hashlib.sha256(str(workspace.resolve()).encode()).hexdigest(),
        "CI_RUNNER_IMAGE_ID": environment.get("ImageOS", os.name) + "-" + environment.get("ImageVersion", "self"),
    }


def export(values: dict[str, str]) -> None:
    os.environ.update(values)
    if destination := os.environ.get("GITHUB_ENV"):
        stream = Path(destination).open("a", encoding="utf-8")
        try:
            for name, value in values.items():
                if "\n" in value or "\r" in value:
                    raise ValueError(
                        f"invalid environment value: {name}; Correct the pinned CI image prerequisites and bootstrap configuration"
                    )
                stream.write(f"{name}={value}\n")
        finally:
            stream.close()


def download(
    url: str,
    checksum: str,
    destination: Path,
    opener: Callable[..., BinaryIO] = urllib.request.urlopen,
    sleep: Callable[[float], None] = time.sleep,
) -> bytes:
    """Fetch A Pinned Archive, Retrying Transient Release CDN Failures With Bounded Backoff."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_file() and hashlib.sha256(destination.read_bytes()).hexdigest() == checksum:
        return destination.read_bytes()
    cause = None
    for attempt in range(1, DOWNLOAD_ATTEMPTS + 1):
        try:
            response = opener(url, timeout=DOWNLOAD_TIMEOUT_SECONDS)
            try:
                content = response.read()
            finally:
                response.close()
            break
        except urllib.error.HTTPError as error:
            error.close()
            if error.code < 500 and error.code != 429:
                raise RuntimeError(f"bootstrap archive download failed: {url}: HTTP {error.code}; check the pinned URL") from error
            cause = f"HTTP {error.code}"
        except (urllib.error.URLError, TimeoutError, ssl.SSLError, ConnectionError, http.client.HTTPException) as error:
            cause = f"{type(error).__name__}: {error}"
        if attempt == DOWNLOAD_ATTEMPTS:
            raise RuntimeError(
                f"bootstrap archive download failed after {DOWNLOAD_ATTEMPTS} attempts: {url}: {cause}; GitHub release downloads are degraded, rerun the job; "
                "Correct the pinned CI image prerequisites and bootstrap configuration"
            )
        wait = DOWNLOAD_PAUSE_SECONDS * 2 ** (attempt - 1) + random.uniform(0, 1)
        print(f"bootstrap archive download attempt {attempt}/{DOWNLOAD_ATTEMPTS} failed: {cause}; retrying in {wait:.1f} s", flush=True)
        sleep(wait)
    if hashlib.sha256(content).hexdigest() != checksum:
        raise ValueError(
            f"pinned bootstrap archive checksum mismatch: {url}; Correct the pinned CI image prerequisites and bootstrap configuration"
        )
    # A Partial Or Interrupted Write Never Passes As The Archive.
    partial = destination.with_name(destination.name + ".partial")
    partial.write_bytes(content)
    partial.replace(destination)
    return content


def windows(workspace: Path) -> None:
    vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    installation = subprocess.check_output(
        [
            str(vswhere),
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ],
        text=True,
        creationflags=spawn_flags(),
    ).strip()
    if not installation:
        raise RuntimeError(
            "the Windows image requires Visual Studio C++ tools; Correct the pinned CI image prerequisites and bootstrap configuration"
        )
    vcvars = Path(installation) / "VC/Auxiliary/Build/vcvars64.bat"
    # Preserve Cmd Quoting Through CreateProcess.
    # Run the Native Command
    command = f'cmd.exe /d /s /c ""{vcvars}" >nul && set"'
    output = subprocess.check_output(command, text=True, creationflags=spawn_flags())
    values = dict(line.split("=", 1) for line in output.splitlines() if "=" in line and not line.startswith("="))
    export({name.upper(): value for name, value in values.items() if name.upper() in {"PATH", "INCLUDE", "LIB", "LIBPATH"}})

    archive = workspace / ".cache/bootstrap/zstd-1.5.7/zstd.zip"
    download(ZSTD_URL, ZSTD_SHA256, archive)
    bundle = zipfile.ZipFile(archive)
    try:
        bundle.extractall(archive.parent)
    finally:
        bundle.close()
    compressor = archive.parent / "zstd-v1.5.7-win64"
    compiler = shutil.which("cl")
    if compiler is None:
        raise RuntimeError("MSVC compiler is required; Correct the pinned CI image prerequisites and bootstrap configuration")
    export({"PATH": os.pathsep.join([str(Path(compiler).parent), str(compressor), os.environ["PATH"]])})
    if not shutil.which("cl") or not shutil.which("link"):
        raise RuntimeError("MSVC compiler and linker are required; Correct the pinned CI image prerequisites and bootstrap configuration")

    if shutil.which("mise") is None:
        archive = workspace / ".cache/bootstrap/mise-2026.10.17/mise.zip"
        download(MISE_URL, MISE_SHA256, archive)
        bundle = zipfile.ZipFile(archive)
        try:
            bundle.extractall(archive.parent)
        finally:
            bundle.close()
        binary = archive.parent / "mise/bin"
        export({"PATH": os.pathsep.join([str(binary), os.environ["PATH"]])})
        # Run the Native Command
        command = ["mise", "--version"]
        subprocess.run(command, check=True, stdout=sys.stderr, creationflags=spawn_flags())

    if sys.platform == "win32" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and ctypes.windll.shell32.IsUserAnAdmin():
        exclusions = [
            str(workspace),
            str(Path(os.environ.get("CARGO_TARGET_DIR", str(workspace / "target"))).resolve()),
            os.environ["CARGO_HOME"],
            os.environ["MISE_DATA_DIR"],
        ]
        script = (
            "Add-MpPreference -ExclusionPath @("
            + ",".join("'" + path.replace("'", "''") + "'" for path in exclusions)
            + ") -ErrorAction Stop"
        )
        # Hosted Image Provisioning Is The Only Place That Changes Defender Policy.
        # Run the Native Command
        command = ["powershell", "-NoProfile", "-NonInteractive", "-Command", script]
        subprocess.run(command, check=True, stdout=sys.stderr, creationflags=spawn_flags())


def macos() -> None:
    # Hosted Images Carry the Command Line Tools and Homebrew; Only Homebrew Packages Can Be Missing.
    missing = [tool for tool in ("zstd", "unzip", "zip") if shutil.which(tool) is None]
    if missing:
        # Run the Native Command
        command = ["brew", "install", *missing]
        subprocess.run(command, check=True, stdout=sys.stderr, creationflags=spawn_flags())
    if not shutil.which("cc") or not shutil.which("c++"):
        raise RuntimeError("the macOS image requires the Xcode command line tools; Install them with xcode-select --install")


def unix() -> None:
    tools = os.environ.get("MISE_ENABLE_TOOLS", "rust,node").split(",")
    compiler = "rust" in tools or any(tool.startswith("cargo:") for tool in tools)
    required = ["tar", "zstd", "unzip", "zip"] + (["cc", "c++", "make", "pkg-config"] if compiler else [])
    missing = any(shutil.which(tool) is None for tool in required)
    if compiler and shutil.which("pkg-config"):
        missing |= subprocess.run(["pkg-config", "--exists", "openssl"], check=False, creationflags=spawn_flags()).returncode != 0
    atomic = "node" in tools or any(tool.startswith("npm:") for tool in tools)
    if atomic:
        missing |= not atomic_available()
    if missing:
        elevate = [] if getattr(os, "geteuid", lambda: -1)() == 0 else ["sudo", "-n"]
        if shutil.which("apt-get"):
            packages = (
                ["tar", "zstd", "unzip", "zip"]
                + (["build-essential", "pkg-config", "libssl-dev"] if compiler else [])
                + (["libatomic1"] if atomic else [])
            )
            # Run the Native Command
            command = [*elevate, "apt-get", "update"]
            subprocess.run(command, check=True, creationflags=spawn_flags())
            # Run the Native Command
            command = [*elevate, "apt-get", "install", "-y", "--no-install-recommends", *packages]
            subprocess.run(command, check=True, creationflags=spawn_flags())
        elif shutil.which("apk"):
            packages = (
                ["tar", "zstd", "unzip", "zip"]
                + (["build-base", "pkgconf", "openssl-dev"] if compiler else [])
                + (["libatomic"] if atomic else [])
            )
            # Run the Native Command
            command = [*elevate, "apk", "add", "--no-cache", *packages]
            subprocess.run(command, check=True, creationflags=spawn_flags())
        else:
            raise RuntimeError("provide native CI prerequisites through the declared image or bootstrap")
    if "GNU tar" not in subprocess.check_output(["tar", "--version"], text=True, creationflags=spawn_flags()):
        raise RuntimeError("GNU tar is required; Correct the pinned CI image prerequisites and bootstrap configuration")


def atomic_available() -> bool:
    if shutil.which("ldconfig"):
        # Run the Native Command
        command = ["ldconfig", "-p"]
        result = subprocess.run(command, check=False, capture_output=True, text=True, creationflags=spawn_flags())
        if "libatomic.so.1" in result.stdout:
            return True
    directories = [Path(path) for path in ("/lib", "/lib64", "/usr/lib", "/usr/lib64")]
    return any((directory / "libatomic.so.1").is_file() or any(directory.glob("*/libatomic.so.1")) for directory in directories)


def rustup() -> None:
    # Mise Reuses The Existing Rustup Installation Instead Of Bootstrapping A Competing One.
    proxies = Path(os.environ["CARGO_HOME"]) / "bin"
    found = shutil.which("rustup")
    if not (proxies / ("rustup.exe" if os.name == "nt" else "rustup")).is_file() and found:
        existing = Path(found).resolve()
        proxies.mkdir(parents=True, exist_ok=True)
        for name in ("rustup", "cargo", "rustc", "rustdoc", "rustfmt", "cargo-clippy", "clippy-driver"):
            filename = name + (".exe" if os.name == "nt" else "")
            destination = proxies / filename
            proxy = Path(found).with_name(filename)
            if destination.exists():
                continue
            if sys.platform == "darwin" and proxy.is_file():
                # Homebrew Wraps rustup in Scripts, So a Copy Under Another Name Still Runs rustup; Its Own Proxies Work.
                destination.symlink_to(proxy)
            else:
                shutil.copy2(existing, destination)
    rustup = proxies / ("rustup.exe" if os.name == "nt" else "rustup")
    if rustup.is_file() and not (Path(os.environ["RUSTUP_HOME"]) / "settings.toml").is_file():
        # Run the Native Command
        command = [str(rustup), "set", "profile", "default"]
        subprocess.run(command, check=True, stdout=sys.stderr, creationflags=spawn_flags())
    export({"PATH": os.pathsep.join([str(proxies), os.environ["PATH"]])})


def glab(version: str) -> None:
    if re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) is None:
        raise ValueError(
            "GitLab CLI bootstrap requires an exact version; Correct the pinned CI image prerequisites and bootstrap configuration"
        )
    # This Explicit CI Tool Is Outside The Project Lock; Project Installs Remain Locked.
    # Run the Native Command
    command = ["mise", "install", "--yes", f"glab@{version}"]
    subprocess.run(
        command,
        env=os.environ | {"MISE_LOCKED": "0", "MISE_ENABLE_TOOLS": "glab"},
        stdout=sys.stderr,
        creationflags=spawn_flags(),
        check=True,
    )
    export({"MISE_GLAB_VERSION": version})


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--platform", choices=("unix", "windows"), default=os.environ.get("SETUP_PLATFORM", "windows" if os.name == "nt" else "unix")
    )
    parser.add_argument("--roots-only", action="store_true")
    parser.add_argument("--emit-shell", action="store_true")
    parser.add_argument("--glab-version")
    options = parser.parse_args()
    if options.glab_version:
        glab(options.glab_version)
        return
    workspace = Path.cwd()
    print("::group::" + "Toolchain Roots", flush=True)
    try:
        export(roots(os.environ, workspace, Path.home()))
        export({name: os.environ[name] for name in ("COMPILER_CACHE_BACKEND", "COMPILER_CACHE_MODE") if os.environ.get(name)})
        rustup()
        if destination := os.environ.get("GITHUB_OUTPUT"):
            stream = Path(destination).open("a", encoding="utf-8")
            try:
                # Read Structured Input
                text = os.environ.get("CACHE_PLAN", "{}")
                plan = json.loads(text)
                if not plan:
                    system = os.environ["RUNNER_OS"] + "-" + os.environ["RUNNER_ARCH"]
                    rust = tomllib.loads((workspace / "mise.toml").read_text(encoding="utf-8"))["tools"]["rust"]["version"]
                    profile = os.environ.get("CI_CACHE_PROFILE", os.environ.get("PROFILE", "dev"))
                    cargo_hash = hashlib.sha256((workspace / "Cargo.lock").read_bytes()).hexdigest()
                    mise_hash = hashlib.sha256((workspace / "mise.lock").read_bytes()).hexdigest()
                    uv_hash = hashlib.sha256((workspace / "uv.lock").read_bytes()).hexdigest()
                    # Each Key Names Its Exact Inputs; the Prefix Restores the Newest Compatible dev Snapshot When They Change.
                    plan = {
                        name: {"path": path, "key": prefix + suffix, "restore-keys": prefix}
                        for name, path, prefix, suffix in (
                            ("cargo_downloads", ".cache/cargo/registry/\n.cache/cargo/git/", f"ci-v6-cargo-{system}-", cargo_hash),
                            (
                                "mise",
                                "<MISE_DATA_DIR>",
                                f"ci-v6-mise-{system}-<CI_RUNNER_IMAGE_ID>-<MISE_ROOT_ID>-<WORKSPACE_ROOT_ID>-",
                                mise_hash,
                            ),
                            ("uv", ".cache/uv/", f"ci-v6-uv-{system}-", uv_hash),
                        )
                    }
                    if tier := os.environ.get("CI_BENCH_TIER"):
                        prefix = f"ci-v6-bench-baselines-{system}-{mise_hash}-bench-{tier}-"
                        revision = "-".join(os.environ[name] for name in ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
                        plan["bench_baselines"] = {"path": "target/benchmarks/", "key": prefix + revision, "restore-keys": prefix}
                    if os.environ.get("COMPILER_CACHE_BACKEND") == "disk":
                        prefix = f"ci-v6-sccache-{system}-{profile}-{rust}-"
                        plan["sccache"] = {"path": ".cache/sccache/", "key": prefix + cargo_hash, "restore-keys": prefix}
                for name, cache in plan.items():
                    for field in ("path", "key", "restore-keys"):
                        value = cache.get(field, "")
                        for variable in ("MISE_DATA_DIR", "MISE_ROOT_ID", "WORKSPACE_ROOT_ID", "CI_RUNNER_IMAGE_ID"):
                            value = value.replace("<" + variable + ">", os.environ[variable])
                        if field == "path" and not value.strip():
                            raise ValueError(
                                f"cache path is empty: {name}; Correct the pinned CI image prerequisites and bootstrap configuration"
                            )
                        stream.write(f"{name}-{field}<<CACHE_VALUE\n{value}\nCACHE_VALUE\n")
            finally:
                stream.close()
    finally:
        print("::endgroup::", flush=True)
    if options.roots_only:
        return
    print("::group::" + "Native Prerequisites", flush=True)
    try:
        if options.platform == "windows":
            windows(workspace)
        elif sys.platform == "darwin":
            macos()
        else:
            unix()
    finally:
        print("::endgroup::", flush=True)
    # Run the Native Command
    command = ["zstd", "--version"]
    subprocess.run(command, check=True, stdout=sys.stderr, creationflags=spawn_flags())
    print("::group::" + "Project Bootstrap", flush=True)
    try:
        shell = ["pwsh", "-NoProfile", "-NonInteractive", "-Command"] if os.name == "nt" else ["bash", "-eo", "pipefail", "-c"]
        for command in json.loads(os.environ.get("SETUP_BOOTSTRAP", "[]")):
            # Run the Native Command
            command = [*shell, command]
            subprocess.run(command, check=True, stdout=sys.stderr, creationflags=spawn_flags())
    finally:
        print("::endgroup::", flush=True)


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    if "--emit-shell" in sys.argv:
        previous = dict(os.environ)
        with contextlib.redirect_stdout(sys.stderr):
            main()
        exported = {name: value for name, value in os.environ.items() if previous.get(name) != value}
        for name, value in exported.items():
            if os.name == "nt":
                escaped = value.replace("'", "''")
                print(f"$env:{name}='{escaped}'")
            else:
                print(f"export {name}={shlex.quote(value)}")
    else:
        main()
