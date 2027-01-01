"""Exercise cohort selection and existing CLI boundaries without registry writes."""

import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location(
    "native_release", ROOT / "scripts/native-release.py"
)
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)

FAKE_HEW = """#!/usr/bin/env python3
import json,os,pathlib,sys,tomllib
args=sys.argv[1:]
with open(os.environ['FAKE_LOG'],'a') as log: log.write(json.dumps(args)+'\\n')
if args==['--version']:
 print('hew '+os.environ.get('FAKE_VERSION','0.6.4'));sys.exit(0)
if args==['pkg','publish','--dry-run'] and os.environ.get('FAKE_SOURCE_CHANGED'):
 sys.exit(1)
if args==['pkg','install']:
 if os.environ.get('FAKE_INSTALL_FAILED'):sys.exit(1)
 deps=tomllib.loads(pathlib.Path('hew.toml').read_text())['dependencies']
 text=''
 for name in deps:
  installed=pathlib.Path(".hew", "packages", *name.split("."))
  installed.mkdir(parents=True)
  (installed/"verified-test-source").write_text(name)
  text+='[[package]]\\nname='+json.dumps(name)+'\\nversion="0.4.0"\\n'
  if os.environ.get('FAKE_EXISTING'):
   text+='[[package.native]]\\nsource_checksum="sha256:source"\\nchecksum="sha256:archive"\\n[package.native.identity]\\nhew="0.6.4"\\ntarget='+json.dumps(os.environ.get('FAKE_TARGET','x86_64-unknown-linux-gnu'))+'\\nrustc_release="1.96.0"\\nrustc_host="x86_64-unknown-linux-gnu"\\n'
 pathlib.Path('hew.lock').write_text(text)
if args and args[0]=='test':
 print(json.dumps({'event':'run_finished',**json.loads(os.environ.get('FAKE_SUMMARY','{"passed":1,"failed":0,"ignored":0}'))}))
 if os.environ.get('FAKE_TEST_FAILED_PACKAGE') in tomllib.loads(pathlib.Path('hew.toml').read_text())['dependencies']:
  sys.exit(1)
if args[:3]==['pkg','native','build']:
 if os.environ.get('RUSTUP_TOOLCHAIN') != '1.96.0':
  sys.exit('native build lost the checkout toolchain pin')
 if not pathlib.Path('verified-test-source').is_file():
  sys.exit('must build native attachments from their installed registry package')
 pathlib.Path(args[args.index('--output')+1]).write_bytes(b'native archive')
"""


