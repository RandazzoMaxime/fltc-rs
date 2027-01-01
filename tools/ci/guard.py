#!/usr/bin/env python3
"""Whether a change weakens what it is judged by: the score, the tests, and the checks themselves.

    tools/ci/guard.py BASE HEAD [--approved]

Reads the two commits with git and runs nothing of them. Weakening fails unless the owner approved it, which CI knows by
the label `owner-approved`. What only adds or improves passes.
"""
import argparse, fnmatch, json, os, re, subprocess, sys, tomllib

# What judges. Any change of it is for the owner to see.
JUDGES = [".github/*", "tools/ci/*.py", "tools/ci/*.sh", "tools/ecosystem.py", "tools/ecosystem/*.py", "tools/ecosystem/smoke/*", "tools/ecosystem/locks/*",
          "tools/changes.py", "tools/targets.py", "tools/bench.py", "AGENTS.md", "CLAUDE.md"]
PORT = ["nothing", "check", "link", "test"]
# An expected output that tests compare with, and what leaves things out.
EXPECTED = ["tests/*", "crates/*/tests/*"]


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, errors="replace", check=True).stdout


def show(commit, path):
    r = subprocess.run(["git", "show", f"{commit}:{path}"], capture_output=True, text=True, errors="replace")
    return r.stdout if r.returncode == 0 else None


def is_in(path, patterns):
    return any(fnmatch.fnmatch(path, p) for p in patterns)


def score(old, new):
    """What `expected.json` no longer asks for."""
    old, new = json.loads(old or "{}").get("projects", {}), json.loads(new or "{}").get("projects", {})
    for name, was in old.items():
        if name not in new:
            yield f"the score no longer has the project {name}"
            continue
        for level, verdict in was["levels"].items():
            if verdict == "pass" and new[name]["levels"].get(level) != "pass":
                yield f"the score expects less of {name}: {level} is {new[name]['levels'].get(level)}"
        if new[name].get("tests_passed", 0) < was.get("tests_passed", 0):
            yield f"the score expects fewer tests of {name}"


def projects(old, new):
    """Projects that are gone or changed: what is run of them, and what is skipped."""
    old, new = ({p["name"]: p for p in tomllib.loads(t or "").get("project", [])} for t in (old, new))
    for name, was in old.items():
        if name not in new:
            yield f"the project {name} is gone"
        elif new[name] != was:
            keys = sorted(k for k in was.keys() | new[name].keys() if was.get(k) != new[name].get(k))
            yield f"the project {name} is set up differently: {', '.join(keys)}"


def port(old, new):
    old, new = json.loads(old or "{}"), json.loads(new or "{}")
    for system, crates in old.items():
        for crate, step in crates.items():
            now = new.get(system, {}).get(crate, "nothing")
            if PORT.index(now) < PORT.index(step):
                yield f"less of {crate} has to work on {system}: {now}, it was {step}"


def speed(old, new):
    """A reference may only get lower, and is not to change what it is relative to."""
    old, new = json.loads(old or "{}"), json.loads(new or "{}")
    for key, was in old.items():
        now = new.get(key)
        if isinstance(was, dict):
            yield from (f"the speed of `{k}` may be worse: {now and now.get(k)}, it was {v}" for k, v in was.items() if not (now or {}).get(k) or now[k] > v)
        elif now != was:
            yield f"the speed has another {key}"


FILES = {"tools/ecosystem/expected.json": score, "tools/ecosystem/projects.toml": projects, "tools/ci/port.json": port, "tools/ci/speed.json": speed}


def tests(text):
    """The names of the tests in a file that run."""
    found = re.findall(r"#\[test\]((?:\s*(?:#\[[^\]]*\]|//[^\n]*))*)\s*(?:pub\s+)?fn\s+(\w+)", text or "")
    return {name for more, name in found if "ignore" not in more}


def weaker(base, head):
    start = git("merge-base", base, head).strip()
    # Without renames: what moved is gone in one place and new in another.
    for line in git("diff", "--name-status", "--no-renames", start, head).splitlines():
        state, path = line.split("\t", 1)
        old, new = show(start, path), show(head, path)
        if path in FILES:
            try:
                yield from FILES[path](old, new)
            except (ValueError, KeyError, TypeError, AttributeError) as e:
                yield f"{path} cannot be read: {e!r}"
        elif is_in(path, JUDGES):
            yield f"{path} judges changes, and is {'gone' if state == 'D' else 'new' if state == 'A' else 'changed'}"
        elif is_in(path, EXPECTED) and state == "D":
            yield f"{path} is gone"
        elif is_in(path, EXPECTED) and not path.endswith(".rs") and state == "M":
            yield f"{path} says something else"
        elif is_in(path, EXPECTED) and path.startswith("tests/programs/src/") and state == "M":
            lost = [l for l in (old or "").splitlines() if l.strip() and l not in (new or "").splitlines()]
            if lost:
                yield f"{path} lacks {len(lost)} lines that it had"
        elif is_in(path, EXPECTED) and (fewer := (old or "").count("assert") - (new or "").count("assert")) > 0:
            yield f"{path} asserts {fewer} times less"
        if path.endswith(".rs") and (lost := tests(old) - tests(new)):
            yield f"{path} no longer runs {', '.join(sorted(lost))}"


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("base")
    p.add_argument("head")
    p.add_argument("--approved", action="store_true")
    args = p.parse_args()
    found = list(weaker(args.base, args.head))
    text = "### What this change is judged by\n\n" + ("".join(f"- {w}\n" for w in found) if found else "Nothing is weaker.\n")
    if found:
        text += "\nThe owner approved it.\n" if args.approved else "\nThis is for the owner to approve, with the label `owner-approved`. A new commit takes the label away.\n"
    print(text)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    return 1 if found and not args.approved else 0


if __name__ == "__main__":
    sys.exit(main())
