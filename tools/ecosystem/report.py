"""Score, Markdown report, comparison with expected.json and its update."""
import datetime
import re
from pathlib import Path

from common import FAIL, FLAKY, LEVELS, PASS, REFERENCE, SCHEMA, SKIP, load_json
from errors import signature

WHERE = re.compile(r"^(\d+/\d+ tests, |(the tests do not build|(before|after) the change|after taking it back): )")
ICONS = {PASS: "✅", FAIL: "❌", FLAKY: "🎲", SKIP: "–", REFERENCE: "⊘", None: " "}


def load_results(folders):
    results = {}
    for folder in folders:
        for path in sorted(Path(folder).rglob("*.json")):
            data = load_json(path)
            if isinstance(data, dict) and data.get("kind") == "ecosystem-result":
                if data.get("schema") != SCHEMA:
                    raise ValueError(f"{path}: unknown schema {data.get('schema')}")
                results[data["name"]] = data
    return dict(sorted(results.items()))


def verdicts(result):
    return {level: v["verdict"] for level, v in result["levels"].items()}


def score(results):
    all = [v for r in results.values() for v in verdicts(r).values() if v in (PASS, FAIL, FLAKY)]
    return all.count(PASS), len(all)


def compare(results, expected):
    """Regressions, progress and warnings, as lists of (project, level, before, now)."""
    regressions, progress, warnings = [], [], []
    for name, result in results.items():
        old = expected.get("projects", {}).get(name, {}).get("levels", {})
        for level, now in verdicts(result).items():
            before = old.get(level)
            entry = (name, level, before, now)
            if before == PASS and now == FAIL:
                regressions.append(entry)
            elif now == PASS and before != PASS:
                progress.append(entry)
            elif before == PASS and now != PASS:
                warnings.append(entry)
    return regressions, progress, warnings


def group_failures(results):
    """Failures with alike first errors together, those that touch the most projects first."""
    groups = {}
    for name, result in results.items():
        for level, v in result["levels"].items():
            if v["verdict"] not in (FAIL, FLAKY):
                continue
            error = v.get("error", "?")
            # The prefix says where it happened, not what is wrong.
            bare = WHERE.sub("", error)
            group = groups.setdefault(signature(bare), {"projects": {}, "example": error})
            group["projects"].setdefault(name, []).append(level)
    return sorted(groups.items(), key=lambda g: (-len(g[1]["projects"]), g[0]))


