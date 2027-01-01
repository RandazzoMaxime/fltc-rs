#!/usr/bin/env python3
"""Random changes of all kinds in a workspace of four crates, each built from what an earlier build left.

    tools/changes.py [--steps N] [--seed N] [--rustc N] [--dir DIR] [--target TRIPLE] [--held N]

After each step the program is built with the kept build and without it (`FTLR_KEPT=0`), and every Nth
time also with rustc; what they print and return must be the same, and whether they build at all. Needs
`cargo build --release` first (`FTLR=PATH` names another cargo-ftlr). The counts at the end tell how often
each kind of change was patched in.

With `--target x86_64-pc-windows-msvc` or `-gnu` the programs are built for Windows and run under Wine
(for `-msvc`, after `eval "$(cargo xwin env --target ..)"`); the exit code is 2 if no change at all was
taken in place. Every `--held` steps the program can not be replaced: it is running, or it is immutable
(`chattr +i`, as root), in turn. A running program must go on as before, and a build that can not write
must say so and leave the file whole.
"""

import argparse, os, random, re, shutil, subprocess, sys, time
from collections import Counter
from pathlib import Path

import probes
from targets import WINDOWS, Target

ROOT = Path(__file__).resolve().parent.parent
CRATES = ["base", "mid", "top", "app"]

# Types of fields: how to make one from `x` and a number, and how to add one up.
TYPES = {
    "u64": ("x % 5 + {i}", "{f}"),
    "u32": ("(x % 7) as u32 + {i}", "{f} as u64"),
    "u16": ("(x % 9) as u16 + {i}", "{f} as u64"),
    "(u8, u16)": ("({i}, (x % 9) as u16)", "({f}.0 as u64 + {f}.1 as u64 * 3)"),
    "Option<u32>": ("Some((x % 11) as u32 + {i})", "{f}.map_or(3, |v| v as u64)"),
    "String": ('"y".repeat((x % 4) as usize + {i})', "{f}.len() as u64"),
    "Vec<u16>": ("vec![{i}u16; (x % 3) as usize + 1]", "{f}.iter().map(|&b| b as u64).sum::<u64>()"),
}
# Mostly such that need nothing to drop them, which a patch takes.
WEIGHTS = [4, 4, 3, 2, 2, 1, 1]


