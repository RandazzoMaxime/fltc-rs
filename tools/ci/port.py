#!/usr/bin/env python3
"""How far ftlr itself is on a system that it does not run on yet: each crate is compiled, linked and tested there.

    tools/ci/port.py [--accept]

What has to work is in port.json, by system. Less than that fails; more is told, and `--accept` writes it down.
"""
import argparse, json, os, pathlib, platform, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
KNOWN = pathlib.Path(__file__).with_name("port.json")
# In the order in which they need each other.
CRATES = ["ftl-syntax", "ftl-alloc", "ftl-ir", "ftl-opt", "ftl-x64", "ftl-expand", "ftl-resolve", "ftl-types", "ftl-lower", "ftl-check", "ftl-lint", "cargo-ftlr"]
STEPS = {"check": ["check", "--all-targets"], "link": ["test", "--no-run"], "test": ["test"]}


def first_error(text):
    lines = [l for l in text.splitlines() if l.startswith("error") or "panicked at" in l or "FAILED" in l]
    return lines[0][:160].replace("|", "\\|") if lines else ""


def reach(crate):
    """The last step that works, and what stopped the next one."""
    last, env = "nothing", {**os.environ, "CARGO_TERM_COLOR": "never"}
    for step, command in STEPS.items():
        try:
            r = subprocess.run(["cargo", *command, "--release", "-p", crate], cwd=ROOT, capture_output=True, text=True, errors="replace", timeout=1500, env=env)
        except subprocess.TimeoutExpired:
            return last, f"{step}: no end after 25 minutes"
        if r.returncode:
            return last, f"{step}: {first_error(r.stderr + r.stdout)}"
        last = step
    return last, ""


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--accept", action="store_true")
    args = p.parse_args()
    here = f"{platform.system()} {platform.machine()}".lower()
    known = json.loads(KNOWN.read_text()) if KNOWN.exists() else {}
    wanted, got = known.get(here, {}), {c: reach(c) for c in CRATES}
    order = ["nothing", *STEPS]
    less = [c for c in CRATES if order.index(got[c][0]) < order.index(wanted.get(c, "nothing"))]
    more = [c for c in CRATES if order.index(got[c][0]) > order.index(wanted.get(c, "nothing"))]
    points = sum(order.index(g[0]) for g in got.values())
    text = f"### ftlr on {here}: {points} of {len(CRATES) * len(STEPS)} steps\n\n| Crate | Works | Had to | What stops it |\n|---|---|---|---|\n"
    text += "".join(f"| `{c}` | {got[c][0]} | {wanted.get(c, 'nothing')} | {got[c][1]} |\n" for c in CRATES)
    if more:
        text += f"\nFurther than before: {', '.join(more)}. `tools/ci/port.py --accept` there, or these lines in port.json, keep it.\n"
        text += f"\n```json\n{json.dumps({here: {c: got[c][0] for c in CRATES}}, indent=2)}\n```\n"
    print(text)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    if args.accept and not less:
        known[here] = {c: got[c][0] for c in CRATES}
        KNOWN.write_text(json.dumps(known, indent=2, sort_keys=True) + "\n")
    if less:
        sys.exit(f"worse than before: {', '.join(less)}")


if __name__ == "__main__":
    main()