def markdown(results, expected):
    passed, judged = score(results)
    regressions, progress, warnings = compare(results, expected)
    lines = ["# Open source projects", "",
             f"**Score: {passed} / {judged} levels passed ({100 * passed / max(judged, 1):.1f} %)**, "
             f"{len(results)} projects."]
    toolchains = sorted({r["toolchain"].get("rustc", "?") for r in results.values()})
    lines += [f"Reference: {', '.join(toolchains)}.", ""]
    if regressions:
        lines += ["## REGRESSIONS", ""]
        lines += [f"- **{p}** `{level}`: {results[p]['levels'][level].get('error', '')}"
                  for p, level, _, _ in regressions] + [""]
    if progress:
        lines += [f"## Progress ({len(progress)})", "", "To be written down with `tools/ecosystem.py accept`.", ""]
        lines += [f"- {p} `{level}`" for p, level, _, _ in progress] + [""]
    if warnings:
        lines += ["## Expected to pass, now uncertain", ""]
        lines += [f"- {p} `{level}`: {results[p]['levels'][level].get('reason') or results[p]['levels'][level].get('error', now)}"
                  for p, level, _, now in warnings] + [""]
    if absent := sorted(set(expected.get("projects", {})) - set(results)):
        lines += [f"Expected projects without a result: {', '.join(absent)}.", ""]
    lines += ["## Projects", "", "✅ passed, ❌ failed, 🎲 failed, then passed from nothing, – skipped, ⊘ the reference, rustc, fails.", "",
              "| Project | " + " | ".join(LEVELS) + " | tests |", "|---|" + ":-:|" * len(LEVELS) + "--:|"]
    for name, r in results.items():
        v, t = verdicts(r), r.get("tests") or {}
        count = f"{t['passed']}/{t['compared']}" if t else ""
        lines.append(f"| {name} | " + " | ".join(ICONS[v.get(level)] for level in LEVELS) + f" | {count} |")
    if failures := group_failures(results):
        lines += ["", "## Failures, by first error", "",
                  "In the order of how many projects they touch: fix the top of the list first.", ""]
        for i, (key, g) in enumerate(failures, 1):
            names = ", ".join(f"{p} ({', '.join(levels)})" for p, levels in sorted(g["projects"].items()))
            first, levels = next(iter(sorted(g["projects"].items())))
            detail = results[first]["levels"][levels[0]]
            lines += [f"### {i}. {len(g['projects'])} project(s): `{key.replace('`', '')}`", "", names, "",
                      f"Example ({first}): {g['example']}", "",
                      f"Log: `{detail.get('log', '?')}`. Replay: `{detail.get('replay', '?')}`", ""]
    unstable = [(n, t) for n, r in results.items() for t in (r.get("tests") or {}).get("unstable", [])]
    if unstable:
        lines += ["", "## Unstable tests, not counted", ""] + [f"- {n}: {t}" for n, t in unstable[:50]]
    if broken := [(n, r["infrastructure"]) for n, r in results.items() if r.get("infrastructure")]:
        lines += ["", "## Projects that could not be prepared (network or repository)", ""] + [f"- {n}: {e}" for n, e in broken]
    lines += ["", "## Measures", "", "Only a hint: a shared machine, a single run.", "",
              "| Project | cold rustc | cold ftlr | change rustc | change ftlr | memory rustc | memory ftlr |",
              "|---|--:|--:|--:|--:|--:|--:|"]
    for name, r in results.items():
        m = r.get("measures", {})
        cell = lambda key, unit: f"{m[key]} {unit}" if key in m else ""
        lines.append(f"| {name} | {cell('rustc_cold_s', 's')} | {cell('ftlr_cold_s', 's')} | "
                     f"{cell('rustc_edit_s', 's')} | {cell('ftlr_edit_s', 's')} | "
                     f"{cell('rustc_cold_mb', 'MB')} | {cell('ftlr_cold_mb', 'MB')} |")
    return "\n".join(lines) + "\n"


def accept(results, expected, worse_reason=None, today=None):
    """The new expected.json with the progress of the results. A step back needs a reason."""
    regressions, _, warnings = compare(results, expected)
    worse = regressions + warnings
    if regressions and not worse_reason:
        what = ", ".join(f"{p} {level}" for p, level, _, _ in regressions)
        raise ValueError(f"a step back is not written down ({what}): add --allow-worse \"reason\"")
    new = {"schema": SCHEMA, "toolchain": expected.get("toolchain", ""),
           "projects": dict(expected.get("projects", {})), "worse": list(expected.get("worse", []))}
    for name, result in results.items():
        old = new["projects"].get(name)
        levels = dict(old["levels"]) if old else {}
        for level, now in verdicts(result).items():
            before = levels.get(level)
            # Progress and first measures are kept, a step back only with a reason.
            if before is None or now == PASS or (before != PASS and now in (FAIL, FLAKY)):
                levels[level] = now
            elif before == PASS and worse_reason:
                levels[level] = now
        entry = {"rev": result["rev"], "levels": levels}
        tests = (result.get("tests") or {}).get("passed", 0)
        best = max(tests, (old or {}).get("tests_passed", 0) if not worse_reason else 0)
        if best:
            entry["tests_passed"] = best
        new["projects"][name] = entry
        new["toolchain"] = result["toolchain"].get("rustc", new["toolchain"])
    if worse_reason:
        date = today or datetime.date.today().isoformat()
        new["worse"] += [{"project": p, "level": level, "from": before, "to": now,
                          "reason": worse_reason, "date": date} for p, level, before, now in worse]
    new["projects"] = dict(sorted(new["projects"].items()))
    return new