class Model:
    """The workspace, from which the sources are written."""

    def __init__(self, rng):
        self.rng = rng
        self.n = 0
        # Per crate: free functions, constants, methods of its struct, extra items.
        self.fns = {c: [] for c in CRATES}
        self.consts = {c: [] for c in CRATES}
        self.methods = {c: [] for c in CRATES}
        self.fields = {c: [("a", "u64")] for c in CRATES}
        # Further fields of the generic `G<T>`.
        self.generic = {c: [] for c in CRATES}
        # Variants of the enum `E`: name and the type of what it holds, if it holds something.
        self.variants = {c: [("One", None)] for c in CRATES}
        # Traits that `S` derives, further ones.
        self.derives = {c: [] for c in CRATES}
        self.statics = {c: [{"name": f"ST_{c.upper()}", "value": 7}] for c in CRATES}
        # Fields of the tuple struct `Tu`.
        self.tuples = {c: ["u64"] for c in CRATES}
        # What `S` has of other traits.
        self.traits = {c: set() for c in CRATES}
        self.uses = {c: [] for c in CRATES}
        self.impls = {c: [] for c in CRATES}
        # Functions that return `impl Area` or `impl Fn`.
        self.hides = {c: [] for c in CRATES}
        self.comments = {c: 0 for c in CRATES}
        self.tests = {c: [] for c in CRATES}
        # Further `impl S` blocks, some before the first one.
        self.blocks = {c: [] for c in CRATES}
        # Associated constants of `S`.
        self.assoc = {c: [] for c in CRATES}
        # The module `probe`, see probes.py.
        self.probes = {c: probes.new(rng) for c in CRATES}
        for c in CRATES:
            for _ in range(3):
                self.add_fn(c)
            self.add_const(c)
            self.add_method(c)
            self.add_hide(c)

    def new(self, what):
        self.n += 1
        return f"{what}{self.n}"

    def below(self, c):
        return CRATES[: CRATES.index(c) + 1]

    def path(self, at, c):
        return "crate" if at == c else c

    def all_methods(self, c):
        return self.methods[c] + [m for b in self.blocks[c] for m in b["methods"]]

    def a_const(self, c):
        all = [(d, k) for d in self.below(c) for k in self.consts[d]]
        return self.rng.choice(all) if all else None

    def add_const(self, c):
        # Some are named outside of bodies: by a static, or by an array length.
        sized = self.rng.random() < 0.15
        self.consts[c].append({"name": self.new("K").upper(), "value": self.rng.randrange(1, 90), "pub": True, "sized": sized})

    def body(self, c, older):
        """Terms of a sum; `older` are the functions that may be called."""
        terms = [str(self.rng.randrange(1, 50))]
        for _ in range(self.rng.randrange(0, 4)):
            kind = self.rng.choice(["const", "call", "call", "method", "line", "panic", "generic", "closure", "macro", "text", "hide", "hide", "array", "assoc", "area", "field", "fru", "pattern", "wrapped", "wrapped", "equal", "gen", "local", "local", "match", "derived", "static", "tuple", "taken"])
            if kind == "array" and self.a_const(c):
                d, k = self.a_const(c)
                terms.append(("array", d, k["name"]))
            elif kind in ("field", "fru", "pattern", "wrapped", "equal", "gen"):
                d = self.rng.choice(self.below(c))
                terms.append((kind, d, self.rng.choice(self.fields[d])[0]))
            elif kind in ("local", "match", "derived", "tuple", "taken"):
                terms.append((kind, self.rng.choice(self.below(c))))
            elif kind == "static":
                d = self.rng.choice(self.below(c))
                terms.append(("static", d, self.statics[d][0]["name"]))
            elif kind == "assoc":
                ds = [(d, a) for d in self.below(c) for a in self.assoc[d]]
                if ds:
                    d, a = self.rng.choice(ds)
                    terms.append(("assoc", d, a["name"]))
            elif kind == "area":
                # A later `impl S` may have a method of this name, which comes before that of the trait.
                terms.append(("area", self.rng.choice(self.below(c))))
            elif kind == "const" and self.a_const(c):
                d, k = self.a_const(c)
                terms.append(("const", d, k["name"]))
            elif kind == "call" and older:
                d, f = self.rng.choice(older)
                terms.append(("call", d, f["name"]))
            elif kind == "method":
                ds = [(d, m) for d in self.below(c) for m in self.all_methods(d)]
                if ds:
                    d, m = self.rng.choice(ds)
                    terms.append(("method", d, m["name"]))
            elif kind in ("line", "panic", "closure", "macro", "text"):
                terms.append((kind,))
            elif kind == "hide":
                ds = [(d, h) for d in self.below(c)[:-1] for h in self.hides[d]]
                if ds:
                    d, h = self.rng.choice(ds)
                    terms.append(("hide", d, h["name"]))
            elif kind == "generic":
                terms.append(("generic", self.rng.choice(self.below(c))))
        return terms

    def fns_before(self, c, f=None):
        out = []
        for d in self.below(c):
            for g in self.fns[d]:
                if g is f:
                    return out
                out.append((d, g))
        return out

    def add_fn(self, c):
        f = {"name": self.new("f"), "params": 1, "ret": "u64", "body": None, "takes": self.rng.random() < 0.2}
        f["body"] = self.body(c, self.fns_before(c))
        self.fns[c].append(f)
        return f

    def add_method(self, c):
        m = {"name": self.new("m"), "params": 1, "body": self.rng.randrange(1, 30)}
        self.methods[c].append(m)
        return m

    def add_hide(self, c):
        self.hides[c].append({"name": self.new("h"), "of": self.rng.choice(self.below(c)), "k": self.rng.randrange(1, 40), "fn": self.rng.choice([0, 0, 1, 2, 3]), "body": self.body(c, self.fns_before(c))})

    def term(self, c, t):
        if isinstance(t, str):
            return t
        k = t[0]
        if k == "const":
            d = t[1]
            return f"{self.path(c, d)}::{t[2]} as u64"
        if k == "field":
            d, name = t[1], t[2]
            ty = next((ty for f, ty in self.fields[d] if f == name), None)
            return "6" if ty is None else TYPES[ty][1].format(f=f"{self.path(c, d)}::S::new(x).{name}")
        if k == "fru":
            p = self.path(c, t[1])
            return f"({{ let s = {p}::S {{ a: x % 13, ..{p}::S::new(x) }}; s.a }})"
        if k == "pattern":
            p = self.path(c, t[1])
            return f"({{ let {p}::S {{ a, .. }} = {p}::S::new(x % 17); a }})"
        if k == "wrapped":
            # Holds `S` in all ways, which is not named here.
            p = self.path(c, t[1])
            return f"({{ let w = {p}::wrap(x % 8); w.v.len() as u64 + std::mem::size_of_val(&w) as u64 * 100 + {p}::weigh(&w) }})"
        if k == "equal":
            p = self.path(c, t[1])
            return f"({p}::S::new(x % 3) == {p}::S::new(1)) as u64"
        if k == "gen":
            p = self.path(c, t[1])
            return f"({{ let g = {p}::gen(x as u32); g.t as u64 + std::mem::size_of_val(&g) as u64 }})"
        if k == "array":
            return f"[0u8; {self.path(c, t[1])}::{t[2]} as usize].len() as u64"
        if k == "local":
            # Items of its own, which a body that is only typed again may have.
            p = self.path(c, t[1])
            return (f"{{ struct L {{ v: u64 }} impl L {{ fn g(&self) -> u64 {{ self.v + 1 }} }} enum N {{ Q }} const C: u64 = 3; "
                    f"fn h(a: u64) -> u64 {{ a * 2 }} use std::cmp::max; #[cfg(any())] let gone = 1; macro_rules! m {{ () => {{ fn made() -> u64 {{ 2 }} }} }} m!(); "
                    f"let l = L {{ v: {p}::S::new(x % 5).a }}; let n = match N::Q {{ N::Q => made() }}; l.g() + h(C) + n + max(1, {p}::tu(x % 3).0) }}")
        if k == "match":
            p, d = self.path(c, t[1]), t[1]
            name, ty = self.variants[d][-1]
            value = f"{p}::E::{name}" + ("" if ty is None else "(" + TYPES[ty][0].format(i=2) + ")")
            pattern = f"{p}::E::{name}" + ("" if ty is None else "(v)")
            add = "5" if ty is None else TYPES[ty][1].format(f="v")
            return f"(match {value} {{ {pattern} => {add}, {p}::E::One {{ .. }} => 1, _ => 2 }})"
        if k == "derived":
            p, d = self.path(c, t[1]), t[1]
            out = [f"({p}::S::new(x % 3) < {p}::S::new(1)) as u64" if "PartialOrd" in self.derives[d] else "4"]
            if "Hash" in self.derives[d]:
                out.append(f"{{ let mut h = std::collections::hash_map::DefaultHasher::new(); std::hash::Hash::hash(&{p}::S::new(x % 4), &mut h); std::hash::Hasher::finish(&h) % 100 }}")
            return " + ".join(out)
        if k == "taken":
            # What the impls of other traits give, if there are such.
            p, d = self.path(c, t[1]), t[1]
            out = []
            if "From" in self.traits[d]:
                out.append(f"{{ let s: {p}::S = (x % 5).into(); s.a + {p}::S::from(3u64).a }}")
            if "Default" in self.traits[d]:
                out.append(f"<{p}::S>::default().a")
            if "PartialEq" in self.traits[d]:
                out.append(f"({p}::Tu(1{''.join(', Default::default()' for _ in self.tuples[d][1:])}) == {p}::tu(x % 2)) as u64")
            if "Display" in self.traits[d]:
                out.append(f"format!(\"{{}}\", {p}::S::new(x % 30)).len() as u64")
            if "Iterator" in self.traits[d]:
                out.append(f"{p}::S::new(x % 4).map(|v| v * 3).sum::<u64>()")
            for trait, f in [("Named", "named"), ("Debug", "debugged"), ("Add", "added"), ("FromStr", "parsed"), ("AsRef", "seen")]:
                if trait in self.traits[d]:
                    out.append(f"{p}::{f}(x % 8)")
            if "FromE" in self.traits[d]:
                out.append(f"{p}::P::from({p}::E::One).0")
            if "FromTu" in self.traits[d]:
                out.append(f"{{ let t: {p}::P = {p}::tu(x % 5).into(); t.0 }}")
            out.append(f"{p}::cloned(x % 5)")
            return " + ".join(out)
        if k == "static":
            return f"{self.path(c, t[1])}::{t[2]}"
        if k == "tuple":
            p, d = self.path(c, t[1]), t[1]
            names = [f"t{i}" for i in range(len(self.tuples[d]))]
            used = " + ".join(TYPES[ty][1].format(f=n) for n, ty in zip(names, self.tuples[d]))
            return f"({{ let {p}::Tu({', '.join(names)}) = {p}::tu(x % 6); {used} + {p}::tu(2).0 }})"
        if k == "assoc":
            d, name = t[1], t[2]
            return f"{self.path(c, d)}::S::{name}" if any(a["name"] == name for a in self.assoc[d]) else "5"
        if k == "area":
            return f"{self.path(c, t[1])}::S::new(x).area()"
        if k == "call":
            d, name = t[1], t[2]
            f = next((f for f in self.fns[d] if f["name"] == name), None)
            if f is None:
                return "7"
            args = ", ".join([f"x % {i + 3}" for i in range(f["params"])] + [f"{self.path(c, d)}::S::new(x % 4)"] * f["takes"])
            return f"({self.path(c, d)}::{name}({args}) as u64)"
        if k == "method":
            d, name = t[1], t[2]
            m = next((m for m in self.all_methods(d) if m["name"] == name), None)
            if m is None:
                return "9"
            args = ", ".join(str(i + 2) for i in range(m["params"]))
            return f"{self.path(c, d)}::S::new(x).{name}({args})"
        if k == "text":
            return "format!(\"{x} {r:>4}\").len() as u64"
        if k == "hide":
            d, name = t[1], t[2]
            h = next((h for h in self.hides[d] if h["name"] == name), None)
            if h is None:
                return "3"
            call = f"{self.path(c, d)}::{name}(x % 6)"
            return [f"{'crate' if c == 'base' else 'base'}::Area::double(&{call})", f"{call}(2)", f"{call}(2)", f"{call}.fold(1u64, u64::wrapping_add)"][h["fn"]]
        if k == "line":
            return "line!() as u64"
        if k == "panic":
            return "crate::caught(|| panic!(\"at {x}\"))"
        if k == "closure":
            return "{ let g = |y: u64| y.wrapping_mul(3) ^ x; g(5) % 1000 }"
        if k == "macro":
            return "crate::twice!(x % 100)"
        if k == "generic":
            d = t[1]
            return f"{self.path(c, d)}::total(&[{self.path(c, d)}::S::new(1), {self.path(c, d)}::S::new(x % 9)])"
        raise ValueError(t)

    def sum(self, c, terms):
        return "".join(f"    r = r.wrapping_mul(31).wrapping_add({self.term(c, t)});\n" for t in terms)

    def source(self, c):
        deps = self.below(c)[:-1]
        s = "#![allow(unused)]\npub mod probe;\n"
        s += "".join(f"use {d}::Area;\n" for d in deps[:1])
        for d, name in self.uses[c]:
            s += f"use {d}::{name};\n"
        s += "".join(f"// comment {i}\n" for i in range(self.comments[c]))
        s += "#[macro_export]\nmacro_rules! twice { ($e:expr) => {{ let v: u64 = $e; v * 2 }} }\n" if c == "base" else "pub use base::twice;\n"
        s += """pub fn caught(f: fn()) -> u64 {
    std::panic::set_hook(Box::new(|p| println!("panic {} {:?}", p.location().map_or(0, |l| l.line()), p.payload().downcast_ref::<String>())));
    let r = std::panic::catch_unwind(f).is_err();
    let _ = std::panic::take_hook();
    r as u64
}
""".replace("f: fn()", "f: impl FnOnce() + std::panic::UnwindSafe")
        if c == "base":
            s += "pub trait Area {\n    fn area(&self) -> u64;\n    fn double(&self) -> u64 { self.area() * 2 }\n}\n"
        fields = self.fields[c]
        derived = ["Clone", "Debug"] + ([] if "Default" in self.traits[c] else ["Default"]) + ["PartialEq"] + self.derives[c]
        s += f"#[derive({', '.join(derived)})]\npub struct S {{\n" + "".join(f"    pub {f}: {ty},\n" for f, ty in fields) + "}\n"
        rest = "".join(f", {f}: " + TYPES[ty][0].format(i=i) for i, (f, ty) in enumerate(fields[1:]))
        s += "pub struct W {\n    pub one: S,\n    pub v: Vec<S>,\n    pub b: Box<S>,\n    pub o: Option<S>,\n    pub tag: u16,\n}\n"
        s += "pub fn wrap(x: u64) -> W {\n    W { one: S::new(x), v: vec![S::new(1), S::new(x)], b: Box::new(S::new(2)), o: Some(S::new(3)), tag: 7 }\n}\n"
        s += "pub fn weigh(w: &W) -> u64 {\n    Area::area(&w.one) + Area::area(&*w.b) * 3 + w.v.iter().map(Area::area).sum::<u64>() * 5 + w.o.as_ref().map_or(0, Area::area) * 7\n}\n".replace("Area::", ("Area" if c == "base" else "base::Area") + "::")
        s += "#[derive(Clone, Debug)]\npub struct G<T> {\n    pub t: T,\n" + "".join(f"    pub {f}: {ty},\n" for f, ty in self.generic[c]) + "}\n"
        more = "".join(f", {f}: " + TYPES[ty][0].format(i=i) for i, (f, ty) in enumerate(self.generic[c]))
        s += f"pub fn gen(t: u32) -> G<u32> {{\n    let x = t as u64;\n    G {{ t{more} }}\n}}\n"
        early = [b for b in self.blocks[c] if b["early"]]
        s += "".join(self.block(b) for b in early)
        s += "impl S {\n    pub fn new(x: u64) -> S {\n        S { a: x" + rest + " }\n    }\n"
        for m in self.methods[c]:
            params = "".join(f", p{i}: u64" for i in range(m["params"]))
            used = "".join(f" + p{i}" for i in range(m["params"]))
            s += f"    pub fn {m['name']}(&self{params}) -> u64 {{\n        self.a.wrapping_add({m['body']}){used} + line!() as u64\n    }}\n"
        s += "".join(f"    pub const {a['name']}: u64 = {a['value']};\n" for a in self.assoc[c])
        s += "}\n"
        s += "".join(self.block(b) for b in self.blocks[c] if not b["early"])
        area = " + ".join(TYPES[ty][1].format(f=f"self.{f}") for f, ty in fields)
        trait = "Area" if c == "base" else "base::Area"
        s += f"impl {trait} for S {{\n    fn area(&self) -> u64 {{\n        {area}\n    }}\n}}\n"
        for t in self.impls[c]:
            s += f"#[derive(Default)]\npub struct {t};\nimpl {trait} for {t} {{\n    fn area(&self) -> u64 {{ {len(t)} }}\n}}\n"
        s += f"pub fn total<T: {trait}>(all: &[T]) -> u64 {{\n    all.iter().map({trait}::double).sum()\n}}\n"
        arms = "".join(f"        E::{v}{'' if ty is None else '(..)'} => {i},\n" for i, (v, ty) in enumerate(self.variants[c]))
        s += "#[derive(Clone, Copy, Debug)]\npub enum E {\n" + "".join(f"    {v}{'' if ty is None else f'({ty})'},\n" for v, ty in self.variants[c]) + "}\n"
        s += "".join(f"pub static {k['name']}: u64 = {k['value']};\n" for k in self.statics[c])
        tys = self.tuples[c]
        given = ", ".join(TYPES[ty][0].format(i=i) for i, ty in enumerate(tys))
        s += f"#[derive(Clone, Debug)]\npub struct Tu({', '.join('pub ' + ty for ty in tys)});\npub fn tu(x: u64) -> Tu {{\n    Tu({given})\n}}\n"
        traits = self.traits[c]
        if "From" in traits:
            s += "impl From<u64> for S {\n    fn from(x: u64) -> S {\n        S::new(x + 1)\n    }\n}\n"
        if "Default" in traits:
            s += "impl Default for S {\n    fn default() -> Self {\n        Self::new(6)\n    }\n}\n"
        if "PartialEq" in traits:
            s += "impl PartialEq for Tu {\n    fn eq(&self, other: &Tu) -> bool {\n        self.0 == other.0\n    }\n}\n"
        if "Display" in traits:
            s += "impl std::fmt::Display for S {\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        write!(f, \"S{}\", self.a)\n    }\n}\n"
        # `P` has few impls; what a reference to it clones to is another type once it is `Clone` itself.
        s += "pub struct P(pub u64);\npub trait Kin {\n    fn kin(&self) -> u64;\n}\nimpl Kin for P {\n    fn kin(&self) -> u64 { 1 }\n}\n"
        s += "impl<'a> Kin for &'a P {\n    fn kin(&self) -> u64 { 2 }\n}\nfn kin_of<T: Kin>(t: T) -> u64 {\n    t.kin()\n}\n"
        s += "pub fn cloned(x: u64) -> u64 {\n    let p = P(x);\n    let r = &p;\n    let c = r.clone();\n    kin_of(c) * 100 + p.0\n}\n"
        s += "pub trait Named {\n    fn id(&self) -> u64;\n    fn twofold(&self) -> u64 { self.id() * 2 }\n}\n"
        s += "pub trait Label {\n    fn label(&self) -> u64;\n}\nimpl<T: Named> Label for T {\n    fn label(&self) -> u64 { self.twofold() + 3 }\n}\n"
        if "FromE" in traits:
            s += "impl From<E> for P {\n    fn from(_: E) -> P {\n        P(3)\n    }\n}\n"
        if "FromTu" in traits:
            s += "impl From<Tu> for P {\n    fn from(t: Tu) -> P {\n        P(t.0 + 1)\n    }\n}\n"
        if "Clone" in traits:
            s += "impl Clone for P {\n    fn clone(&self) -> P {\n        P(self.0 + 1)\n    }\n}\n"
        if "Named" in traits:
            s += "impl Named for P {\n    fn id(&self) -> u64 {\n        self.0 + 4\n    }\n}\n"
            s += "pub fn named(x: u64) -> u64 {\n    P(x).twofold() + P(x).label() * 7 + P(x + 1).id()\n}\n"
        if "Debug" in traits:
            s += "impl std::fmt::Debug for P {\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        f.debug_tuple(\"P\").field(&self.0).finish()\n    }\n}\n"
            s += "pub fn debugged(x: u64) -> u64 {\n    format!(\"{:?}\", P(x)).len() as u64\n}\n"
        if "Add" in traits:
            s += "impl std::ops::Add<u64> for P {\n    type Output = P;\n    fn add(self, o: u64) -> P {\n        P(self.0 * 3 + o)\n    }\n}\n"
            s += "pub fn added(x: u64) -> u64 {\n    (P(x) + 2).0\n}\n"
        if "FromStr" in traits:
            s += "impl std::str::FromStr for P {\n    type Err = std::num::ParseIntError;\n    fn from_str(s: &str) -> Result<P, Self::Err> {\n        Ok(P(s.parse()?))\n    }\n}\n"
            s += "pub fn parsed(x: u64) -> u64 {\n    format!(\"{x}\").parse::<P>().map_or(0, |p| p.0 + 1)\n}\n"
        if "AsRef" in traits:
            s += "impl AsRef<u64> for P {\n    fn as_ref(&self) -> &u64 {\n        &self.0\n    }\n}\n"
            s += "pub fn seen(x: u64) -> u64 {\n    *P(x).as_ref() + 9\n}\n"
        if "Iterator" in traits:
            s += "impl Iterator for S {\n    type Item = u64;\n    fn next(&mut self) -> Option<u64> {\n        self.a = self.a.checked_sub(1)?;\n        Some(self.a)\n    }\n}\n"
        s += "pub fn which(e: E) -> u64 {\n    match e {\n" + arms + "    }\n}\n"
        for k in self.consts[c]:
            s += f"pub const {k['name']}: u32 = {k['value']};\n"
            if k["sized"]:
                s += f"pub static A_{k['name']}: [u8; {k['name']} as usize] = [1; {k['name']} as usize];\n"
        for f in self.fns[c]:
            trait = "Area" if c == "base" else "base::Area"
            params = ", ".join([("x: u64" if i == 0 else f"y{i}: u64") for i in range(f["params"])] + [f"z: impl {trait}"] * f["takes"])
            x = "" if f["params"] else "    let x = 4u64;\n"
            used = "".join(f"    r = r.wrapping_add(y{i});\n" for i in range(1, f["params"]))
            used += f"    r = r.wrapping_add({trait}::area(&z));\n" if f["takes"] else ""
            ret = f["ret"]
            s += f"pub fn {f['name']}({params}) -> {ret} {{\n{x}    let mut r = 0u64;\n{used}{self.sum(c, f['body'])}    r as {ret}\n}}\n"
        for h in self.hides[c]:
            trait = "Area" if c == "base" else "base::Area"
            of = f"{self.path(c, h['of'])}::S::new(r.wrapping_add({h['k']}))"
            if h["fn"] == 1:
                ret, value = "Fn(u64) -> u64", f"move |y| y.wrapping_add(r) ^ {h['k']}"
            elif h["fn"] == 2:
                ret, value = "Fn(u64) -> u64", f"{{ let s = {of}; let q = [r, 2]; move |y| q.iter().map(|v| v.wrapping_add(y)).fold(s.a, |a, b| a ^ b) }}"
            elif h["fn"] == 3:
                ret, value = "Iterator<Item = u64>", f"{{ let s = {of}; (0..3u64).map(move |i| s.a.wrapping_add(i)).filter(move |v| *v != {h['k']}) }}"
            else:
                ret, value = trait, of
            s += f"pub fn {h['name']}(x: u64) -> impl {ret} {{\n    let mut r = 0u64;\n{self.sum(c, h['body'])}    {value}\n}}\n"
        if self.tests[c]:
            s += "#[cfg(test)]\nmod tests {\n" + "".join(f"    #[test]\n    fn {t}() {{}}\n" for t in self.tests[c]) + "}\n"
        if c == "app":
            s += probes.main_source(CRATES)
            s += "fn main() {\n"
            # Waits here while the next build replaces the program.
            s += "    if std::env::var_os(\"PROBE_HOLD\").is_some() {\n        println!(\"holding\");\n"
            s += "        std::io::stdin().read_line(&mut String::new()).unwrap();\n    }\n"
            for d in CRATES:
                p = self.path("app", d)
                for f in self.fns[d]:
                    args = ", ".join([str(i + 11) for i in range(f["params"])] + [f"{p}::S::new(5)"] * f["takes"])
                    s += f"    println!(\"{f['name']} {{}}\", {p}::{f['name']}({args}));\n"
                for a in self.assoc[d]:
                    s += f"    println!(\"{a['name']} {{}}\", {p}::S::{a['name']});\n"
                for m in self.all_methods(d):
                    args = ", ".join(str(i + 2) for i in range(m["params"]))
                    s += f"    println!(\"{m['name']} {{}}\", {p}::S::new(3).{m['name']}({args}));\n"
                for h in self.hides[d]:
                    call = f"{p}::{h['name']}(4)"
                    value = [f"base::Area::area(&{call})", f"{call}(9)", f"{call}(9)", f"{call}.fold(0u64, u64::wrapping_add)"][h["fn"]]
                    s += f"    println!(\"{h['name']} {{}}\", {value});\n"
                for k in self.consts[d]:
                    s += f"    println!(\"{k['name']} {{}}\", {p}::{k['name']});\n"
                    if k["sized"]:
                        s += f"    println!(\"{{}}\", {p}::A_{k['name']}.len());\n"
                s += f"    println!(\"{{:?}} {{}} {{}}\", {p}::S::new(8), {p}::total(&[{p}::S::new(2)]), std::mem::size_of::<{p}::S>());\n"
                s += f"    println!(\"w {{}} {{}} {{:?}}\", {p}::weigh(&{p}::wrap(6)), std::mem::size_of::<{p}::W>(), {p}::gen(4));\n"
                for v, ty in self.variants[d]:
                    value = f"{p}::E::{v}" + ("" if ty is None else "(" + TYPES[ty][0].format(i=1).replace("x", "3u64") + ")")
                    s += f"    println!(\"{{}} {{:?}}\", {p}::which({value}), {value});\n"
                s += f"    println!(\"{{:?}} {{}} {{}}\", {p}::tu(5), std::mem::size_of::<{p}::Tu>(), {p}::{self.statics[d][0]['name']});\n"
                s += f"    println!(\"cloned {{}}\", {p}::cloned(3));\n"
                for trait, f in [("Named", "named"), ("Debug", "debugged"), ("Add", "added"), ("FromStr", "parsed"), ("AsRef", "seen")]:
                    if trait in self.traits[d]:
                        s += f"    println!(\"{f} {{}}\", {p}::{f}(5));\n"
                for t in self.impls[d]:
                    s += f"    println!(\"{{}}\", {p}::total(&[{p}::{t}]));\n"
            s += "    probes();\n}\n"
        return s

    def block(self, b):
        s = "impl S {\n"
        for m in b["methods"]:
            params = "".join(f", p{i}: u64" for i in range(m["params"]))
            used = "".join(f" + p{i}" for i in range(m["params"]))
            s += f"    pub fn {m['name']}(&self{params}) -> u64 {{\n        self.a.wrapping_add({m['body']}){used} + line!() as u64\n    }}\n"
        if b["area"]:
            s += f"    pub fn area(&self) -> u64 {{ self.a + {b['area']} }}\n"
        return s + "}\n"

    def write(self, dir):
        members = ", ".join(f'"{c}"' for c in CRATES)
        files = {"Cargo.toml": f'[workspace]\nmembers = [{members}]\nresolver = "2"\n'}
        for c in CRATES:
            deps = "".join(f'{d} = {{ path = "../{d}" }}\n' for d in self.below(c)[:-1])
            files[f"{c}/Cargo.toml"] = f'[package]\nname = "{c}"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\n{deps}'
            files[f"{c}/src/{'main' if c == 'app' else 'lib'}.rs"] = self.source(c)
            prev = self.below(c)[-2] if c != CRATES[0] else None
            files[f"{c}/src/probe.rs"] = probes.source(c, self.probes[c], prev)
        for name, text in files.items():
            p = dir / name
            p.parent.mkdir(parents=True, exist_ok=True)
            if not p.exists() or p.read_text() != text:
                p.write_text(text)

    # The changes. Each gives whether it could be made.

    def pick(self, lists, keep=0):
        all = [(c, x) for c in CRATES for x in lists[c][keep:]]
        return self.rng.choice(all) if all else (None, None)

    def change_body(self):
        c, f = self.pick(self.fns)
        f["body"] = self.body(c, self.fns_before(c, f))

    def change_hide(self):
        c, h = self.pick(self.hides)
        if self.rng.random() < 0.7:
            h["body"], h["k"] = self.body(c, self.fns_before(c)), h["k"] + 1
        else:
            # Another type.
            h["of"] = self.rng.choice(self.below(c))

    def new_hide(self):
        self.add_hide(self.rng.choice(CRATES))

    def new_fn(self):
        self.add_fn(self.rng.choice(CRATES))

    def new_const(self):
        self.add_const(self.rng.choice(CRATES))

    def new_method(self):
        self.add_method(self.rng.choice(CRATES))

    def new_fn_and_call(self):
        c = self.rng.choice(CRATES)
        g = self.add_fn(c)
        d, f = self.pick(self.fns)
        later = CRATES.index(d) >= CRATES.index(c) and f is not g
        if later and (d != c or self.fns[c].index(f) > 0):
            if d == c:
                self.fns[c].remove(g)
                self.fns[c].insert(self.fns[c].index(f), g)
                # It must not call what will call it: a recursion without end tells nothing.
                g["body"] = self.body(c, self.fns_before(c, g))
            f["body"] = f["body"] + [("call", c, g["name"])]

    def drop_fn(self):
        c, f = self.pick(self.fns, 1)
        if not f:
            return False
        self.fns[c].remove(f)

    def drop_method(self):
        c, m = self.pick(self.methods, 1)
        if not m:
            return False
        self.methods[c].remove(m)

    def drop_const(self):
        c, k = self.pick(self.consts, 1)
        if not k:
            return False
        self.consts[c].remove(k)
        for d in CRATES:
            for f in self.fns[d]:
                f["body"] = [t for t in f["body"] if not (t[0] in ("const", "array") and t[2] == k["name"])]

    def sign_fn(self):
        c, f = self.pick(self.fns)
        if self.rng.random() < 0.5:
            f["ret"] = self.rng.choice([r for r in ["u64", "u32", "i64", "u16"] if r != f["ret"]])
        else:
            f["params"] = self.rng.choice([n for n in [0, 1, 2, 3] if n != f["params"]])

    def sign_method(self):
        c, m = self.pick(self.methods)
        m["params"] = self.rng.choice([n for n in [0, 1, 2, 3] if n != m["params"]])

    def new_use(self):
        c = self.rng.choice(CRATES[1:])
        d = self.rng.choice(self.below(c)[:-1])
        all = [x["name"] for x in self.fns[d] + self.consts[d] if (d, x["name"]) not in self.uses[c]]
        if not all:
            return False
        self.uses[c].append((d, self.rng.choice(all)))

    def drop_use(self):
        c, u = self.pick(self.uses)
        if not u:
            return False
        self.uses[c].remove(u)

    def fix_uses(self):
        """A `use` of something that went would be an error."""
        for c in CRATES:
            self.uses[c] = [(d, n) for d, n in self.uses[c] if any(x["name"] == n for x in self.fns[d] + self.consts[d])]

    def comment(self):
        c = self.rng.choice(CRATES)
        self.comments[c] = self.rng.choice([n for n in range(5) if n != self.comments[c]])

    def new_test(self):
        self.tests[self.rng.choice(CRATES)].append(self.new("t"))

    def const_value(self):
        c, k = self.pick(self.consts)
        k["value"] = k["value"] % 90 + 1

    def new_impl_block(self):
        c = self.rng.choice(CRATES)
        area = self.rng.randrange(1, 50) if self.rng.random() < 0.4 and not any(b["area"] for b in self.blocks[c]) else 0
        methods = [{"name": self.new("m"), "params": self.rng.randrange(0, 3), "body": self.rng.randrange(1, 30)} for _ in range(self.rng.randrange(1, 3))]
        self.blocks[c].append({"methods": methods, "area": area, "early": self.rng.random() < 0.4})

    def drop_impl_block(self):
        c, b = self.pick(self.blocks)
        if not b:
            return False
        self.blocks[c].remove(b)

    def impl_and_call(self):
        self.new_impl_block()
        c = self.rng.choice(CRATES)
        all = [(d, m) for d in self.below(c) for b in self.blocks[d] for m in b["methods"]]
        d, f = self.pick(self.fns)
        if all and CRATES.index(d) >= CRATES.index(c):
            e, m = self.rng.choice(all)
            f["body"] = f["body"] + [("method", e, m["name"])]

    def new_assoc(self):
        self.assoc[self.rng.choice(CRATES)].append({"name": self.new("A").upper(), "value": self.rng.randrange(1, 40)})

    def assoc_value(self):
        c, a = self.pick(self.assoc)
        if not a:
            return False
        a["value"] += 1

    def a_type(self):
        return self.rng.choices(list(TYPES), WEIGHTS)[0]

    def new_field(self):
        fields = self.fields[self.rng.choice(CRATES)]
        fields.insert(self.rng.randrange(1, len(fields) + 1), (self.new("g"), self.a_type()))

    def drop_field(self):
        c, f = self.pick(self.fields, 1)
        if not f:
            return False
        self.fields[c].remove(f)

    def type_field(self):
        c, f = self.pick(self.fields, 1)
        if not f:
            return False
        k = self.fields[c].index(f)
        self.fields[c][k] = (f[0], self.a_type())

    def generic_field(self):
        fields = self.generic[self.rng.choice(CRATES)]
        if fields and self.rng.random() < 0.3:
            fields.pop(self.rng.randrange(len(fields)))
        else:
            fields.append((self.new("q"), self.a_type()))

    def a_payload(self):
        return self.rng.choice([None, None, "u64", "u32", "(u8, u16)", "Option<u32>"])

    def new_variant(self):
        variants = self.variants[self.rng.choice(CRATES)]
        variants.insert(self.rng.randrange(1, len(variants) + 1), (self.new("V"), self.a_payload()))

    def drop_variant(self):
        c, v = self.pick(self.variants, 1)
        if not v:
            return False
        self.variants[c].remove(v)

    def type_variant(self):
        c, v = self.pick(self.variants, 1)
        if not v:
            return False
        k = self.variants[c].index(v)
        self.variants[c][k] = (v[0], self.a_payload())

    def derive(self):
        derives = self.derives[self.rng.choice(CRATES)]
        which = self.rng.choice(["Eq", "PartialOrd", "Hash"])
        if which in derives:
            derives.remove(which)
        else:
            derives.append(which)

    def static_value(self):
        c, k = self.pick(self.statics)
        k["value"] += 1

    def tuple_field(self):
        tys = self.tuples[self.rng.choice(CRATES)]
        if len(tys) > 1 and self.rng.random() < 0.3:
            tys.pop(self.rng.randrange(1, len(tys)))
        elif len(tys) > 1 and self.rng.random() < 0.3:
            tys[self.rng.randrange(1, len(tys))] = self.rng.choice(["u64", "u32", "u16", "(u8, u16)"])
        else:
            tys.append(self.rng.choice(["u64", "u32", "u16", "(u8, u16)"]))

    def new_trait_impl(self):
        all = [(c, t) for c in CRATES for t in ["From", "Default", "PartialEq", "Display", "Iterator", "Clone", "Named", "Debug", "Add", "FromStr", "AsRef", "FromE", "FromTu"] if t not in self.traits[c]]
        if not all:
            return False
        c, t = self.rng.choice(all)
        self.traits[c].add(t)
        # Use it at once, now and then.
        d, f = self.pick(self.fns)
        if self.rng.random() < 0.5 and CRATES.index(d) >= CRATES.index(c):
            f["body"] = f["body"] + [("taken", c)]

    def drop_trait_impl(self):
        all = [(c, t) for c in CRATES for t in sorted(self.traits[c])]
        if not all:
            return False
        c, t = self.rng.choice(all)
        self.traits[c].remove(t)

    def new_impl(self):
        self.impls[self.rng.choice(CRATES)].append(self.new("T"))

    def change_probe(self, kind):
        probes.change(self.rng, kind, self.probes[self.rng.choice(CRATES)])

    def change(self, kind):
        """Makes a change of this kind, if it can be made."""
        made = self.change_probe(kind) if kind in probes.KINDS else getattr(self, kind)()
        self.fix_uses()
        return made is not False

    def several(self):
        for _ in range(self.rng.randrange(2, 5)):
            self.rng.choice([self.change_body, self.new_fn, self.sign_fn, self.new_method, self.new_const, self.comment, self.new_fn_and_call])()


