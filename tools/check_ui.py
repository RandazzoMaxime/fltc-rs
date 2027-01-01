#!/usr/bin/env python3
"""Compares what `ftl-check` finds with rustc's own tests of errors.

    tools/check_ui.py LIBRARY RUST/tests/ui [-j JOBS] [-k PART/COUNT] [--codes E0382,E0499] [--pass] [--show] [FILTER...]

FTLR names the compiler (default target/release/ftlr), FTL_IMAGE its image. A test counts as found if one of the lines with
an error is told with the code that rustc has. With `--pass`, the programs that rustc accepts are checked: each
error is a false one. `--show` prints what is missing.
"""
import argparse, collections, concurrent.futures, os, re, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
p = argparse.ArgumentParser()
p.add_argument("library"); p.add_argument("tests"); p.add_argument("filter", nargs="*")
p.add_argument("-j", type=int, default=2)
p.add_argument("-k", default="0/1")
p.add_argument("--codes", default="")
p.add_argument("--pass", dest="passing", action="store_true")
p.add_argument("--show", action="store_true")
a = p.parse_args()
FTLR = os.environ.get("FTLR", str(ROOT / "target/release/ftlr"))
tests, wanted = Path(a.tests), set(filter(None, a.codes.split(",")))
# What needs more than one file, flags, another platform, or features that are not stable.
SKIP = re.compile(r"^//@ *(?:\[[^]]*\] *)?(aux-|proc-macro|revisions|compile-flags|only-(?!linux|x86_64|unix|64bit)|ignore-(linux|x86_64|gnu|64bit|unix|test)\b|"
                  r"rustc-env|unset-rustc-env|needs-|known-bug|incremental|failure-status|dont-check)|#!\[feature|#!\[deny|#!\[forbid|^mod \w+;", re.M)
GOOD = re.compile(r"^//@ *(run-pass|check-pass|build-pass)", re.M)


def expected(text):
    """The lines with `//~ ERROR`, and the codes there if they are named."""
    out, last = [], 0
    for n, l in enumerate(text.split("\n"), 1):
        m = re.search(r"//~(\^+|v+|\|)? *(ERROR|NOTE|HELP|WARN)?(.*)", l)
        if m:
            at = last if m[1] == "|" else n - len(m[1]) if m[1] and m[1][0] == "^" else n + len(m[1]) if m[1] else n
            last = at
            if m[2] == "ERROR" or m[2] is None and re.search(r"E\d{4}", m[3]):
                out.append((at, m[3].strip()))
    return out


def pick():
    out = []
    # Such directories have parts of other tests, as compiletest sees it, too.
    parts = [d.parent for d in tests.rglob("compiletest-ignore-dir")]
    for f in sorted(tests.rglob("*.rs")):
        if any(d in f.parents for d in parts):
            continue
        text = f.read_text(errors="replace")
        if a.filter and not any(x in str(f) for x in a.filter) or SKIP.search(text) or "auxiliary" in f.parts:
            continue
        e = re.search(r"^//@ *edition: *(\d+)", text, re.M)
        edition = e[1] if e else "2015"
        if a.passing:
            if GOOD.search(text):
                out.append((f, edition, None, None))
            continue
        said = f.with_suffix(".stderr")
        if GOOD.search(text) or not said.exists():
            continue
        codes = set(re.findall(r"^error\[(E\d+)\]", said.read_text(errors="replace"), re.M)) or {""}
        lines = expected(text)
        if lines and (not wanted or codes & wanted):
            out.append((f, edition, codes, {n for n, _ in lines}))
    part, count = map(int, a.k.split("/"))
    return out[part::count]


def one(t):
    f, edition, codes, lines = t
    with tempfile.TemporaryDirectory() as d:
        env = dict(os.environ, FTL_LINT="1", FTL_EDITION=edition, FTL_MEMORY="1.5")
        try:
            r = subprocess.run([FTLR, a.library, f, d + "/o"], env=env, capture_output=True, timeout=20)
        except subprocess.TimeoutExpired:
            return t, "timeout", []
    text = (r.stdout + b"\n" + r.stderr).decode(errors="replace")
    found = [(m[1] or "", int(m[2])) for m in re.finditer(r"^error(?:\[(E\d+)\])?: .*\n --> .*?:(\d+):\d+$", text, re.M)]
    if r.returncode not in (0, 1):
        return t, "crash", found
    if codes is None:
        return t, "false" if r.returncode else "ok", found or [l for l in text.split("\n") if "error" in l][:2]
    if any(c in codes and n in lines for c, n in found):
        return t, "found", found
    if any(n in lines for _, n in found):
        return t, "other code", found
    return t, "elsewhere" if found or r.returncode else "missed", found


all_tests = pick()
total, by_code = collections.Counter(), collections.defaultdict(collections.Counter)
with concurrent.futures.ThreadPoolExecutor(a.j) as pool:
    for (f, _, codes, lines), what, found in pool.map(one, all_tests):
        total[what] += 1
        for c in codes or ():
            by_code[c][what] += 1
        if a.show and what not in ("found", "ok"):
            print(f"{what:10} {f.relative_to(tests)} {','.join(sorted(codes or []))} {sorted(lines or [])[:6]} told {found[:3]}")
for c, n in sorted(by_code.items(), key=lambda x: -sum(x[1].values())):
    if not wanted or c in wanted:
        print(f"{c or 'no code':8} {n['found']:4} of {sum(n.values()):4}  {dict(n)}")
print(len(all_tests), "tests:", dict(total))
