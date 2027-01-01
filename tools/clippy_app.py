#!/usr/bin/env python3
"""Compares the JSON of `cargo ftlr clippy` with that of `cargo clippy`, by lint, file, line and column.

    clippy_app.py REFERENCE.json OURS.json [-v LINT]

Only lints that ftlr has are judged: those of the table of docs/clippy.md (`--all` shows the others, too)."""
import collections, json, os, re, sys

def have():
    rules = os.path.join(os.path.dirname(__file__), "..", "crates", "ftl-lint", "src", "rules")
    names = set()
    for f in os.listdir(rules):
        text = open(os.path.join(rules, f)).read()
        names |= set(re.findall(r'lint\("([^"]+)"', text)) | set(re.findall(r'name: "([^"]+)"', text))
    return names | {"unfulfilled_lint_expectations"}

def read(path):
    found = {}
    for line in open(path):
        if not line.startswith("{"):
            continue
        d = json.loads(line)
        m = d.get("message")
        if d.get("reason") != "compiler-message" or not m.get("code"):
            continue
        spans = [s for s in m["spans"] if s["is_primary"]]
        if spans:
            s = spans[0]
            found[(m["code"]["code"], s["file_name"], s["line_start"], s["column_start"])] = m["level"]
    return found

def main():
    ref, ours = read(sys.argv[1]), read(sys.argv[2])
    rules = have()
    table = collections.defaultdict(lambda: [0, 0, 0])
    for key in set(ref) | set(ours):
        table[key[0]][0 if key in ref and key in ours else 1 if key in ref else 2] += 1
    total = [0, 0, 0]
    others = 0
    print(f"{'lint':45} found missed extra")
    for lint, row in sorted(table.items(), key=lambda x: -sum(x[1])):
        if lint not in rules:
            others += row[1]
            if "--all" not in sys.argv:
                continue
        else:
            total = [a + b for a, b in zip(total, row)]
        print(f"{lint:45} {row[0]:5} {row[1]:6} {row[2]:5}")
    n = total[0] + total[1]
    print(f"total of our lints: {total[0]} of {n} found ({100 * total[0] / max(n, 1):.1f} %), {total[2]} extra; {others} of lints that we do not have")
    if "-v" in sys.argv:
        lint = sys.argv[sys.argv.index("-v") + 1]
        for name, keys in (("missed", set(ref) - set(ours)), ("extra", set(ours) - set(ref))):
            for k in sorted(k for k in keys if k[0] == lint)[:30]:
                print(name, f"{k[1]}:{k[2]}:{k[3]}")

if __name__ == "__main__":
    main()
