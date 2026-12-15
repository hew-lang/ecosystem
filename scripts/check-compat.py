#!/usr/bin/env python3
"""Check the source compiler minimum against the README and toolchain pin."""

from __future__ import annotations

import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VERSION = r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"
MINIMUM = re.compile(rf">=({VERSION})")
PIN = re.compile(rf"^HEW_VERSION=({VERSION})(?:[-+][\w.+-]+)?$", re.MULTILINE)
README_SENTENCE = re.compile(rf"source requires Hew ({VERSION}) or later\.")


def problems(root: Path) -> list[str]:
    found: list[str] = []
    listing = subprocess.check_output(
        ["git", "-C", str(root), "ls-files", "-z", "*hew.toml"], text=True
    )
    minimums: dict[str, list[str]] = {}
    for name in listing.rstrip("\0").split("\0"):
        if not name:
            continue
        manifest = tomllib.loads((root / name).read_text())
        if "package" not in manifest:
            continue
        requirement = manifest["package"].get("hew")
        match = MINIMUM.fullmatch(str(requirement))
        if not match:
            found.append(f'{name} must declare a source minimum with hew = ">=X.Y.Z"')
            continue
        minimums.setdefault(match.group(1), []).append(name)
    if not minimums:
        return found or ["no hew.toml declares a source compiler minimum"]
    if len(minimums) > 1:
        detail = ", ".join(
            f"{version} in {', '.join(names)}"
            for version, names in sorted(minimums.items())
        )
        return [*found, f"packages declare different Hew minimums: {detail}"]

    minimum = next(iter(minimums))
    pinned = PIN.search((root / "toolchain.env").read_text())
    if not pinned:
        found.append("toolchain.env has no valid HEW_VERSION")
    elif tuple(map(int, pinned.group(1).split("."))) < tuple(
        map(int, minimum.split("."))
    ):
        found.append(
            f"toolchain.env HEW_VERSION={pinned.group(1)} is below Hew {minimum}"
        )

    sentence = README_SENTENCE.search((root / "README.md").read_text())
    if not sentence or sentence.group(1) != minimum:
        found.append(f"README.md must say the source requires Hew {minimum} or later.")
    return found


if __name__ == "__main__":
    issues = problems(ROOT)
    for issue in issues:
        print(f"error: {issue}", file=sys.stderr)
    sys.exit(bool(issues))
