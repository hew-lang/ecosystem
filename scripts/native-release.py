#!/usr/bin/env python3
"""Publish or qualify signed native attachments with an official Hew SDK."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
HOSTS = {
    "x86_64": {
        "runner": "ubuntu-24.04",
        "target": "x86_64-unknown-linux-gnu",
        "archive": "linux-x86_64",
    },
    "aarch64": {
        "runner": "ubuntu-24.04-arm",
        "target": "aarch64-unknown-linux-gnu",
        "archive": "linux-aarch64",
    },
}
# `make compiler-package` writes hew.compiler here from a Hew release. Its source
# is part of Hew and is not kept in this repository.
COMPILER = ".tooling/compiler"
SYSTEM = {
    "image/magick": "ImageMagick 7 (MagickWand), its delegates and development headers",
}


def packages(root=None):
    root = root or ROOT
    result = {}
    for path in sorted([*root.glob("*/hew.toml"), *root.glob("*/*/hew.toml")]):
        relative = path.parent.relative_to(root).as_posix()
        if relative.startswith("hew/"):
            continue
        manifest = tomllib.loads(path.read_text())
        if manifest.get("native", {}).get("crate"):
            result[relative] = manifest["package"]
    compiler = root / COMPILER / "hew.toml"
    if compiler.is_file():
        result[COMPILER] = tomllib.loads(compiler.read_text())["package"]
    return result


def selected(value, available):
    names = list(available) if value == "all" else value.replace(",", " ").split()
    if not names or len(set(names)) != len(names) or set(names) - set(available):
        raise ValueError(
            "Select all or unique native package paths: " + ", ".join(available)
        )
    return names


def run(args, **kwargs):
    subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def cohort_context(args):
    sdk = args.sdk.resolve()
    hew = sdk / "bin/hew"
    version = subprocess.check_output([str(hew), "--version"], text=True).strip()
    if version != f"hew {args.version}":
        raise ValueError(
            f"Official SDK version mismatch: expected hew {args.version}, got {version}"
        )
    machine = {"arm64": "aarch64", "amd64": "x86_64"}.get(
        platform.machine(), platform.machine()
    )
    if platform.system() != "Linux" or machine != args.host:
        raise ValueError("Native releases must build on their selected Linux host")
    available = packages()
    cohort = selected(args.packages, available)
    return hew, available, cohort


def batch(args):
    hew, available, cohort = cohort_context(args)
    args.output.mkdir(parents=True, exist_ok=True)
    # The publisher owns source identity; install owns signature, descriptor and
    # native-cache verification. The adapter consumes their checked lock facts.
    for path in cohort:
        run([hew, "pkg", "publish", "--dry-run"], cwd=ROOT / path)
    results = []

    def record(result):
        results.append(result)
        (args.output / "receipt.json").write_text(
            json.dumps(
                {
                    "sdk_version": args.version,
                    "sdk_archive_sha256": os.environ.get("NATIVE_SDK_CHECKSUM"),
                    "host": args.host,
                    "packages": results,
                },
                indent=2,
            )
            + "\n"
        )

    # Installed sources live outside the checkout where rustup discovers this pin.
    rust_channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())[
        "toolchain"
    ]["channel"]
    with tempfile.TemporaryDirectory(prefix="native-release-") as temporary:
        project = Path(temporary)
        manifest = '[package]\nname = "native_release_probe"\nversion = "0.1.0"\nedition = "2026"\n\n[dependencies]\n'
        manifest += "".join(
            f'{json.dumps(available[path]["name"])} = "={available[path]["version"]}"\n'
            for path in cohort
        )
        (project / "hew.toml").write_text(manifest)
        run(
            [hew, "pkg", "install"],
            cwd=project,
            env=os.environ | {"HEW_HOME": str(project / "profile")},
        )
        locked = {
            item["name"]: item
            for item in tomllib.loads((project / "hew.lock").read_text())["package"]
        }
        dependencies = set()
        for path in cohort:
            package = available[path]
            native = locked[package["name"]].get("native", [])
            if native:
                if (
                    len(native) != 1
                    or native[0]["identity"]["hew"] != args.version
                    or native[0]["identity"]["target"] != HOSTS[args.host]["target"]
                ):
                    raise ValueError(f"Unexpected verified native identity for {path}")
                record(
                    {"package": path, "state": "verified-existing", "native": native[0]}
                )
                continue
            if args.install_system_deps:
                kind = "magick" if path == "image/magick" else "base"
                if kind not in dependencies:
                    run(["bash", ROOT / "scripts/setup-native-system-deps.sh", kind])
                    dependencies.add(kind)
                    dependencies.add("base")
            elif path in SYSTEM:
                run(["pkg-config", "--atleast-version=7", "MagickWand"])
            archive = (
                args.output.resolve()
                / f"{package['name']}-{args.version}-{args.host}.tar.zst"
            )
            run(
                [
                    hew,
                    "pkg",
                    "native",
                    "build",
                    "--target",
                    HOSTS[args.host]["target"],
                    "--output",
                    archive,
                ],
                # Native descriptors bind to the original registry archive. Its
                # compressed bytes need not match a fresh pack of the same tree.
                cwd=project.joinpath(".hew", "packages", *package["name"].split(".")),
                env=os.environ | {"RUSTUP_TOOLCHAIN": rust_channel},
            )
            state = "built"
            if args.publish:
                run(
                    [
                        hew,
                        "pkg",
                        "publish",
                        "--auth",
                        "github-actions",
                        "--native-archive",
                        archive,
                    ],
                    cwd=ROOT / path,
                )
                state = "published"
            record(
                {
                    "package": path,
                    "state": state,
                    "archive": str(archive),
                    "sha256": hashlib.sha256(archive.read_bytes()).hexdigest(),
                    "system_dependencies": SYSTEM.get(path),
                }
            )


def qualify(args):
    hew, available, cohort = cohort_context(args)
    args.output.mkdir(parents=True, exist_ok=True)
    results = []
    for path in cohort:
        package = available[path]
        output = args.output.resolve() / path
        output.mkdir(parents=True, exist_ok=True)
        result = {"package": path, "version": package["version"], "state": "failed"}
        # Each package gets a fresh signed registry install. Remove its native
        # archives after execution so a cohort does not retain duplicate caches.
        with tempfile.TemporaryDirectory(prefix="native-consumer-") as temporary:
            project = Path(temporary)
            (project / "tmp").mkdir()
            environment = os.environ | {
                "PATH": "/usr/bin:/bin",
                "HEW_HOME": str(project / "profile"),
                "TMPDIR": str(project / "tmp"),
            }
            if path == COMPILER:
                environment["HEW_TEST_INSTALLED"] = str(hew)
            for variable in ("CARGO", "RUSTC", "RUSTUP_TOOLCHAIN"):
                environment.pop(variable, None)
            tools = {
                tool: shutil.which(tool, path=environment["PATH"])
                for tool in ("cargo", "rustc")
            }
            if any(tools.values()):
                raise ValueError("Consumer PATH must not provide Cargo or rustc")
            result["consumer_tools"] = tools
            (project / "hew.toml").write_text(
                '[package]\nname="native_consumer_probe"\nversion="0.1.0"\n'
                'edition="2026"\n\n[dependencies]\n'
                + json.dumps(package["name"])
                + " = "
                + json.dumps("=" + package["version"])
                + "\n"
            )
            try:
                result["phase"] = "install"
                with (output / "install.log").open("w") as log:
                    run(
                        [hew, "pkg", "install"],
                        cwd=project,
                        env=environment,
                        stdout=log,
                        stderr=subprocess.STDOUT,
                    )
                shutil.copyfile(project / "hew.lock", output / "hew.lock")
                locked = next(
                    item
                    for item in tomllib.loads((project / "hew.lock").read_text())[
                        "package"
                    ]
                    if item["name"] == package["name"]
                )
                native = locked.get("native", [])
                result["native"] = native
                result["phase"] = "identity"
                if (
                    len(native) != 1
                    or native[0]["identity"]["hew"] != args.version
                    or native[0]["identity"]["target"] != HOSTS[args.host]["target"]
                ):
                    raise ValueError(
                        "Install did not verify the selected native attachment"
                    )
                paths = []
                sources = {}
                for directory in ("tests", "examples"):
                    source = ROOT / path / directory
                    if source.is_dir():
                        shutil.copytree(source, project / directory)
                        paths.append(directory)
                        for file in sorted(source.rglob("*.hew")):
                            sources[str(file.relative_to(ROOT / path))] = (
                                hashlib.sha256(file.read_bytes()).hexdigest()
                            )
                if not paths:
                    raise ValueError("Package has no maintained tests or examples")
                result["sources"] = sources
                result["phase"] = "execution"
                with (
                    (output / "tests.jsonl").open("w") as stdout,
                    (output / "tests.stderr").open("w") as stderr,
                ):
                    completed = subprocess.run(
                        [
                            str(hew),
                            "test",
                            "--format",
                            "json",
                            "--jobs",
                            "1",
                            "--timeout",
                            "30s",
                            *paths,
                        ],
                        cwd=project,
                        env=environment,
                        stdout=stdout,
                        stderr=stderr,
                        check=False,
                    )
                result["exit_code"] = completed.returncode
                events = [
                    json.loads(line)
                    for line in (output / "tests.jsonl").read_text().splitlines()
                ]
                summary = next(
                    (
                        event
                        for event in reversed(events)
                        if event.get("event") == "run_finished"
                    ),
                    None,
                )
                result["summary"] = summary
                if (
                    completed.returncode == 0
                    and summary
                    and summary["passed"] > 0
                    and summary["failed"] == 0
                    and summary["ignored"] == 0
                ):
                    result["state"] = "passed"
            except (
                OSError,
                subprocess.CalledProcessError,
                ValueError,
                KeyError,
                StopIteration,
            ) as error:
                result["error"] = str(error)
        results.append(result)
        (args.output / "receipt.json").write_text(
            json.dumps(
                {
                    "sdk_version": args.version,
                    "sdk_archive_sha256": os.environ.get("NATIVE_SDK_CHECKSUM"),
                    "source_revision": os.environ.get("GITHUB_SHA"),
                    "host": args.host,
                    "packages": results,
                },
                indent=2,
            )
            + "\n"
        )
        print(f"{path}: {result['state']} ({result['phase']})", flush=True)
    return all(result["state"] == "passed" for result in results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    plan = sub.add_parser("plan")
    plan.add_argument("--packages", default="all")
    plan.add_argument("--hosts", choices=[*HOSTS, "both"], default="both")
    plan.add_argument("--github-output", type=Path)
    for command in ("batch", "qualify"):
        command_parser = sub.add_parser(command)
        command_parser.add_argument("--packages", required=True)
        command_parser.add_argument("--host", choices=HOSTS, required=True)
        command_parser.add_argument("--sdk", type=Path, required=True)
        command_parser.add_argument("--version", required=True)
        command_parser.add_argument("--output", type=Path, required=True)
        if command == "batch":
            command_parser.add_argument("--publish", action="store_true")
            command_parser.add_argument("--install-system-deps", action="store_true")
    args = parser.parse_args()
    if args.command == "qualify":
        raise SystemExit(0 if qualify(args) else 1)
    if args.command == "batch":
        batch(args)
        return
    available = packages()
    cohort = selected(args.packages, available)
    matrix = {
        "include": [
            dict(host=host, **HOSTS[host])
            for host in (HOSTS if args.hosts == "both" else [args.hosts])
        ]
    }
    print(
        json.dumps(
            {
                "matrix": matrix,
                "packages": [
                    {
                        "path": path,
                        "name": available[path]["name"],
                        "system_dependencies": SYSTEM.get(path),
                    }
                    for path in cohort
                ],
            },
            indent=2,
        )
    )
    if args.github_output:
        with args.github_output.open("a") as output:
            output.write("matrix=" + json.dumps(matrix) + "\n")


if __name__ == "__main__":
    main()
