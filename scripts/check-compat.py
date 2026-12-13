#!/usr/bin/env python3
"""Check that the packages' Hew range is stated once and consistently.

Packages share a default range and an upper bound. Two packages need private
fields and declare a later minimum. All ranges must admit
HEW_VERSION from toolchain.env, and the README sentence for the default must
match: `>=0.A.0, <0.B.0` reads "Hew 0.A through 0.(B-1)".
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PRIVATE_FIELDS = {"choices/hew.toml", "repair/hew.toml"}
PRIVATE_MIN = "0.11.2"
RANGE = re.compile(r'^hew\s*=\s*"([^"]+)"', re.MULTILINE)
SERIES_RANGE = re.compile(r"^>=0\.(\d+)\.0,\s*<0\.(\d+)\.0$")
README_SENTENCE = re.compile(r"declares support for Hew (0\.\d+) through (0\.\d+)\.")


def version_tuple(text: str) -> tuple[int, int, int]:
    match = re.match(r"^(\d+)\.(\d+)\.(\d+)", text)
    if not match:
        raise ValueError(f"not a version: {text}")
    return tuple(int(part) for part in match.groups())  # type: ignore[return-value]


def admits(version: str, range_text: str) -> bool:
    value = version_tuple(version)
    for comparator in range_text.split(","):
        match = re.match(r"^\s*(>=|<=|>|<|=)?\s*(\S+)\s*$", comparator)
        if not match:
            raise ValueError(f"unsupported range: {range_text}")
        bound = version_tuple(match.group(2))
        operator = match.group(1) or "="
        if not {
            ">=": value >= bound,
            ">": value > bound,
            "<=": value <= bound,
            "<": value < bound,
            "=": value == bound,
        }[operator]:
            return False
    return True


def problems(root: Path) -> list[str]:
    found: list[str] = []
    listing = subprocess.run(
        ["git", "-C", str(root), "ls-files", "*hew.toml"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split()
    ranges: dict[str, list[str]] = {}
    private_ranges: dict[str, str] = {}
    for name in listing:
        match = RANGE.search((root / name).read_text())
        if name in PRIVATE_FIELDS:
            private_ranges[name] = match.group(1) if match else ""
        elif match:
            ranges.setdefault(match.group(1), []).append(name)
    if not ranges:
        return ["no hew.toml declares a hew range"]
    if len(ranges) > 1:
        detail = "; ".join(
            f'"{value}" in {", ".join(names)}'
            for value, names in sorted(ranges.items())
        )
        found.append(f"packages declare different hew ranges: {detail}")
    range_text = max(ranges, key=lambda value: len(ranges[value]))

    # Keep the common ceiling and check the field-privacy floor independently.
    upper = range_text.partition(", ")[2]
    required = f">={PRIVATE_MIN}, {upper}"
    for name, declared in private_ranges.items():
        if declared != required:
            found.append(f'{name} must declare hew = "{required}" for private fields')

    toolchain = (root / "toolchain.env").read_text()
    pinned = re.search(r"^HEW_VERSION=(\S+)", toolchain, re.MULTILINE)
    if not pinned:
        found.append("toolchain.env has no HEW_VERSION")
    elif not admits(pinned.group(1), range_text):
        found.append(
            f'toolchain.env HEW_VERSION={pinned.group(1)} is outside hew = "{range_text}"'
        )
    elif private_ranges and version_tuple(pinned.group(1)) < version_tuple(PRIVATE_MIN):
        found.append(f"HEW_VERSION={pinned.group(1)} predates private fields in {PRIVATE_MIN}")

    series = SERIES_RANGE.match(range_text)
    readme = (root / "README.md").read_text()
    if private_ranges and f"Choices and repair require Hew {PRIVATE_MIN} or later" not in readme:
        found.append("README.md must state the minimum for choices and repair")
    sentence = README_SENTENCE.search(readme)
    if not sentence:
        found.append(
            'README.md does not say "declares support for Hew 0.A through 0.B."'
        )
    elif not series:
        found.append(
            f'hew = "{range_text}" is not a ">=0.A.0, <0.B.0" range the README can state'
        )
    else:
        stated = (sentence.group(1), sentence.group(2))
        expected = (f"0.{series.group(1)}", f"0.{int(series.group(2)) - 1}")
        if stated != expected:
            found.append(
                f"README.md says Hew {stated[0]} through {stated[1]}, "
                f'but hew = "{range_text}" means {expected[0]} through {expected[1]}'
            )
    return found


def main() -> int:
    found = problems(ROOT)
    for problem in found:
        print(f"error: {problem}", file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
