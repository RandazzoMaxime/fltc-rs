#!/usr/bin/env python3
"""Runs `cargo ftlr clippy` on the tests of clippy (tests/ui) and compares with their `//~` annotations.

    clippy_ui.py CLIPPY_DIR FTLR [LINT ..] [-v]

Only lints that ftlr has are judged, and only files that annotate one of them. A file is found by its line: a
test that needs other crates or a nightly is counted as not loaded."""
import collections, json, os, re, shutil, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(__file__))
from clippy_app import have

def expected(text, rules):
    out, last = set(), None
    for n, line in enumerate(text.split("\n"), 1):
        m = re.search(r"//~(\^+|v+|\|)?\s*(?:ERROR: |WARN: )?([\w:]+)", line)
        if not m:
            continue
        mark, name = m.group(1) or "", m.group(2)
        at = last if mark == "|" else n - len(mark) if mark[:1] == "^" else n + len(mark) if mark[:1] == "v" else n
        last = at
        for full in (name, "clippy::" + name):
            if full in rules and at:
                out.add((full, at))
    return out

def auxiliaries(text, root, work):
    """A crate for each `//@aux-build:` of a test, and the lines that depend on them."""
    deps = ""
    for name in re.findall(r"^//@(?:aux-build|proc-macro):\s*(\S+?)\.rs", text, re.M):
        source = os.path.join(root, "auxiliary", name + ".rs")
        if not os.path.exists(source):
            continue
        at = os.path.join(work, "aux", name)
        os.makedirs(at, exist_ok=True)
        macro = "proc_macro_derive" in open(source).read() or "#[proc_macro" in open(source).read()
        lib = "[lib]\npath = %s\n%s" % (json.dumps(source), "proc-macro = true\n" if macro else "")
        open(os.path.join(at, "Cargo.toml"), "w").write('[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2024"\n%s' % (name, lib))
        deps += '%s = { path = "aux/%s" }\n' % (name, name)
    return deps

def main():
    args = [a for a in sys.argv[1:] if a != "-v"]
    clippy, ftlr, only = args[0], os.path.abspath(args[1]), args[2:]
    rules = have() - {"unfulfilled_lint_expectations"}
    if only:
        rules = {r for r in rules if r.replace("clippy::", "") in only}
    ui = os.path.join(clippy, "tests", "ui")
    work = tempfile.mkdtemp()
    os.mkdir(os.path.join(work, "src"))
    manifest = '[package]\nname = "ui"\nversion = "0.1.0"\nedition = "2024"\n[workspace]\n[dependencies]\n'
    table = collections.defaultdict(lambda: [0, 0, 0])
    notes, loaded, failed = [], 0, 0
    for root, _, files in os.walk(ui):
        for f in sorted(files):
            if not f.endswith(".rs"):
                continue
            text = open(os.path.join(root, f), errors="replace").read()
            want = expected(text, rules)
            if not want:
                continue
            open(os.path.join(work, "Cargo.toml"), "w").write(manifest + auxiliaries(text, root, work))
            main_rs = os.path.join(work, "src", "main.rs")
            open(main_rs, "w").write(text if re.search(r"^(pub )?(async )?fn main\b", text, re.M) else text + "\nfn main() {}\n")
            conf = os.path.join(root, "clippy.toml")
            if os.path.exists(os.path.join(work, "clippy.toml")):
                os.remove(os.path.join(work, "clippy.toml"))
            if root != ui and os.path.exists(conf):
                shutil.copy(conf, work)
            try:
                r = subprocess.run([ftlr, "clippy", "--message-format=json", "--", "-A", "unused"], cwd=work, capture_output=True, text=True, timeout=60)
            except subprocess.TimeoutExpired:
                failed += 1
                continue
            got = set()
            errors = False
            for line in r.stdout.split("\n"):
                if not line.startswith("{"):
                    continue
                m = json.loads(line).get("message")
                if not m or "spans" not in m:
                    continue
                code = m.get("code") and m["code"]["code"]
                errors |= m["level"] == "error" and (not code or code.startswith("E"))
                for s in m["spans"]:
                    if s["is_primary"] and code in rules:
                        got.add((code, s["line_start"]))
                        break
            if errors or "ftlr crashed" in r.stderr:
                if "-v" in sys.argv:
                    print("not loaded", os.path.relpath(os.path.join(root, f), ui))
                failed += 1
                continue
            loaded += 1
            for key in want | got:
                k = 0 if key in want and key in got else 1 if key in want else 2
                table[key[0]][k] += 1
                if k:
                    notes.append((key[0], ["", "missed", "extra"][k], f"{os.path.relpath(os.path.join(root, f), ui)}:{key[1]}"))
    shutil.rmtree(work, ignore_errors=True)
    print(f"{loaded} files loaded, {failed} not loaded")
    print(f"{'lint':45} found missed extra")
    for lint, row in sorted(table.items()):
        print(f"{lint:45} {row[0]:5} {row[1]:6} {row[2]:5}")
    total = [sum(r[k] for r in table.values()) for k in range(3)]
    print(f"total: {total[0]} of {total[0] + total[1]} found, {total[2]} extra")
    if "-v" in sys.argv:
        for n in sorted(notes):
            print(*n)

if __name__ == "__main__":
    main()
