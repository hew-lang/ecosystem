import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from check_toolchain import matches


class ToolchainTest(unittest.TestCase):
    def test_untagged_build_requires_validation_and_the_pinned_commit(self):
        revision = subprocess.check_output(
            ["git", "-C", ROOT, "rev-parse", "HEAD"], text=True
        ).strip()
        version = "0.14.0"
        for count in (1, 27):
            build = f"hew {version}-dev.{count}+{revision[:10]}"
            self.assertTrue(matches(build, version, ROOT, revision, True))
            self.assertFalse(matches(build, version, ROOT, revision, False))
            self.assertFalse(matches(build, version, ROOT, "0" * 40, True))
            self.assertFalse(matches(build, "0.14.1", ROOT, revision, True))
            self.assertFalse(matches(build + ".dirty", version, ROOT, revision, True))

    def test_tagged_version_keeps_prerelease_and_ignores_build_suffix(self):
        for candidate in (True, False):
            self.assertTrue(matches("hew 0.14.0+meta", "0.14.0", ROOT, "", candidate))
            self.assertFalse(matches("hew 0.14.0-rc1", "0.14.0", ROOT, "", candidate))
