//! Which level a lint has at a place: the default, the flags of the command, and the attributes around.

use ftl_lower::Low;
use ftl_syntax::Kind as K;
use ftl_syntax::lex::IDENT;

use crate::{Group, Lint};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Allow,
    Warn,
    Deny,
    Forbid,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Allow => "allow",
            Level::Warn => "warn",
            Level::Deny => "deny",
            Level::Forbid => "forbid",
        }
    }
    pub fn of(word: &str) -> Option<Level> {
        Some(match word {
            "allow" => Level::Allow,
            "warn" => Level::Warn,
            "deny" => Level::Deny,
            "forbid" => Level::Forbid,
            _ => return None,
        })
    }
}

/// Whether `name`, as written in an attribute or a flag, stands for `lint`.
pub fn covers(name: &str, lint: &Lint) -> bool {
    use Group::*;
    if name == lint.name {
        return true;
    }
    let g = lint.group;
    match name {
        "clippy::all" => matches!(g, Style | Complexity | Perf | Correctness | Suspicious),
        "clippy::style" => g == Style,
        "clippy::complexity" => g == Complexity,
        "clippy::perf" => g == Perf,
        "clippy::correctness" => g == Correctness,
        "clippy::suspicious" => g == Suspicious,
        "clippy::pedantic" => g == Pedantic,
        "clippy::restriction" => g == Restriction,
        "clippy::nursery" => g == Nursery,
        "unused" => matches!(lint.name, "dead_code" | "unused_imports" | "unused_variables" | "unused_mut" | "unused_must_use"),
        _ => false,
    }
}

/// A setting of an attribute or flag.
#[derive(Clone)]
pub struct Set {
    pub level: Level,
    pub expect: bool,
    pub name: String,
}

/// The attributes of the list that set levels, with `cfg_attr` looked into; `tok` is where each name is.
pub fn attributes(low: &Low, krate: u32, ast: u32, list: u32) -> Vec<(u32, Set)> {
    let s = low.c.r.s;
    let a = &s.asts[ast as usize];
    let t = &a.tokens;
    let word = |k: usize| if t.kind.get(k) == Some(&IDENT) { s.names.get(t.data[k]) } else { "" };
    let mut out = vec![];
    if list == 0 {
        return out;
    }
    s.attributes(krate as usize, a, list, |at| {
        let expect = word(at) == "expect";
        let Some(level) = Level::of(word(at)).or(expect.then_some(Level::Allow)) else { return };
        if t.kind.get(at + 1) != Some(&b'(') {
            return;
        }
        let end = t.data[at + 1] as usize;
        let mut k = at + 2;
        while k < end {
            let mut name = word(k).to_string();
            let from = k;
            k += 1;
            while k + 2 < end && t.kind[k] == b':' && t.kind[k + 1] == b':' {
                name = name + "::" + word(k + 2);
                k += 3;
            }
            // `reason = ".."`
            if name != "reason" && !name.is_empty() {
                out.push((from as u32, Set { level, expect, name }));
            }
            while k < end && t.kind[k] != b',' {
                k += 1;
            }
            k += 1;
        }
    });
    out
}

/// The attribute lists of all layers of `With` around a node, outermost first.
pub fn around(low: &Low, ast: u32, node: u32) -> Vec<u32> {
    let a = low.c.r.ast(ast);
    let mut lists = vec![];
    let mut x = node;
    loop {
        // What wraps a node comes after it.
        let found = (x as usize + 1..a.nodes.len()).take(64).find(|&k| a.nodes[k].kind == K::With && a.nodes[k].b == x);
        let Some(k) = found else { break };
        lists.push(a.nodes[k].a);
        x = k as u32;
    }
    lists.reverse();
    lists
}
