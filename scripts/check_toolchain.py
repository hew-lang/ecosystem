"""Verify the compiler built from the clean, pinned Hew checkout."""

import argparse
import re
import subprocess
from pathlib import Path


def matches(actual: str, version: str, source: Path, revision: str, candidate: bool) -> bool:
    expected = f"hew {version.split('+')[0]}"
    if actual.split("+")[0] == expected:
        return True
    # The development count depends on the history visible to git describe.
    # Only validation accepts an untagged build, and only at this exact commit.
    if not candidate:
        return False
    match = re.fullmatch(re.escape(expected) + r"-dev\.[0-9]+\+([0-9a-f]{7,40})", actual)
    if not match:
        return False
    commit = subprocess.run(
        ["git", "-C", source, "rev-parse", "--verify", "--quiet", match[1]],
        capture_output=True,
        text=True,
    )
    return commit.returncode == 0 and commit.stdout.strip() == revision


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler")
    parser.add_argument("source", type=Path)
    parser.add_argument("revision")
    parser.add_argument("version")
    parser.add_argument("--candidate", action="store_true")
    args = parser.parse_args()
    actual = subprocess.check_output([args.compiler, "--version"], text=True).strip()
    if not matches(actual, args.version, args.source, args.revision, args.candidate):
        raise SystemExit(
            f"toolchain version mismatch\nexpected: hew {args.version} at {args.revision}\n"
            f"actual: {actual}"
        )
