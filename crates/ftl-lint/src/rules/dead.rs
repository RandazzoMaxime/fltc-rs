//! `dead_code`: functions, constants and statics that nothing live refers to.
//!
//! Functions count as used if code that is used means them, as the paths and the types of the bodies tell. Where
//! they cannot tell (a body that was not typed), and for constants, which types may name, the name is enough.
//! Types, fields and variants are not looked at here.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ftl_expand::BY_TOKEN;
use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::exports::Exports;
use crate::{Cx, Fact, Group, Level, Lint, Pass, Rule, around};

static DEAD_CODE: Lint = Lint { name: "dead_code", group: Group::Rustc, level: Level::Warn };

pub static RULES: &[Rule] = &[Rule { lints: &[], pass: Pass::Body(uses) }, Rule { lints: &[&DEAD_CODE], pass: Pass::Finish(dead_code) }];

/// The definitions of the crate that a typed body means.
fn uses(cx: &mut Cx, tree: &Tree) {
    let krate = cx.krate();
    let mut found = BTreeSet::new();
    for x in &tree.exprs {
        let d = match (&x.e, cx.kind(x.ty)) {
            (E::Const(d, _) | E::Static(d) | E::Adt(d, ..), _) => *d,
            (_, Kind::FnDef(d, _)) => d,
            _ => continue,
        };
        if cx.def(d).krate == krate && d != cx.d {
            found.insert(d);
        }
    }
    let numbers: String = found.iter().map(|d| format!(" {d}")).collect();
    cx.fact(format!("uses{numbers}"));
}

/// Whether an attribute makes an item live, whatever names it.
fn is_used_from_outside(cx: &Cx, d: u32) -> bool {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    around(cx, def.ast, def.node).into_iter().any(|list| {
        ast.list(list).iter().any(|&a| {
            let tok = ast.nodes[a as usize].tok;
            let end = ast.tokens.data[tok as usize];
            ast.tokens.kind[tok as usize] == b'['
                && (tok + 1..end).any(|k| matches!(cx.text_or(def.ast, k), "no_mangle" | "export_name" | "used" | "link_section" | "lang" | "panic_handler" | "test" | "bench" | "test_case" | "global_allocator"))
        })
    })
}

fn dead_code(cx: &mut Cx, facts: &[Fact]) {
    #[derive(Default)]
    struct Of {
        names: Vec<u32>,
        loose: Vec<u32>,
        refs: Vec<u32>,
        typed: bool,
    }
    let mut of: HashMap<u32, Of> = HashMap::new();
    for f in facts {
        let (what, numbers) = f.text.split_once(' ').unwrap_or((&f.text, ""));
        if !matches!(what, "names" | "loose" | "refs" | "uses") {
            continue;
        }
        let one = of.entry(f.def).or_default();
        let list = match what {
            "names" => &mut one.names,
            "loose" => &mut one.loose,
            _ => &mut one.refs,
        };
        list.extend(numbers.split(' ').filter_map(|n| n.parse::<u32>().ok()));
        one.typed |= what == "uses";
    }
    let mut exports = Exports::new(cx, facts);
    let root = cx.low.c.r.roots[cx.krate() as usize];
    let mut waiting: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut live: Vec<u32> = vec![];
    for d in cx.defs() {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        let in_trait = parent.kind == K::Trait || parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
        let candidate = matches!(def.kind, K::Fn | K::Const | K::Static)
            && !in_trait
            && def.node != 0
            && !cx.from_macro(def.ast)
            && !cx.name(d).starts_with('_')
            && !(def.parent == root && cx.name(d) == "main")
            && !is_used_from_outside(cx, d)
            && !cx.allows(d, &DEAD_CODE)
            && !exports.has(cx, d);
        if candidate {
            waiting.entry(def.name).or_default().push(d);
        } else {
            live.push(d);
        }
    }
    // What refers to itself does not make itself used.
    let mut reached: HashSet<u32> = live.iter().copied().collect();
    while let Some(d) = live.pop() {
        let Some(one) = of.get(&d) else { continue };
        for &x in &one.refs {
            if reached.insert(x) {
                live.push(x);
            }
        }
        // A body that was not typed: all that it names.
        let kind = cx.def(d).kind;
        let blind = !one.typed && matches!(kind, K::Fn | K::Const | K::Static) && cx.low.has_body(d);
        let by_name = if blind { &one.names } else { &one.loose };
        for n in by_name {
            for x in waiting.get(n).map_or(&[][..], |v| v) {
                if reached.insert(*x) {
                    live.push(*x);
                }
            }
        }
        for n in &one.names {
            for x in waiting.get(n).map_or(&[][..], |v| v) {
                if cx.def(*x).kind != K::Fn && reached.insert(*x) {
                    live.push(*x);
                }
            }
        }
    }
    // One message for those of an impl block.
    let mut groups: BTreeMap<(u32, u8), Vec<u32>> = BTreeMap::new();
    let mut seen = HashSet::new();
    for d in waiting.into_values().flatten().filter(|d| !reached.contains(d) && seen.insert(*d)) {
        let def = cx.def(d);
        let kind = def.kind as u8;
        let alone = if cx.def(def.parent).kind == K::Impl { def.parent } else { d };
        groups.entry((alone, kind)).or_default().push(d);
    }
    for mut all in groups.into_values() {
        all.sort_unstable();
        let d = all[0];
        let def = cx.def(d);
        let what = match def.kind {
            K::Const if cx.def(def.parent).kind == K::Impl => "associated constant",
            K::Const => "constant",
            K::Static => "static",
            _ if cx.def(def.parent).kind != K::Impl => "function",
            _ => {
                let params = cx.parts(d)[2];
                let ast = cx.ast(def.ast);
                let has_self = params != 0 && ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam);
                if has_self { "method" } else { "associated function" }
            }
        };
        let list: Vec<String> = all.iter().map(|&d| format!("`{}`", cx.name(d))).collect();
        let (last, first) = list.split_last().expect("one at least");
        let text = if first.is_empty() {
            format!("{what} {last} is never used")
        } else {
            let s = if what == "static" { "statics".into() } else { format!("{what}s") };
            format!("{s} {} and {last} are never used", first.join(", "))
        };
        let notes = all[1..].iter().map(|&d| ((cx.def(d).ast, cx.def(d).node | BY_TOKEN), format!("note: `{}` is never used", cx.name(d)))).collect();
        cx.emit_in(d, &DEAD_CODE, (def.ast, def.node | BY_TOKEN), text, notes);
    }
}