class NativeRelease(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        (self.root / "rust-toolchain.toml").write_text(
            '[toolchain]\nchannel = "1.96.0"\n'
        )
        for path in ["net/http", "image/magick"]:
            directory = self.root / path
            directory.mkdir(parents=True)
            (directory / "hew.toml").write_text(
                '[package]\nname="hew.'
                + path.replace("/", ".")
                + '"\nversion="0.4.0"\n[native]\ncrate="."\n'
            )
        self.sdk = self.root / "sdk"
        (self.sdk / "bin").mkdir(parents=True)
        (self.sdk / "bin/hew").write_text(FAKE_HEW)
        (self.sdk / "bin/hew").chmod(0o755)
        self.log = self.root / "calls.jsonl"
        self.args = argparse.Namespace(
            sdk=self.sdk,
            version="0.6.4",
            host="x86_64",
            packages="net/http",
            output=self.root / "output",
            publish=True,
            install_system_deps=False,
            archives=None,
        )
        self.environment = {"FAKE_LOG": str(self.log)}

    def execute(self, command="batch"):
        with (
            patch.object(release, "ROOT", self.root),
            patch.dict(os.environ, self.environment),
            patch.object(
                release.platform,
                "machine",
                return_value=self.environment.get("FAKE_MACHINE", "x86_64"),
            ),
            patch.object(
                release.platform,
                "system",
                return_value=self.environment.get("FAKE_SYSTEM", "Linux"),
            ),
        ):
            return getattr(release, command)(self.args)

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def prepare_consumers(self):
        for path in ["net/http", "image/magick"]:
            source = self.root / path / "examples"
            source.mkdir()
            (source / "basic.hew").write_text("#[test] fn executes() {}\n")
        self.environment["FAKE_EXISTING"] = "1"

    def test_qualifier_installs_and_executes_without_build_tools(self):
        self.prepare_consumers()
        self.assertTrue(self.execute("qualify"))
        receipt = json.loads((self.args.output / "receipt.json").read_text())
        package = receipt["packages"][0]
        self.assertEqual(package["state"], "passed")
        self.assertEqual(package["consumer_tools"], {"cargo": None, "rustc": None})
        self.assertEqual(package["summary"]["passed"], 1)
        self.assertIn("examples/basic.hew", package["sources"])
        self.assertFalse(
            any(
                args[:3] == ["pkg", "native", "build"] or "--auth" in args
                for args in self.calls()
            )
        )

    def test_qualifier_collects_failure_and_continues_cohort(self):
        self.prepare_consumers()
        self.args.packages = "net/http image/magick"
        self.environment["FAKE_TEST_FAILED_PACKAGE"] = "hew.net.http"
        self.assertFalse(self.execute("qualify"))
        receipt = json.loads((self.args.output / "receipt.json").read_text())
        self.assertEqual(
            [package["state"] for package in receipt["packages"]], ["failed", "passed"]
        )

    def test_qualifier_rejects_empty_skipped_and_failed_test_summaries(self):
        self.prepare_consumers()
        for summary in [
            dict(passed=0, failed=0, ignored=0),
            dict(passed=1, failed=0, ignored=1),
            dict(passed=1, failed=1, ignored=0),
        ]:
            with self.subTest(summary=summary):
                self.environment["FAKE_SUMMARY"] = json.dumps(summary)
                self.assertFalse(self.execute("qualify"))

    def test_manifest_inventory_and_selection_cover_all_native_packages(self):
        available = release.packages(self.root)
        self.assertEqual(set(available), {"net/http", "image/magick"})
        self.assertEqual(set(release.selected("all", available)), set(available))
        self.assertEqual(
            release.selected("net/http,image/magick", available),
            ["net/http", "image/magick"],
        )
        for invalid in ["unknown", "net/http net/http", ""]:
            with self.assertRaises(ValueError):
                release.selected(invalid, available)
        self.assertIn("ImageMagick 7", release.SYSTEM["image/magick"])
        self.assertEqual(release.HOSTS["aarch64"]["runner"], "ubuntu-24.04-arm")

    def test_verified_existing_signed_attachment_skips_build_and_publish(self):
        self.args.packages = "all"
        self.environment["FAKE_EXISTING"] = "1"
        self.execute()
        self.assertFalse(
            any(
                args[:3] == ["pkg", "native", "build"] or "--auth" in args
                for args in self.calls()
            )
        )
        receipt = json.loads((self.args.output / "receipt.json").read_text())
        self.assertEqual(
            [p["state"] for p in receipt["packages"]], ["verified-existing"] * 2
        )

    def test_missing_attachment_builds_and_publishes_with_existing_cli(self):
        self.execute()
        calls = self.calls()
        build = next(args for args in calls if args[:3] == ["pkg", "native", "build"])
        self.assertIn("x86_64-unknown-linux-gnu", build)
        publish = next(args for args in calls if "--auth" in args)
        self.assertEqual(publish[:4], ["pkg", "publish", "--auth", "github-actions"])
        self.assertIn(build[-1], publish)

    def test_aarch64_uses_the_native_arm_runner_target(self):
        self.args.host = "aarch64"
        self.environment["FAKE_MACHINE"] = "aarch64"
        self.execute()
        build = next(
            args for args in self.calls() if args[:3] == ["pkg", "native", "build"]
        )
        self.assertIn("aarch64-unknown-linux-gnu", build)

    def test_macos_builds_natively_and_leaves_out_system_libraries(self):
        self.args.host, self.args.packages = "macos-aarch64", "all"
        self.environment |= {"FAKE_MACHINE": "arm64", "FAKE_SYSTEM": "Darwin"}
        self.execute()
        builds = [a for a in self.calls() if a[:3] == ["pkg", "native", "build"]]
        self.assertEqual(len(builds), 1)
        self.assertIn("aarch64-apple-darwin", builds[0])

    def test_wrong_system_refuses_to_build(self):
        self.args.host = "aarch64"
        self.environment |= {"FAKE_MACHINE": "aarch64", "FAKE_SYSTEM": "Darwin"}
        with self.assertRaisesRegex(ValueError, "selected host"):
            self.execute()

    def test_prepared_archives_are_published_without_a_build(self):
        self.args.archives = self.root / "prepared"
        self.args.archives.mkdir()
        with self.assertRaisesRegex(ValueError, "No prepared"):
            self.execute()
        name = "hew.net.http-0.6.4-x86_64.tar.zst"
        (self.args.archives / name).write_bytes(b"prepared")
        self.execute()
        self.assertEqual((self.args.output / name).read_bytes(), b"prepared")
        calls = self.calls()
        self.assertFalse(any(a[:3] == ["pkg", "native", "build"] for a in calls))
        self.assertTrue(any("--native-archive" in a for a in calls))

    def test_service_packages_only_link_where_no_service_runs(self):
        self.prepare_consumers()
        self.args.host = "macos-aarch64"
        self.environment |= {
            "FAKE_MACHINE": "arm64",
            "FAKE_SYSTEM": "Darwin",
            "FAKE_TARGET": "aarch64-apple-darwin",
        }
        with patch.object(release, "SERVICES", {"net/http"}):
            self.assertTrue(self.execute("qualify"))
        receipt = json.loads((self.args.output / "receipt.json").read_text())
        self.assertEqual(receipt["packages"][0]["state"], "linked")
        self.assertTrue(any(args[0] == "build" for args in self.calls()))
        self.assertFalse(any(args[0] == "test" for args in self.calls()))

    def test_build_only_has_no_publication_effect(self):
        self.args.publish = False
        self.execute()
        self.assertFalse(any("--auth" in args for args in self.calls()))

    def test_wrong_official_version_refuses_before_registry_or_build(self):
        self.environment["FAKE_VERSION"] = "0.6.3"
        with self.assertRaisesRegex(ValueError, "version mismatch"):
            self.execute()
        self.assertEqual(self.calls(), [["--version"]])

    def test_failed_signature_install_or_changed_source_never_builds(self):
        for flag in ["FAKE_INSTALL_FAILED", "FAKE_SOURCE_CHANGED"]:
            with self.subTest(flag=flag):
                self.environment = {"FAKE_LOG": str(self.log), flag: "1"}
                with self.assertRaises(subprocess.CalledProcessError):
                    self.execute()
                self.assertFalse(
                    any(args[:3] == ["pkg", "native", "build"] for args in self.calls())
                )

    def test_wrong_verified_identity_is_not_a_skip(self):
        self.environment |= {
            "FAKE_EXISTING": "1",
            "FAKE_TARGET": "aarch64-unknown-linux-gnu",
        }
        with self.assertRaisesRegex(ValueError, "identity"):
            self.execute()
        self.assertFalse(
            any(args[:3] == ["pkg", "native", "build"] for args in self.calls())
        )


if __name__ == "__main__":
    unittest.main()
