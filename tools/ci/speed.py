#!/usr/bin/env python3
"""Compares builds of ftlr on one package, in turns, so that all meet the same machine.

    tools/ci/speed.py PACKAGE OLD NEW [--anchor DIR [--accept]] [--rounds N] [--most PERCENT]

OLD, NEW and DIR have cargo-ftlr and ftlr. Each round builds the package from nothing, then after a change of `main`, and
checks it from nothing. Fails if NEW takes more than PERCENT longer than OLD.

The anchor is an old version that stays the same, named in speed.json with how much of its time NEW may take at most. So
small steps back add up instead of passing one by one. `--accept` writes down what is clearly better.
"""
import argparse, json, os, pathlib, re, shutil, statistics, subprocess, sys, tempfile, time

KNOWN = pathlib.Path(__file__).with_name("speed.json")
WHAT = ("build", "build after a change", "check", "memory of a build")


def timed(command, where, env):
    """Seconds, and the megabytes of the largest process."""
    with tempfile.TemporaryFile() as said:
        start = time.monotonic()
        p = subprocess.Popen(command, cwd=where, env=env, stdout=said, stderr=subprocess.STDOUT)
        _, status, used = os.wait4(p.pid, 0)
        took = time.monotonic() - start
        p.returncode = os.waitstatus_to_exitcode(status)
        if p.returncode:
            said.seek(0)
            sys.exit(f"{' '.join(command)} failed:\n{said.read().decode(errors='replace')[-3000:]}")
    return took, used.ru_maxrss / 1024


def checked(ftlr, package, env):
    """A check from nothing, but for the library."""
    shutil.rmtree(pathlib.Path(env["CARGO_TARGET_DIR"]), ignore_errors=True)
    return timed([ftlr, "check"], package, env)[0]


def changed(main, n):
    text = main.read_text()
    new, times = re.subn(r"\bfn main\(\)[^{]*\{", lambda m: m[0] + f" if std::process::id() == {900_000_000 + n} {{ return std::process::abort(); }}", text, count=1)
    if times != 1:
        sys.exit(f"no `fn main` in {main}")
    return text, new


def rounds(args, who, work):
    took = {(w, k): [] for w in who for k in WHAT}
    # With these ftlr keeps nothing for the next build, as nobody would use it.
    outside = {k: v for k, v in os.environ.items() if k not in ("CI", "TF_BUILD")}
    for n in range(args.rounds + 1):
        # Another one is first each time.
        names = list(who)
        for w in names[n % len(names) :] + names[: n % len(names)]:
            env = {**outside, "FTLR_HOME": f"{work}/{w}/home", "CARGO_TARGET_DIR": f"{work}/{w}/target", "FTLR_WAIT": "1"}
            shutil.rmtree(env["CARGO_TARGET_DIR"], ignore_errors=True)
            ftlr = str(pathlib.Path(who[w]).resolve() / "cargo-ftlr")
            one = {}
            one["build"], one["memory of a build"] = timed([ftlr, "build"], args.package, env)
            # These are short, and what else the machine does shows more: the fastest of some counts.
            again = []
            for m in range(5):
                old, new = changed(args.main, 10 * n + m)
                try:
                    args.main.write_text(new)
                    again.append(timed([ftlr, "build"], args.package, env)[0])
                finally:
                    args.main.write_text(old)
            one["build after a change"] = min(again)
            one["check"] = min(checked(ftlr, args.package, env) for _ in range(4))
            # The first round fills caches.
            for k, t in one.items():
                took[w, k] += [t] if n else []
    return took


def against(took, a, b, k):
    """How many times as much as `b` `a` takes: the middle of the rounds, each of which met one state of the machine."""
    return statistics.median(x / y for x, y in zip(took[a, k], took[b, k]))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("package")
    p.add_argument("old")
    p.add_argument("new")
    p.add_argument("--anchor", help="a build of the commit that speed.json names")
    p.add_argument("--accept", action="store_true")
    p.add_argument("--main", default="crates/core/main.rs", help="the root of the program, below PACKAGE")
    p.add_argument("--rounds", type=int, default=10)
    p.add_argument("--most", type=float, default=25)
    args = p.parse_args()
    args.main = pathlib.Path(args.package, args.main)
    subprocess.run(["cargo", "fetch", "--locked"], cwd=args.package, check=True)
    who = {"old": args.old, "new": args.new, **({"anchor": args.anchor} if args.anchor else {})}
    with tempfile.TemporaryDirectory() as work:
        took = rounds(args, who, work)
    known = json.loads(KNOWN.read_text())
    slack, most, wrong = known["slack"], known["most"], []
    text = f"### Speed, {args.rounds} rounds in turns\n\n| | Old | New | New against old | Against the anchor | At most |\n|---|--:|--:|--:|--:|--:|\n"
    for k in WHAT:
        unit = "MB" if k.startswith("memory") else "s"
        old, new = (f"{statistics.median(took[w, k]):.{0 if unit == 'MB' else 2}f} {unit}" for w in ("old", "new"))
        ratio = against(took, "new", "old", k)
        wrong += [f"{k}: {100 * ratio - 100:+.0f} % against the base"] if ratio > 1 + args.most / 100 else []
        far = ""
        if args.anchor:
            far = against(took, "new", "anchor", k)
            wrong += [f"{k}: {far:.2f} of the anchor, at most {most[k]:.2f} + {slack[k]:.2f}"] if far > most[k] + slack[k] else []
            if far < most[k] - slack[k]:
                most[k] = round(far, 3)
            far = f"{far:.2f}"
        text += f"| {k} | {old} | {new} | {100 * ratio - 100:+.0f} % | {far} | {json.loads(KNOWN.read_text())['most'][k]:.2f} + {slack[k]:.2f} |\n"
    if most != json.loads(KNOWN.read_text())["most"]:
        text += f"\nClearly better than speed.json asks for. `--accept`, or this as `most` there, keeps it:\n\n```json\n{json.dumps(most, indent=2)}\n```\n"
        if args.accept:
            KNOWN.write_text(json.dumps(known, indent=2) + "\n")
    print(text)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    if wrong:
        sys.exit("worse: " + "; ".join(wrong))


if __name__ == "__main__":
    main()
