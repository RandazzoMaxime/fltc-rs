#!/usr/bin/env python3
"""Compiles well-known open source projects with ftlr and compares every step with rustc.

    tools/ecosystem.py list [--shard I/N]
    tools/ecosystem.py run [NAME...] [--shard I/N] [--out DIR] [--work DIR] [--keep]
    tools/ecosystem.py report DIR... [--markdown FILE] [--complete]
    tools/ecosystem.py accept DIR... [--allow-worse REASON]

`cargo-ftlr` and `rustc` are taken from PATH. Shards are numbered from 1.
ECO_LIST=DIR takes another list of projects, with its own score. See tools/ecosystem/README.md.
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "ecosystem"))

import report  # noqa: E402
from common import EXPECTED, load_json, load_projects, shard, write_json  # noqa: E402
from levels import Project  # noqa: E402


def output(command):
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip()


def toolchain():
    rustc = output(["rustc", "--version"])
    name = os.environ.get("RUSTUP_TOOLCHAIN") or output(["rustup", "show", "active-toolchain"]).split()[0]
    try:
        commit = output(["git", "-C", str(Path(__file__).parent), "rev-parse", "HEAD"])
    except subprocess.CalledProcessError:
        commit = "?"
    return {"rustc": rustc, "name": name, "ftlr_commit": commit}


def select(args, projects):
    if unknown := set(getattr(args, "names", [])) - {p["name"] for p in projects}:
        sys.exit(f"unknown projects: {', '.join(sorted(unknown))}")
    if getattr(args, "names", []):
        projects = [p for p in projects if p["name"] in args.names]
    return shard(projects, args.shard) if args.shard else projects


def run(args):
    projects = select(args, load_projects())
    out = Path(args.out).resolve()
    work = Path(args.work or os.path.join(tempfile.gettempdir(), f"ftlr-ecosystem-{os.getuid()}")).resolve()
    # Cargo would put a project into a workspace or configuration of a directory above it.
    for parent in work.parents:
        if (parent / "Cargo.toml").exists():
            sys.exit(f"--work {work} is below a Cargo project ({parent}): choose another directory")
    subprocess.run(["cargo", "ftlr", "--help"], check=True, capture_output=True)
    tools, broken = toolchain(), 0
    for i, config in enumerate(projects, 1):
        print(f"[{i}/{len(projects)}] {config['name']}", flush=True)
        result = Project(config, work, out, tools).go(args.keep)
        broken += "infrastructure" in result
        passed, judged = report.score({config["name"]: result})
        print(f"  {config['name']}: {passed}/{judged} in {result['seconds']:.0f} s", flush=True)
    return 2 if broken else 0


def expected():
    return load_json(EXPECTED) if EXPECTED.exists() else {}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="command", required=True)
    sub.add_parser("list").add_argument("--shard")
    r = sub.add_parser("run")
    r.add_argument("names", nargs="*")
    r.add_argument("--shard")
    r.add_argument("--out", default="target/ecosystem")
    r.add_argument("--work", default=os.environ.get("ECO_WORK"))
    r.add_argument("--keep", action="store_true")
    r = sub.add_parser("report")
    r.add_argument("folders", nargs="+")
    r.add_argument("--markdown")
    r.add_argument("--complete", action="store_true", help="fail if a project of the list is missing")
    r = sub.add_parser("accept")
    r.add_argument("folders", nargs="+")
    r.add_argument("--allow-worse", metavar="REASON")
    args = p.parse_args()
    try:
        if args.command == "list":
            for x in select(args, load_projects()):
                print(f"{x['name']:24}{x['size']:8}{x['repo']} {x['rev'][:12]}")
            return 0
        if args.command == "run":
            return run(args)
        results = report.load_results(args.folders)
        if not results:
            sys.exit("no result found")
        if args.command == "accept":
            write_json(EXPECTED, report.accept(results, expected(), args.allow_worse))
            print(f"{EXPECTED} updated")
            return 0
        text = report.markdown(results, expected())
        if args.markdown:
            Path(args.markdown).write_text(text, encoding="utf-8")
        print(text)
        missing = {x["name"] for x in load_projects()} - set(results)
        if args.complete and missing:
            print(f"projects without a result: {', '.join(sorted(missing))}", file=sys.stderr)
            return 1
        return 1 if report.compare(results, expected())[0] else 0
    except ValueError as e:
        sys.exit(str(e))


if __name__ == "__main__":
    sys.exit(main())
