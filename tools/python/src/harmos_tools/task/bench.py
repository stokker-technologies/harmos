# ***
#
# Harmos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Run the Bench Selection."""

# === Imports === #

# Standard Library Imports
import argparse

# Third Party Imports
# Local Imports
from . import execute

# Type Checking Imports

# === Public Exports === #

# === Constants === #


# === Types === #

# === Classes === #

# === Public Functions === #


def run(options: argparse.Namespace, parser: argparse.ArgumentParser) -> int:
    del parser
    extra = ["--refresh-baseline"] if options.refresh_baseline else []
    if options.filter:
        extra += ["--filter", options.filter]
    for tier in [options.tier] if options.tier else ["micro", "system"]:
        execute.task(f"bench:rust:{tier}", *extra)
    return 0


# === Private Functions === #

# === Entry Point === #