KINDS = {
    "change_body": 5,
    "change_hide": 5,
    "new_hide": 1,
    "new_fn": 4,
    "new_const": 2,
    "new_method": 3,
    "new_fn_and_call": 4,
    "drop_fn": 3,
    "drop_method": 2,
    "drop_const": 2,
    "sign_fn": 6,
    "sign_method": 3,
    "new_use": 3,
    "drop_use": 2,
    "comment": 2,
    "new_test": 1,
    "const_value": 5,
    "new_impl_block": 4,
    "drop_impl_block": 2,
    "impl_and_call": 2,
    "new_assoc": 1,
    "assoc_value": 2,
    "new_field": 5,
    "drop_field": 3,
    "type_field": 3,
    "generic_field": 2,
    "new_variant": 3,
    "drop_variant": 2,
    "type_variant": 2,
    "derive": 3,
    "static_value": 3,
    "tuple_field": 3,
    "new_trait_impl": 4,
    "drop_trait_impl": 1,
    "new_impl": 1,
    "several": 6,
    **probes.KINDS,
}


def hold(target, program, env):
    """Starts the program and waits until it is loaded and running."""
    p = subprocess.Popen(target.command(program), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env={**env, "PROBE_HOLD": "1"})
    first = p.stdout.readline()
    assert first.strip() == b"holding", f"the held program said {first!r}"
    return p


