"""Exercise the package minimum compiler check on small repositories."""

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

README = "Each package's source requires Hew 0.10.0 or later.\n"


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

    def test_minimum_accepts_current_and_newer_compilers(self):
        for version in ("0.10.0", "0.10.0-rc1", "0.14.0", "0.20.0+build.2"):
            with self.subTest(version=version):
                root = self.repository([">=0.10.0"] * 2, hew_version=version)
                (root / "hew.toml").write_text(
                    '[workspace]\nmembers = ["pkg0", "pkg1"]\n'
                )
                subprocess.run(["git", "-C", str(root), "add", "hew.toml"], check=True)
                self.assertEqual(check_compat.problems(root), [])

    def test_differing_minimums_are_reported(self):
        root = self.repository([">=0.10.0", ">=0.10.0", ">=0.11.0"])
        [problem] = check_compat.problems(root)
        self.assertIn("packages declare different Hew minimums", problem)
        self.assertIn("0.11.0 in pkg2/hew.toml", problem)

    def test_pinned_toolchain_below_minimum_is_reported(self):
        root = self.repository([">=0.10.0"], hew_version="0.9.9")
        self.assertEqual(
            check_compat.problems(root),
            ["toolchain.env HEW_VERSION=0.9.9 is below Hew 0.10.0"],
        )

    def test_package_cannot_silently_omit_or_cap_the_minimum(self):
        root = self.repository([">=0.10.0", ">=0.10.0, <0.14.0", "0.10.0"])
        (root / "pkg2/hew.toml").write_text('[package]\nname = "p2"\n')
        problems = check_compat.problems(root)
        self.assertEqual(len(problems), 2)
        self.assertIn("pkg1/hew.toml", problems[0])
        self.assertIn("pkg2/hew.toml", problems[1])

    def test_readme_that_disagrees_is_reported(self):
        root = self.repository([">=0.11.0"])
        self.assertEqual(
            check_compat.problems(root),
            ["README.md must say the source requires Hew 0.11.0 or later."],
        )


if __name__ == "__main__":
    unittest.main()
