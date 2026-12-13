"""Exercise the package compatibility-range check on small repositories."""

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

README = "Each `hew.toml` declares support for Hew 0.10 through 0.12.\n"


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

    def test_consistent_range_passes(self):
        root = self.repository([">=0.10.0, <0.13.0"] * 2)
        self.assertEqual(check_compat.problems(root), [])

    def test_private_fields_require_the_floor_and_common_ceiling(self):
        readme = README + "Choices and repair require Hew 0.11.2 or later.\n"
        root = self.repository([">=0.10.0, <0.13.0"], readme=readme)
        for name in ("choices", "repair"):
            package = root / name
            package.mkdir()
            (package / "hew.toml").write_text('hew = ">=0.11.2, <0.13.0"\n')
            subprocess.run(["git", "-C", str(root), "add", name], check=True)
        self.assertEqual(check_compat.problems(root), [])
        (root / "toolchain.env").write_text("HEW_VERSION=0.11.1\n")
        [error] = check_compat.problems(root)
        self.assertIn("predates private fields", error)
        (root / "toolchain.env").write_text("HEW_VERSION=0.12.0\n")
        for invalid in (">=0.10.0, <0.13.0", ">=0.11.2, <0.14.0"):
            (root / "repair/hew.toml").write_text(f'hew = "{invalid}"\n')
            [error] = check_compat.problems(root)
            self.assertIn("repair/hew.toml must declare", error)

    def test_differing_ranges_are_reported(self):
        root = self.repository(
            [">=0.10.0, <0.13.0", ">=0.10.0, <0.13.0", ">=0.10.0, <0.12.0"]
        )
        [problem] = check_compat.problems(root)
        self.assertIn("packages declare different hew ranges", problem)
        self.assertIn('">=0.10.0, <0.12.0" in pkg2/hew.toml', problem)

    def test_pinned_toolchain_outside_range_is_reported(self):
        root = self.repository([">=0.10.0, <0.13.0"], hew_version="0.13.0")
        self.assertEqual(
            check_compat.problems(root),
            ['toolchain.env HEW_VERSION=0.13.0 is outside hew = ">=0.10.0, <0.13.0"'],
        )

    def test_readme_that_disagrees_is_reported(self):
        root = self.repository([">=0.10.0, <0.14.0"])
        self.assertEqual(
            check_compat.problems(root),
            [
                'README.md says Hew 0.10 through 0.12, but hew = ">=0.10.0, <0.14.0" means 0.10 through 0.13'
            ],
        )


if __name__ == "__main__":
    unittest.main()
