"""Lists, shards and verdicts of the ecosystem bench."""
import json
import os
import tomllib
from pathlib import Path

# The list of projects, with its locks, programs and score: the one of this directory, or your own.
LIST = Path(os.environ.get("ECO_LIST") or Path(__file__).parent).resolve()
PROJECTS = LIST / "projects.toml"
EXPECTED = LIST / "expected.json"
SCHEMA = 1
LEVELS = ("check", "build", "smoke", "test", "edit")
PASS, FAIL, SKIP, REFERENCE = "pass", "fail", "skip", "reference_fail"
# Failed, and then passed from nothing: a fault all the same, but not one to stop others for.
FLAKY = "flaky"
WEIGHTS = {"small": 1, "medium": 3, "large": 8}
KEYS = {"name", "repo", "rev", "size", "packages", "features", "no_default_features", "targets",
        "skip", "smoke", "edit", "timeout", "env", "note", "submodules", "gpu"}


def load_projects(path=PROJECTS):
    with open(path, "rb") as f:
        projects = tomllib.load(f)["project"]
    seen = set()
    for p in projects:
        name = p.get("name", "?")
        if unknown := set(p) - KEYS:
            raise ValueError(f"{name}: unknown keys {sorted(unknown)}")
        if len(p.get("rev", "")) != 40 or set(p["rev"]) - set("0123456789abcdef"):
            raise ValueError(f"{name}: `rev` has to be a complete SHA of 40 characters")
        if p.get("size") not in WEIGHTS:
            raise ValueError(f"{name}: `size` has to be small, medium or large")
        if name in seen or not name.replace("-", "").replace("_", "").isalnum():
            raise ValueError(f"invalid or repeated name: {name}")
        if any(not (s.get("test") and s.get("reason")) for s in p.get("skip", [])):
            raise ValueError(f"{name}: each skipped test has a `test` and a `reason`")
        seen.add(name)
    return projects


def shard(projects, spec):
    """The projects of shard I of N (from 1), shards balanced by size, the same on every machine."""
    try:
        index, count = (int(x) for x in spec.split("/"))
    except ValueError:
        raise ValueError(f"invalid shard: {spec} (I/N expected)") from None
    if not 1 <= index <= count:
        raise ValueError(f"invalid shard: {spec} (I goes from 1 to N)")
    shards, loads = [[] for _ in range(count)], [0] * count
    for p in sorted(projects, key=lambda p: (-WEIGHTS[p["size"]], p["name"])):
        least = loads.index(min(loads))
        shards[least].append(p)
        loads[least] += WEIGHTS[p["size"]]
    return sorted(shards[index - 1], key=lambda p: p["name"])


def load_json(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def write_json(path, data):
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    Path(path).write_text(json.dumps(data, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
