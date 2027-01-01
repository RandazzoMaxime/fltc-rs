#!/usr/bin/env python3
"""Programs that ftlr builds for Windows on Linux, run on a real Windows.

    tools/ci/windows.py build TARGET --ftlr DIR --out DIR     # on Linux: programs of tests/programs, by rustc and by ftlr
    tools/ci/windows.py run DIR                               # on Windows: both have to say and return the same

`build` needs what `cargo ftlr build --target TARGET` needs, see docs/windows.md. `DIR/TARGET/kept`, if it is there,
has programs of tests/kept_windows.rs (`KEPT_WINDOWS_TO`) that were changed in place, each with what it has to say.
"""
import argparse, concurrent.futures, os, pathlib, shutil, subprocess, sys, tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
PROGRAMS = ROOT / "tests/programs"


def names(target):
    left_out = set()
    for line in (PROGRAMS / "not-on-windows.txt").read_text().splitlines():
        if line and not line.startswith("#"):
            name, of, _ = line.split(" ", 2)
            left_out |= {name} if of in ("*", target) else set()
    return sorted(p.stem for p in (PROGRAMS / "src/bin").glob("*.rs") if p.stem not in left_out)


def build(args):
    to = pathlib.Path(args.out).resolve() / args.target / "programs"
    to.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, "CARGO_PROFILE_DEV_INCREMENTAL": "false", "CARGO_PROFILE_DEV_DEBUG": "0"}
    all_names = names(args.target)
    bins = [a for n in all_names for a in ("--bin", n)]
    with tempfile.TemporaryDirectory() as made:
        common = ["build", "--target", args.target, "--target-dir", made, *bins]
        ftlr = pathlib.Path(args.ftlr).resolve() / "cargo-ftlr"
        for who, command, below in (("rustc", ["cargo"], ""), ("ftlr", [str(ftlr)], "ftlr")):
            subprocess.run([*command, *common], cwd=PROGRAMS, env=env, check=True)
            for n in all_names:
                shutil.copy(pathlib.Path(made, below, args.target, "debug", f"{n}.exe"), to / f"{n}.{who}.exe")
    print(f"{args.target}: {len(all_names)} programs, each by rustc and by ftlr, in {to}")


def say(exe):
    """What a program returns and prints, in a directory of its own."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as where:
        try:
            r = subprocess.run([str(exe)], cwd=where, capture_output=True, timeout=120)
        except subprocess.TimeoutExpired:
            return "it does not end", b"", b""
        except OSError as e:
            return f"it does not start: {e}", b"", b""
    return r.returncode, r.stdout.replace(b"\r\n", b"\n"), r.stderr


def one(case):
    name, exe, other = case
    got = say(exe)
    want = (0, other.read_bytes().replace(b"\r\n", b"\n")) if other.suffix == ".txt" else say(other)[:2]
    return name, want, got


def run(args):
    top, failed, rows = pathlib.Path(args.dir).resolve(), [], []
    for of in sorted(p for p in top.iterdir() if p.is_dir()):
        pairs = {
            "programs": [(f.name[: -len(".ftlr.exe")], f, f.with_name(f.name.replace(".ftlr.exe", ".rustc.exe"))) for f in sorted(of.glob("programs/*.ftlr.exe"))],
            "changed in place": [(f.stem, f, f.with_suffix(".txt")) for f in sorted(of.glob("kept/*.exe"))],
        }
        for kind, cases in pairs.items():
            with concurrent.futures.ThreadPoolExecutor(4) as pool:
                done = list(pool.map(one, cases))
            bad = [d for d in done if d[2][:2] != d[1]]
            rows.append((of.name, kind, len(done) - len(bad), len(done)))
            failed += [(of.name, kind, *d) for d in bad]
    text = "| Target | Programs | Right | All |\n|---|---|--:|--:|\n" + "".join("| {} | {} | {} | {} |\n".format(*r) for r in rows)
    for target, kind, name, want, got in failed:
        text += f"\n<details><summary>{target}, {kind}: {name}</summary>\n\n```text\n"
        text += f"wanted {want[0]}, got {got[0]}\n--- wanted\n{want[1].decode(errors='replace')[-1500:]}\n--- got\n{got[1].decode(errors='replace')[-1500:]}\n"
        text += f"--- its errors\n{got[2].decode(errors='replace')[-1500:]}\n```\n</details>\n"
    print(text)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    if failed or not rows or any(r[3] == 0 for r in rows):
        sys.exit("some programs differ" if failed else "there was nothing to run")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    of = p.add_subparsers(dest="what", required=True)
    b = of.add_parser("build")
    b.add_argument("target")
    b.add_argument("--ftlr", required=True, help="the directory of cargo-ftlr and ftlr")
    b.add_argument("--out", required=True)
    of.add_parser("run").add_argument("dir")
    args = p.parse_args()
    (build if args.what == "build" else run)(args)


if __name__ == "__main__":
    main()
