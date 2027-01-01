#!/usr/bin/env python3
"""Compares the speed of two builds of ftlr on one package, in turns, so that both meet the same machine.

    tools/ci/speed.py PACKAGE OLD NEW [--rounds N] [--most PERCENT]     # OLD and NEW: directories of cargo-ftlr and ftlr

Each round builds the package from nothing, then after a change of `main`, and checks it from nothing. Fails if
the fastest round of NEW takes more than PERCENT longer than that of OLD and the median does, too.
"""
import argparse, os, pathlib, re, shutil, statistics, subprocess, sys, tempfile, time


def timed(command, where, env):
    start = time.monotonic()
    r = subprocess.run(command, cwd=where, env=env, capture_output=True, text=True)
    if r.returncode:
        sys.exit(f"{' '.join(command)} failed:\n{r.stderr[-3000:]}")
    return time.monotonic() - start


def changed(main, n):
    text = main.read_text()
    new, times = re.subn(r"\bfn main\(\)[^{]*\{", lambda m: m[0] + f" if std::process::id() == {900_000_000 + n} {{ return std::process::abort(); }}", text, count=1)
    if times != 1:
        sys.exit(f"no `fn main` in {main}")
    return text, new


def rounds(args, work):
    who = {"old": args.old, "new": args.new}
    took = {(w, k): [] for w in who for k in ("build", "build after a change", "check")}
    for w in who:
        env_of(args, work, w)
    for n in range(args.rounds + 1):
        for w in list(who) if n % 2 else list(who)[::-1]:
            env = env_of(args, work, w)
            target = pathlib.Path(env["CARGO_TARGET_DIR"])
            shutil.rmtree(target, ignore_errors=True)
            ftlr = str(pathlib.Path(who[w]).resolve() / "cargo-ftlr")
            one = {"build": timed([ftlr, "build"], args.package, env)}
            old, new = changed(args.main, n)
            try:
                args.main.write_text(new)
                one["build after a change"] = timed([ftlr, "build"], args.package, env)
            finally:
                args.main.write_text(old)
            one["check"] = timed([ftlr, "check"], args.package, env)
            # The first round fills caches.
            for k, t in one.items():
                took[w, k] += [t] if n else []
    return took


def env_of(args, work, w):
    return {**os.environ, "FTLR_HOME": f"{work}/{w}/home", "CARGO_TARGET_DIR": f"{work}/{w}/target", "FTLR_WAIT": "1"}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("package")
    p.add_argument("old")
    p.add_argument("new")
    p.add_argument("--main", default="crates/core/main.rs", help="the root of the program, below PACKAGE")
    p.add_argument("--rounds", type=int, default=7)
    p.add_argument("--most", type=float, default=25)
    args = p.parse_args()
    args.main = pathlib.Path(args.package, args.main)
    subprocess.run(["cargo", "fetch", "--locked"], cwd=args.package, check=True)
    with tempfile.TemporaryDirectory() as work:
        took = rounds(args, work)
    text, slower = f"### Speed, {args.rounds} rounds in turns\n\n| | Old, median | New, median | Fastest | Median |\n|---|--:|--:|--:|--:|\n", []
    for k in ("build", "build after a change", "check"):
        old, new = took["old", k], took["new", k]
        best, middle = (100 * (f(new) / f(old) - 1) for f in (min, statistics.median))
        text += f"| {k} | {statistics.median(old):.2f} s | {statistics.median(new):.2f} s | {best:+.0f} % | {middle:+.0f} % |\n"
        slower += [k] if min(best, middle) > args.most else []
    print(text)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    if slower:
        sys.exit(f"slower by more than {args.most:.0f} %: {', '.join(slower)}")


if __name__ == "__main__":
    main()
