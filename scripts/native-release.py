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
        "system": "Linux",
    },
    "aarch64": {
        "runner": "ubuntu-24.04-arm",
        "target": "aarch64-unknown-linux-gnu",
        "archive": "linux-aarch64",
        "system": "Linux",
    },
    "macos-aarch64": {
        "runner": "macos-15",
        "target": "aarch64-apple-darwin",
        "archive": "darwin-aarch64",
        "system": "Darwin",
    },
    "windows-x86_64": {
        "runner": "windows-2022",
        "target": "x86_64-pc-windows-msvc",
        "archive": "windows-x86_64",
        "system": "Windows",
    },
}
SYSTEM = {
    "image/magick": "ImageMagick 7 (MagickWand), its delegates and development headers",
}
# Packages whose tests and examples need a server from docker-compose.yml, which
# only the Linux runners can start.
SERVICES = {
    "db/mongodb",
    "db/mysql",
    "db/postgres",
    "db/redis",
    "queue/mqtt",
    "queue/nats",
    "storage/s3",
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
    host = HOSTS[args.host]
    hew = sdk / ("bin/hew.exe" if host["system"] == "Windows" else "bin/hew")
    version = subprocess.check_output([str(hew), "--version"], text=True).strip()
    if version != f"hew {args.version}":
        raise ValueError(
            f"Official SDK version mismatch: expected hew {args.version}, got {version}"
        )
    machine = platform.machine().lower()
    machine = {"arm64": "aarch64", "amd64": "x86_64"}.get(machine, machine)
    if platform.system() != host["system"] or machine != host["target"].split("-")[0]:
        raise ValueError("Native releases must build on their selected host")
    available = packages()
    if host["system"] != "Linux":
        available = {path: available[path] for path in available if path not in SYSTEM}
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
            archive = (
                args.output.resolve()
                / f"{package['name']}-{args.version}-{args.host}.tar.zst"
            )
            prepared = args.archives and args.archives.resolve() / archive.name
            if prepared and not prepared.is_file():
                raise ValueError(f"No prepared native archive for {path}")
            if prepared:
                shutil.copyfile(prepared, archive)
            elif args.install_system_deps and HOSTS[args.host]["system"] == "Linux":
                kind = "magick" if path == "image/magick" else "base"
                if kind not in dependencies:
                    run(["bash", ROOT / "scripts/setup-native-system-deps.sh", kind])
                    dependencies.add(kind)
                    dependencies.add("base")
            elif path in SYSTEM:
                run(["pkg-config", "--atleast-version=7", "MagickWand"])
            if not prepared:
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
                    cwd=project.joinpath(
                        ".hew", "packages", *package["name"].split(".")
                    ),
                    env=os.environ | {"RUSTUP_TOOLCHAIN": rust_channel},
                )
            state = "prepared" if prepared else "built"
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


def consumer_path(host):
    """The caller's tools without Cargo and rustc."""
    if HOSTS[host]["system"] != "Windows":
        return "/usr/bin:/bin"
    return os.pathsep.join(
        entry
        for entry in os.environ["PATH"].split(os.pathsep)
        if not any(shutil.which(tool, path=entry) for tool in ("cargo", "rustc"))
    )


def link_examples(hew, project, environment, log):
    """Build every example, which links the attachment, without running it."""
    examples = sorted((project / "examples").rglob("*.hew"))
    for example in examples:
        run(
            [hew, "build", example, "-o", project / "tmp" / "linked-example"],
            cwd=project,
            env=environment,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
    return len(examples)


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
                "PATH": consumer_path(args.host),
                "HEW_HOME": str(project / "profile"),
                "TMPDIR": str(project / "tmp"),
                "TEMP": str(project / "tmp"),
                "TMP": str(project / "tmp"),
            }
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
                if path in SERVICES and HOSTS[args.host]["system"] != "Linux":
                    result["phase"] = "link"
                    with (output / "link.log").open("w") as log:
                        result["linked"] = link_examples(hew, project, environment, log)
                    if result["linked"]:
                        result["state"] = "linked"
                    continue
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
            finally:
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
    return all(result["state"] in {"passed", "linked"} for result in results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    plan = sub.add_parser("plan")
    plan.add_argument("--packages", default="all")
    plan.add_argument("--hosts", choices=[*HOSTS, "linux", "all"], default="all")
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
            command_parser.add_argument(
                "--archives",
                type=Path,
                help="Use archives an earlier batch built, and build nothing",
            )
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
            for host in HOSTS
            if args.hosts in {host, "all"}
            or (args.hosts == "linux" and HOSTS[host]["system"] == "Linux")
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
