"""Exercise the package compiler range check on small repositories."""

import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location(
    "check_compat", ROOT / "scripts/check-compat.py"
)
check_compat = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check_compat)

RANGE = ">=0.10.0, <0.13.0"


def readme(minimum, limit):
    return f"Each package's source requires Hew {minimum}\nor later, before {limit}.\n"


README = readme("0.10.0", "0.13.0")


class CheckCompatTest(unittest.TestCase):
    def repository(self, ranges, hew_version="0.12.0", readme=README):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        for index, value in enumerate(ranges):
            package = root / f"pkg{index}"
            package.mkdir()
            (package / "hew.toml").write_text(
                f'[package]\nname = "p{index}"\nhew = "{value}"\n'
            )
        (root / "toolchain.env").write_text(f"HEW_VERSION={hew_version}\n")
        (root / "README.md").write_text(readme)
        subprocess.run(["git", "init", "-q", str(root)], check=True)
        subprocess.run(["git", "-C", str(root), "add", "."], check=True)
        return root

    def test_range_accepts_every_compiler_of_the_pinned_series(self):
        for version in ("0.12.0", "0.12.0-rc1", "0.12.4+build.2"):
            with self.subTest(version=version):
                root = self.repository([RANGE] * 2, hew_version=version)
                (root / "hew.toml").write_text(
                    '[workspace]\nmembers = ["pkg0", "pkg1"]\n'
                )
                subprocess.run(["git", "-C", str(root), "add", "hew.toml"], check=True)
                self.assertEqual(check_compat.problems(root), [])

    def test_differing_ranges_are_reported(self):
        root = self.repository([RANGE, RANGE, ">=0.11.0, <0.13.0"])
        [problem] = check_compat.problems(root)
        self.assertIn("packages declare different Hew ranges", problem)
        self.assertIn(">=0.11.0, <0.13.0 in pkg2/hew.toml", problem)

    def test_pinned_toolchain_below_minimum_is_reported(self):
        root = self.repository([">=0.12.1, <0.13.0"], readme=readme("0.12.1", "0.13.0"))
        self.assertEqual(
            check_compat.problems(root),
            ["toolchain.env HEW_VERSION=0.12.0 is below Hew 0.12.1"],
        )

    def test_limit_follows_the_pinned_series(self):
        for version, limit in (("0.13.0", "0.14.0"), ("0.11.0", "0.12.0"), ("1.2.0", "2.0.0")):
            with self.subTest(version=version):
                root = self.repository([RANGE], hew_version=version)
                [problem] = check_compat.problems(root)
                self.assertIn(f"before {limit}", problem)

    def test_package_cannot_silently_omit_an_end_of_the_range(self):
        root = self.repository([RANGE, ">=0.10.0", "0.10.0", RANGE])
        (root / "pkg3/hew.toml").write_text('[package]\nname = "p3"\n')
        problems = check_compat.problems(root)
        self.assertEqual(len(problems), 3)
        for index, problem in enumerate(problems, start=1):
            self.assertIn(f"pkg{index}/hew.toml", problem)

    def test_readme_that_disagrees_is_reported(self):
        root = self.repository([">=0.11.0, <0.13.0"])
        self.assertEqual(
            check_compat.problems(root),
            ["README.md must say the source requires Hew 0.11.0 or later, before 0.13.0."],
        )


if __name__ == "__main__":
    unittest.main()
