#!/usr/bin/env python3
"""Measures builds of an app with rustc and ftlr: cold, then after a change.

    bench/app.py --app DIR --target DIR --with rustc|ftlr [--check] [--cold] [--rounds N] [--release] \\
        [--change NAME FILE "pub fn name("]... -- ARGUMENTS OF CARGO

`--change` names a function by its file in the app and the start of its line. Each change is one of what the body of
this function does; the file is then put back as it was.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time


def build(a, extra=()):
    cmd = ["cargo"] + (["ftlr"] if a.with_ == "ftlr" else []) + (["check"] if a.check else ["build"]) + a.cargo + list(extra) + (["--release"] if a.release else [])
    env = dict(os.environ, CARGO_TARGET_DIR=a.target)
    if a.with_ == "ftlr":
        env["FTLR_WAIT"] = "1" if a.wait else "0"
    before = os.times()
    start = time.monotonic()
    r = subprocess.run(cmd, cwd=a.app, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    wall = time.monotonic() - start
    after = os.times()
    if r.returncode:
        sys.exit(r.stdout[-6000:])
    # The time that cargo tells leaves out writing the image, which is done while the user goes on.
    said = re.findall(r"target\(s\) in (?:(\d+)m )?([\d.]+)s", r.stdout)
    cargo = float(said[-1][0] or 0) * 60 + float(said[-1][1]) if said else wall
    cpu = after.children_user + after.children_system - before.children_user - before.children_system
    return {"wall": round(wall, 2), "cargo": cargo, "cpu": round(cpu, 1)}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--app", required=True)
    p.add_argument("--target", required=True)
    p.add_argument("--with", dest="with_", choices=["rustc", "ftlr"], required=True)
    p.add_argument("--check", action="store_true", help="check without compiling: cargo check or cargo ftlr check")
    p.add_argument("--cold", action="store_true", help="delete the target directory and measure from nothing")
    p.add_argument("--release", action="store_true")
    p.add_argument("--wait", action="store_true", help="ftlr: wait between rounds until the image is written")
    p.add_argument("--rounds", type=int, default=3)
    p.add_argument("--change", nargs=3, action="append", default=[], metavar=("NAME", "FILE", "START"))
    p.add_argument("cargo", nargs="*", help="after `--`: what cargo is to build, such as -p app --bin app")
    a = p.parse_args()
    out = {}
    if a.cold:
        shutil.rmtree(a.target, ignore_errors=True)
        out["cold"] = [build(a)]
        print(json.dumps(out, ensure_ascii=False), flush=True)
    build(a)
    out["no change"] = [build(a)]
    for name, file, line in a.change if a.rounds else []:
        path = os.path.join(a.app, file)
        with open(path) as f:
            text = f.read()
        head = re.search(re.escape(line) + r".*\{$", text, re.M) or re.search(re.escape(line), text)
        assert head, f"{file}: {line} not found"
        try:
            out[name] = []
            for k in range(a.rounds):
                n = time.time_ns() % 1000003
                with open(path, "w") as f:
                    f.write(text[: head.end()] + f" if std::process::id() == {n + 10_000_000 + k} {{ std::process::abort() }}" + text[head.end() :])
                out[name].append(build(a))
                print(name, out[name][-1], flush=True)
        finally:
            with open(path, "w") as f:
                f.write(text)
    print(json.dumps(out, ensure_ascii=False))


main()
