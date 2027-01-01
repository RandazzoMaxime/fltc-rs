#!/usr/bin/env python3
"""Mesure les constructions d'une app avec rustc et ftlr : à froid, puis après une modification.

    bench/app.py --app DOSSIER --cible DOSSIER --quoi rustc|ftlr [--check] [--froid] [--tours N] [--release] \\
        [--modif NOM FICHIER "pub fn nom("]... -- ARGUMENTS DE CARGO

`--modif` nomme une fonction par son fichier dans l'app et le début de sa ligne. Chaque modification change ce que
fait le corps de cette fonction, puis le fichier est remis tel quel.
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
    cmd = ["cargo"] + (["ftlr"] if a.quoi == "ftlr" else []) + (["check"] if a.check else ["build"]) + a.cargo + list(extra) + (["--release"] if a.release else [])
    env = dict(os.environ, CARGO_TARGET_DIR=a.cible)
    if a.quoi == "ftlr":
        env["FTLR_WAIT"] = "1" if a.attendre else "0"
    before = os.times()
    start = time.monotonic()
    r = subprocess.run(cmd, cwd=a.app, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    wall = time.monotonic() - start
    after = os.times()
    if r.returncode:
        sys.exit(r.stdout[-6000:])
    # Le temps annoncé par cargo exclut l'écriture de l'image, faite pendant que l'utilisateur continue.
    said = re.findall(r"target\(s\) in (?:(\d+)m )?([\d.]+)s", r.stdout)
    cargo = float(said[-1][0] or 0) * 60 + float(said[-1][1]) if said else wall
    cpu = after.children_user + after.children_system - before.children_user - before.children_system
    return {"mur": round(wall, 2), "cargo": cargo, "cpu": round(cpu, 1)}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--app", required=True)
    p.add_argument("--cible", required=True)
    p.add_argument("--quoi", choices=["rustc", "ftlr"], required=True)
    p.add_argument("--check", action="store_true", help="vérifie sans compiler : cargo check ou cargo ftlr check")
    p.add_argument("--froid", action="store_true", help="efface la cible et mesure de zéro")
    p.add_argument("--release", action="store_true")
    p.add_argument("--attendre", action="store_true", help="ftlr : attendre que l'image soit écrite entre deux tours")
    p.add_argument("--tours", type=int, default=3)
    p.add_argument("--modif", nargs=3, action="append", default=[], metavar=("NOM", "FICHIER", "DEBUT"))
    p.add_argument("cargo", nargs="*", help="après `--` : ce que cargo doit construire, comme -p app --bin app")
    a = p.parse_args()
    out = {}
    if a.froid:
        shutil.rmtree(a.cible, ignore_errors=True)
        out["à froid"] = [build(a)]
        print(json.dumps(out, ensure_ascii=False), flush=True)
    build(a)
    out["sans changement"] = [build(a)]
    for name, file, line in a.modif if a.tours else []:
        path = os.path.join(a.app, file)
        with open(path) as f:
            text = f.read()
        head = re.search(re.escape(line) + r".*\{$", text, re.M) or re.search(re.escape(line), text)
        assert head, f"{file} : {line} introuvable"
        try:
            out[name] = []
            for k in range(a.tours):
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
