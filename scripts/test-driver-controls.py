"""Run the SQL deadline tests without interrupts in an isolated source copy."""

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def main():
    root = Path(__file__).resolve().parents[1]
    hew = os.environ.get("HEW", "hew")
    with tempfile.TemporaryDirectory(
        prefix="driver-controls-", dir=os.environ["TMPDIR"]
    ) as directory:
        work = Path(directory)
        files = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
        for name in files.removesuffix(b"\0").split(b"\0"):
            path = Path(os.fsdecode(name))
            (work / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(root / path, work / path, follow_symlinks=False)
        packages = ["db/mysql", "db/postgres", "db/sqlite"]
        for package in packages:
            driver = work / package
            module = driver / f"{driver.name}.hew"
            source = re.sub(r", interrupt: db_\w+_interrupt", "", module.read_text())
            source = re.sub(r"    fn db_\w+_interrupt\(conn: \w+\);\n", "", source)
            if "interrupt:" in source or source == module.read_text():
                raise RuntimeError(f"could not remove hooks from {module}")
            module.write_text(source)
            test = driver / "tests/integration.hew"
            test.write_text(
                test.read_text().replace(
                    "elapsed >= 100ms && elapsed < 1s", "elapsed >= 1s"
                )
            )
        subprocess.run(["make", "deps", f"HEW={hew}"], cwd=work, check=True)
        subprocess.run(
            [
                hew,
                "test",
                "--show-output",
                "--filter",
                "deadline_interrupts_query",
                *packages,
            ],
            cwd=work,
            check=True,
        )


if __name__ == "__main__":
    main()
