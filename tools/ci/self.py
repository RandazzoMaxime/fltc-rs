#!/usr/bin/env python3
"""Has ftlr compile itself, from target/release, and runs all tests of what comes out; then once more with that.

    tools/ci/self.py
"""
import json, os, pathlib, shutil, subprocess, sys, tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]


def compiled(work, n, *command):
    """Has the compiler in `work/n` run a command of cargo, and returns what cargo says of the programs."""
    env = {**os.environ, "PATH": f"{work / str(n)}:{os.environ['PATH']}", "FTLR_HOME": str(work / "home"), "CARGO_TARGET_DIR": str(ROOT / "target/self")}
    r = subprocess.run(["cargo", "ftlr", *command, "--release", "--locked", "--message-format=json-render-diagnostics"], cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True)
    if r.returncode:
        sys.exit(f"compiler {n} cannot {command[0]} ftlr")
    said = [json.loads(l) for l in r.stdout.splitlines() if l.startswith("{")]
    return [m for m in said if m.get("executable")]


def keep(work, n, programs):
    """What was just built is compiler `n`."""
    found = {m["target"]["name"]: m["executable"] for m in programs if not m["profile"]["test"]}
    (work / str(n)).mkdir()
    for name in ("cargo-ftlr", "ftlr"):
        shutil.copy(found[name], work / str(n) / name)


def main():
    with tempfile.TemporaryDirectory() as work:
        work = pathlib.Path(work)
        (work / "0").mkdir()
        for name in ("cargo-ftlr", "ftlr"):
            shutil.copy(ROOT / "target/release" / name, work / "0" / name)

        programs = compiled(work, 0, "test", "--no-run")
        tests = [m for m in programs if m["profile"]["test"]]
        if len(tests) < 20:
            sys.exit(f"only {len(tests)} programs of tests")
        keep(work, 1, compiled(work, 0, "build", "--bins", "-p", "cargo-ftlr"))
        # Not below `cargo ftlr test`, where the cargo that the tests start to compare with would use ftlr, too.
        failed = [m["target"]["name"] for m in tests if subprocess.run([m["executable"]], cwd=pathlib.Path(m["manifest_path"]).parent).returncode]
        if failed:
            sys.exit(f"compiled by itself, ftlr fails in: {', '.join(failed)}")

        keep(work, 2, compiled(work, 1, "build", "--bins", "-p", "cargo-ftlr"))
        env = {**os.environ, "PATH": f"{work / '2'}:{os.environ['PATH']}", "FTLR_HOME": str(work / "home")}
        subprocess.run([ROOT / "tools/ci/hello.sh"], env=env, check=True)
        print(f"{len(tests)} programs of tests pass, compiled by ftlr as it compiles itself")


if __name__ == "__main__":
    main()
