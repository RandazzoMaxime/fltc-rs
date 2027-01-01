//! `unused_imports`: a `use` whose name nothing in its module writes.
//!
//! By name, as `dead_code`; a `use` of a trait also counts if the bodies of its module use something of it.

use std::collections::{HashMap, HashSet};

use ftl_syntax::ast::Id;
use ftl_syntax::lex::{IDENT, kw};
use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Fact, Group, Level, Lint, Pass, Rule, syntax};

static UNUSED_IMPORTS: Lint = Lint { name: "unused_imports", group: Group::Rustc, level: Level::Warn };

pub static RULES: &[Rule] = &[
    Rule { lints: &[&UNUSED_IMPORTS], pass: Pass::Finish(unused_imports) },
    Rule { lints: &[], pass: Pass::Body(traits_used) },
];

/// The traits whose methods and constants a body uses, which a `use` of the trait is for.
fn traits_used(cx: &mut Cx, tree: &Tree) {
    let mut found = std::collections::BTreeSet::new();
    for x in &tree.exprs {
        let d = match (&x.e, cx.kind(x.ty)) {
            (E::Const(d, _), _) => *d,
            (_, Kind::FnDef(d, _)) => d,
            _ => continue,
        };
        let parent = cx.def(d).parent;
        match cx.def(parent).kind {
            K::Trait => _ = found.insert(cx.def(parent).name),
            K::Impl => {
                if let Some((tr, _)) = cx.low.c.implementation(parent).of {
                    found.insert(cx.def(tr).name);
                }
            }
            _ => {}
        }
    }
    if !found.is_empty() {
        let numbers: String = found.iter().map(|n| format!(" {n}")).collect();
        cx.fact(format!("traits{numbers}"));
    }
}

/// The `use` items that a definition has, without those of definitions in it.
pub fn uses_of(cx: &Cx, d: u32) -> Vec<(u32, Id)> {
    let def = cx.def(d);
    let mut trees = vec![];
    match def.kind {
        K::File => trees.push((def.ast, cx.ast(def.ast).root)),
        K::Mod => {
            trees.push((def.ast, def.node));
            if let Some(&file) = cx.low.c.r.s.inside.get(&(def.ast, def.node)) {
                trees.push((file, cx.ast(file).root));
            }
        }
        K::Fn => trees.push((def.ast, def.node)),
        _ => {}
    }
    let mut out = vec![];
    for (a, from) in trees {
        let ast = cx.ast(a);
        syntax::walk(ast, from, &mut |x| {
            let kind = ast.nodes[x as usize].kind;
            if kind == K::With && cx.low.c.r.strip(a, x).is_none() || kind == K::Use && cx.low.c.r.s.is_dead(a, ast.nodes[x as usize].tok) {
                return false;
            }
            if kind == K::Use {
                out.push((a, x));
            }
            // Modules and impls in it have their own.
            x == from || !matches!(kind, K::Mod | K::Impl | K::Fn | K::Trait)
        });
    }
    out
}

/// Whether the file has `#[name`: an attribute macro leaves no trace of its name in what it made.
fn is_attribute(cx: &Cx, a: u32, name: u32) -> bool {
    let t = &cx.ast(a).tokens;
    (2..t.kind.len()).any(|k| t.kind[k] == IDENT && t.data[k] == name && t.kind[k - 1] == b'[' && t.kind[k - 2] == b'#')
}

fn unused_imports(cx: &mut Cx, facts: &[Fact]) {
    // Of each definition: what it starts paths with, and what it calls.
    let mut starts: HashMap<u32, HashSet<u32>> = HashMap::new();
    let mut traits: HashMap<u32, HashSet<u32>> = HashMap::new();
    let mut through = HashSet::new();
    for f in facts {
        let Some((what, numbers)) = f.text.split_once(' ') else { continue };
        let numbers = numbers.split(' ').filter_map(|n| n.parse::<u32>().ok());
        let mut d = f.def;
        match what {
            "starts" | "traits" => {
                let of = if what == "starts" { &mut starts } else { &mut traits };
                let numbers: Vec<u32> = numbers.collect();
                // For each module that it is in.
                let krate = cx.krate();
                while d != 0 && cx.def(d).krate == krate {
                    of.entry(d).or_default().extend(numbers.iter().copied());
                    d = cx.parent(d);
                }
            }
            "through" => through.extend(numbers),
            _ => {}
        }
    }
    let defs: Vec<u32> = cx.defs().collect();
    let none = HashSet::new();
    for d in defs {
        if cx.from_macro(cx.def(d).ast) {
            continue;
        }
        for (a, item) in uses_of(cx, d) {
            if cx.from_macro(a) {
                continue;
            }
            let ast = cx.ast(a);
            let l = ast.list(ast.nodes[item as usize].a);
            if l[0] != 0 {
                continue;
            }
            let starts = starts.get(&d).unwrap_or(&none);
            let traits = traits.get(&d).unwrap_or(&none);
            let mut unused: Vec<(Id, String)> = vec![];
            let mut left = vec![(l[1], Vec::<u32>::new(), String::new())];
            while let Some((t, mut path, mut shown)) = left.pop() {
                let n = ast.nodes[t as usize];
                let at = if n.a != 0 { n.a } else { t };
                if n.a != 0 {
                    let segments = ast.list(ast.nodes[n.a as usize].a);
                    path.extend(segments.iter().map(|&s| ast.tokens.data[ast.nodes[s as usize].tok as usize]));
                    let words: Vec<&str> = segments.iter().map(|&s| cx.text(a, ast.nodes[s as usize].tok)).collect();
                    shown = words.join("::");
                }
                match ast.tokens.kind[n.tok as usize] {
                    b'{' => {
                        let mut inner: Vec<_> = ast.list(n.b).iter().map(|&y| (y, path.clone(), String::new())).collect();
                        inner.reverse();
                        left.extend(inner);
                    }
                    b'*' => {}
                    _ => {
                        let Some(&last) = path.last() else { continue };
                        let mut name = ast.tokens.data[n.tok as usize];
                        let mut real = last;
                        if last == kw::self_ && path.len() > 1 {
                            real = path[path.len() - 2];
                        }
                        if name == kw::self_ {
                            name = real;
                        }
                        let hidden = name == kw::underscore_;
                        let used = !hidden && (starts.contains(&name) || through.contains(&name))
                            || traits.contains(&real)
                            || is_attribute(cx, a, name);
                        if !used {
                            unused.push((at, shown));
                        }
                    }
                }
            }
            let Some(first) = unused.first() else { continue };
            let list: Vec<String> = unused.iter().map(|u| format!("`{}`", u.1)).collect();
            let text = match list.split_last() {
                Some((one, [])) => format!("unused import: {one}"),
                Some((last, more)) => format!("unused imports: {} and {last}", more.join(", ")),
                None => continue,
            };
            let notes = unused[1..].iter().map(|u| ((a, u.0), "note: and here".to_string())).collect();
            cx.emit_in(d, &UNUSED_IMPORTS, (a, first.0), text, notes);
        }
    }
}

