#!/usr/bin/env python3
"""Check the packages' compiler range against the README and toolchain pin."""

from __future__ import annotations

import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VERSION = r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"
RANGE = re.compile(rf">=({VERSION}), <({VERSION})")
PIN = re.compile(rf"^HEW_VERSION=({VERSION})(?:[-+][\w.+-]+)?$", re.MULTILINE)
README_SENTENCE = re.compile(
    rf"source requires Hew ({VERSION})\s+or\s+later,\s+before\s+({VERSION})\."
)


def problems(root: Path) -> list[str]:
    found: list[str] = []
    listing = subprocess.check_output(
        ["git", "-C", str(root), "ls-files", "-z", "*hew.toml"], text=True
    )
    ranges: dict[tuple[str, str], list[str]] = {}
    for name in listing.rstrip("\0").split("\0"):
        if not name:
            continue
        manifest = tomllib.loads((root / name).read_text())
        if "package" not in manifest:
            continue
        requirement = manifest["package"].get("hew")
        match = RANGE.fullmatch(str(requirement))
        if not match:
            found.append(
                f'{name} must declare its compilers with hew = ">=X.Y.Z, <X.Y.Z"'
            )
            continue
        ranges.setdefault((match.group(1), match.group(2)), []).append(name)
    if not ranges:
        return found or ["no hew.toml declares a compiler range"]
    if len(ranges) > 1:
        detail = ", ".join(
            f">={low}, <{high} in {', '.join(names)}"
            for (low, high), names in sorted(ranges.items())
        )
        return [*found, f"packages declare different Hew ranges: {detail}"]

    minimum, limit = next(iter(ranges))
    pinned = PIN.search((root / "toolchain.env").read_text())
    if not pinned:
        found.append("toolchain.env has no valid HEW_VERSION")
    else:
        pin = tuple(map(int, pinned.group(1).split(".")))
        if pin < tuple(map(int, minimum.split("."))):
            found.append(
                f"toolchain.env HEW_VERSION={pinned.group(1)} is below Hew {minimum}"
            )
        # A 0.x release may break source, so only the pinned series is proved.
        following = f"0.{pin[1] + 1}.0" if pin[0] == 0 else f"{pin[0] + 1}.0.0"
        if limit != following:
            found.append(
                f"the packages stop before Hew {limit}, but the checks with "
                f"{pinned.group(1)} cover every release before {following}"
            )

    sentence = README_SENTENCE.search((root / "README.md").read_text())
    if not sentence or sentence.groups() != (minimum, limit):
        found.append(
            f"README.md must say the source requires Hew {minimum} or later, "
            f"before {limit}."
        )
    return found


if __name__ == "__main__":
    issues = problems(ROOT)
    for issue in issues:
        print(f"error: {issue}", file=sys.stderr)
    sys.exit(bool(issues))