def release(p, before):
    """Lets the held program go on; None if it does what it did before the build."""
    try:
        out = "holding\n" + p.communicate(b"\n", timeout=60)[0].decode(errors="replace")
    except subprocess.TimeoutExpired:
        p.kill()
        p.communicate()
        return "the running program hangs after the build"
    if (p.returncode, out) != before:
        return f"the running program changed by the build: ends with {p.returncode}\n{out[-3000:]}"


def lock(file, on):
    """Makes the file immutable, or no longer. False if this is not possible here."""
    return shutil.which("chattr") is not None and subprocess.run(["chattr", "+i" if on else "-i", str(file)], capture_output=True).returncode == 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--steps", type=int, default=200)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--rustc", type=int, default=10, help="compare with rustc every N steps")
    ap.add_argument("--renew", type=int, default=12, help="start from a new kept build every N steps")
    ap.add_argument("--only", help="only these kinds of change, separated by commas")
    ap.add_argument("--dir", default=str(ROOT / "target/changes-fuzz"))
    ap.add_argument("--target", choices=WINDOWS, help="build for Windows and run under Wine")
    ap.add_argument("--held", type=int, default=15, help="every N steps the program can not be replaced; 0: never")
    args = ap.parse_args()
    name = f"{args.seed}-{args.target.rsplit('-', 1)[1]}" if args.target else str(args.seed)
    top = Path(args.dir).resolve() / name
    # Left by a series that was killed while a program was immutable.
    for left in top.glob("built/ftlr/**/app*"):
        lock(left, False)
    shutil.rmtree(top, ignore_errors=True)
    src, built, full = top / "src", top / "built", top / "full"
    rng = random.Random(args.seed)
    model = Model(rng)
    if args.only:
        for k in list(KINDS):
            if k not in args.only.split(","):
                del KINDS[k]
    ftlr = Path(os.environ.get("FTLR") or Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target") / "release/cargo-ftlr").resolve()
    if not ftlr.is_file():
        raise SystemExit(f"{ftlr} is missing: run `cargo build --release`, or name one with FTLR=PATH")
    env = {k: v for k, v in os.environ.items() if k not in ("CARGO_INCREMENTAL", "CI", "TF_BUILD", "CARGO_TARGET_DIR")}
    # Small programs are not grafted unless asked.
    env.update(FTLR_HOME=str(Path(args.dir).resolve() / "home"), FTLR_WAIT="1", FTLR_KEPT="100", FTLR_GRAFT="1")
    target = Target(args.target, Path(args.dir).resolve(), env)
    try:
        sys.exit(series(args, target, model, ftlr, env, top))
    finally:
        target.close()


def series(args, target, model, ftlr, env, top):
    src, built, full, rng = top / "src", top / "built", top / "full", model.rng
    counts, patched, times, bad = Counter(), Counter(), {}, 0
    grafts, busy, direct = Counter(), Counter(), Counter()

    def run(cmd, wait=600, **more):
        try:
            r = subprocess.run(cmd, cwd=src, capture_output=True, env={**env, **more}, timeout=wait)
        except subprocess.TimeoutExpired:
            # A program that hangs tells something; Wine that hangs tells nothing.
            if target.triple and not target.alive():
                raise SystemExit(f"Wine no longer answers: `wineserver -k` with WINEPREFIX={env['WINEPREFIX']}")
            return subprocess.CompletedProcess(cmd, -1000, "", "timed out")
        r.stdout, r.stderr = r.stdout.decode(errors="replace"), r.stderr.decode(errors="replace")
        return r

    spent = [0.0]

    def build(dir, kept=True):
        # The one that is compared with asks cargo each time.
        more = {"CARGO_TARGET_DIR": str(dir), "FTLR_DIRECT": "explain"}
        if not kept:
            more.update(FTLR_KEPT="0", FTLR_DIRECT="0")
        steps = top / "times"
        steps.unlink(missing_ok=True)
        # With one program named, a build after a change goes without cargo.
        began = time.time()
        r = run([str(ftlr), "build", "--bin", "app", *target.cargo_args()], FTLR_TIMES=str(steps), **more)
        # Without what the program takes, which starts slowly under Wine.
        spent[0] = time.time() - began
        if kept:
            for line in steps.read_text().splitlines() if steps.exists() else []:
                line = line.strip()
                if line.startswith("grafted "):
                    grafts["written into"] += 1
                elif line.startswith("no graft: "):
                    grafts[line] += 1
        if r.returncode != 0:
            return None, r.stderr
        p = run(target.command(target.program(dir)), wait=120)
        return (p.returncode, p.stdout), r.stderr

    def fresh():
        # All that differed so far is in a new image.
        shutil.rmtree(target.profile(built) / "incremental", ignore_errors=True)
        build(built)

    def whole_by_rustc():
        r = run(["cargo", "build", "-q", *target.cargo_args()], CARGO_TARGET_DIR=str(top / "rustc"))
        if r.returncode != 0:
            return None, r.stderr
        p = run(target.command(target.program(top / "rustc", kept=False)), wait=120)
        return (p.returncode, p.stdout), r.stderr

    model.write(src)
    last, said = build(built)
    assert last, said
    since = 0
    for step in range(args.steps):
        kind = rng.choices(list(KINDS), weights=list(KINDS.values()))[0]
        if not model.change(kind):
            continue
        since += 1
        if since >= args.renew:
            fresh()
            since = 0
            model.change(kind)
            # Without this change, which is the one to be tried.
            last = None
        model.write(src)
        # A file that changes just as a build starts is one that the next build asks cargo about.
        time.sleep(0.05)
        # The program can not be replaced now and then: it runs, or it is immutable.
        held, locked, wrong_busy = None, None, None
        if args.held and last and step % args.held == args.held - 1:
            program = target.program(built)
            if step // args.held % 2 == 0:
                held = hold(target, program, env)
            elif lock(program, True):
                locked = program.read_bytes()
            else:
                busy["can not be made immutable here: not tried"] += 1
        try:
            out, said = build(built)
        finally:
            if locked is not None:
                lock(target.program(built), False)
        took = spent[0]
        kept_times = (top / "times").read_text()[-3000:] if (top / "times").exists() else ""
        refused = out is None and (held or locked is not None)
        if held:
            wrong_busy = release(held, (last[0], "holding\n" + last[1]))
            busy["running: refused" if refused else "running: replaced"] += 1
        elif locked is not None:
            busy["immutable: refused" if refused else "immutable: built (unchanged, or not written in place)"] += 1
            if refused and target.program(built).read_bytes() != locked:
                wrong_busy = "the build failed and left another file than before"
        if refused:
            message = said
            # It has to say which file it is; after that, the next build goes through.
            if "app" not in message:
                wrong_busy = f"the refusal does not name the program:\n{message[-2000:]}"
            out, said = build(built)
            said = message + said
        want, why = build(full, kept=False)
        direct["without cargo" if "ftlr: building without cargo" in said else "with cargo"] += 1
        how = "patched" if "ftlr: patched" in said else "went on" if "ftlr: went on from" in said else "whole"
        counts[kind] += 1
        patched[kind] += how == "patched"
        times.setdefault(how, []).append(took)
        # Panics are all caught: a program that does not end well is broken, however it was built.
        assert want is None or want[0] == 0, f"step {step} ({kind}): the whole build ends with {want[0]}, see {top}/src\n{want[1][-3000:]}"
        wrong = wrong_busy is not None or (out is None) != (want is None) or out != want
        why += f"\n{wrong_busy}"
        if not wrong and args.rustc and step % args.rustc == 0:
            by_rustc, err = whole_by_rustc()
            wrong = (want is None) != (by_rustc is None) or want != by_rustc
            why += "\nrustc: " + err[-2000:] + str(by_rustc)[-3000:]
        last = out
        if wrong:
            bad += 1
            print(f"DIFFERENT at step {step} ({kind}, {how}), see {top}/bad{bad}" + (f": {wrong_busy.splitlines()[0]}" if wrong_busy else ""))
            shutil.copytree(src, top / f"bad{bad}")
            (top / f"bad{bad}/log").write_text(f"{said}\n----\n{why}\n----\n{out}\n----\n{want}\n")
            fresh()
            since, last = 0, None
            if bad >= 5:
                break
        elif want is None:
            print(f"step {step} ({kind}) does not build:\n{why[-3000:]}")
            break
        elif how != "patched" and os.environ.get("WHY"):
            print(step, kind, next((l for l in said.splitlines() if "not only" in l), how))
            if os.environ.get("WHY") == "all" and how == "whole":
                print(said[-3000:])
                print(kept_times)
    total = sum(counts.values())
    print(f"{total} changes, {bad} different, seed {args.seed}, target {args.target or 'host'}")
    for kind in sorted(counts):
        print(f"  {kind:16} {patched[kind]:4} of {counts[kind]:4} patched")
    for how, t in sorted(times.items()):
        print(f"  {how}: {len(t)} builds, {sorted(t)[len(t) // 2] * 1000:.0f} ms")
    for what, n in (grafts + busy + direct).most_common():
        print(f"  {n:4} {what}")
    in_place = sum(patched.values())
    went_on = len(times.get("went on", []))
    print(f"taken in place: {in_place} of {total} ({100 * in_place / max(total, 1):.0f} %), went on: {went_on}")
    if bad:
        return 1
    if args.target and not in_place + went_on:
        print(f"NOT JUDGED: no change was taken in place for {args.target} (0 %); only whole builds were compared")
        return 2
    return 0


if __name__ == "__main__":
    main()
