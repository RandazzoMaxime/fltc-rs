//! `dead_code` of fields that nothing reads and variants that nothing builds.
//!
//! Each body says what it reads and builds, `finish` compares with what there is. Derived `Clone` and `Debug`
//! read nothing, as in rustc. A crate with a body of unknown types says nothing.

use std::collections::{HashMap, HashSet};

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{IDENT, NUMBER};
use ftl_types::tree::{E, P, Tree};
use ftl_types::ty::Kind;

use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, Pass, Rule, lint};

static DEAD_CODE: Lint = lint("dead_code", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[], pass: Pass::Body(uses) }, Rule { lints: &[&DEAD_CODE], pass: Pass::Finish(unused) }];

fn uses(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    let parent = cx.def(def.parent);
    if cx.from_macro(def.ast)
        && parent.kind == K::Impl
        && cx.low.c.implementation(def.parent).of.is_some_and(|(t, _)| matches!(cx.name(t), "Clone" | "Debug"))
    {
        return;
    }
    // Writing to a field reads nothing of it.
    let written: HashSet<u32> = tree.exprs.iter().filter_map(|x| if let E::Assign(to, _) = x.e { Some(to) } else { None }).collect();
    let mut read = HashSet::new();
    let mut built = HashSet::new();
    for (x, e) in tree.exprs.iter().enumerate() {
        match &e.e {
            E::Field(of, k) if !written.contains(&(x as u32)) => {
                if let Kind::Adt(d, _) = cx.kind(tree.exprs[*of as usize].ty) {
                    read.insert((d, *k));
                }
            }
            // What `..base` takes is not read, as rustc sees it.
            E::Adt(d, ..) => {
                built.insert(*d);
            }
            // The constructor of a tuple struct or variant.
            E::Fn => {
                if let Kind::FnDef(d, _) = cx.kind(e.ty)
                    && matches!(cx.def(d).kind, K::Struct | K::Variant | K::Tuple)
                {
                    built.insert(if cx.def(d).kind == K::Tuple { cx.def(d).parent } else { d });
                }
            }
            _ => {}
        }
    }
    for pat in &tree.pats {
        if let P::Adt(d, fields) = &pat.p {
            read.extend(fields.iter().filter(|f| !matches!(tree.pats[f.1 as usize].p, P::Wild)).map(|f| (*d, f.0)));
        }
    }
    for (d, k) in read {
        cx.fact(format!("read {d} {k}"));
    }
    for d in built {
        cx.fact(format!("built {d}"));
    }
}

/// The token of each field of a struct or variant, after `cfg`, and whether it is `pub`.
fn fields_of(cx: &Cx, d: u32) -> Vec<(u32, u32, bool)> {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let body = if def.kind == K::Variant { ast.nodes[def.node as usize].a } else { cx.parts(d)[2] };
    if body == 0 {
        return vec![];
    }
    ast.list(ast.nodes[body as usize].a)
        .iter()
        .filter_map(|&f| cx.low.c.r.strip(def.ast, f))
        .map(|f| {
            let n = ast.nodes[f as usize];
            (f, n.tok, n.a != 0 && ast.nodes[n.a as usize].a == 0)
        })
        .collect()
}

/// `` `a` ``, `` `a` and `b` `` or `` `a`, `b`, and `c` ``.
fn listed(names: &[String]) -> String {
    match names {
        [one] => format!("`{one}`"),
        [one, two] => format!("`{one}` and `{two}`"),
        _ => {
            let (last, first) = names.split_last().expect("there is one");
            let first: Vec<String> = first.iter().map(|n| format!("`{n}`")).collect();
            format!("{}, and `{last}`", first.join(", "))
        }
    }
}

fn unused(cx: &mut Cx, facts: &[Fact]) {
    if facts.iter().any(|f| f.text == "untyped") {
        return;
    }
    let mut read: HashSet<(u32, u32)> = HashSet::new();
    let mut built: HashSet<u32> = HashSet::new();
    for f in facts {
        if let Some(t) = f.text.strip_prefix("read ") {
            read.extend(t.split_once(' ').and_then(|(d, k)| Some((d.parse().ok()?, k.parse::<u32>().ok()?))));
        } else if let Some(t) = f.text.strip_prefix("built ") {
            built.extend(t.parse::<u32>().ok());
        }
    }
    let mut exports = Exports::new(cx, facts);
    let defs: Vec<u32> = cx.defs().collect();
    let mut variants: HashMap<u32, Vec<u32>> = HashMap::new();
    for &d in &defs {
        if cx.def(d).kind == K::Variant {
            variants.entry(cx.def(d).parent).or_default().push(d);
        }
    }
    for &d in &defs {
        let def = cx.def(d);
        // `repr` says that the layout matters to something we do not see.
        if def.node == 0 || cx.from_macro(def.ast) || super::must_use::has_attribute(cx, d, "repr").is_some() {
            continue;
        }
        match def.kind {
            K::Struct if built.contains(&d) => {
                let exported = exports.has(cx, d);
                let library = !exports.program();
                let vis = cx.parts(d)[0];
                let plain = vis != 0 && cx.ast(def.ast).nodes[vis as usize].a == 0;
                let ast = cx.ast(def.ast);
                let mut dead = vec![];
                for (k, (node, tok, public)) in fields_of(cx, d).into_iter().enumerate() {
                    // A `pub` struct may reach other crates through a signature, with no `pub use`.
                    if read.contains(&(d, k as u32)) || public && (exported || library && plain) {
                        continue;
                    }
                    let n = ast.nodes[node as usize];
                    // Without a name, the place is where the type starts.
                    let named = n.b != 0 && n.tok != ast.nodes[n.b as usize].tok && matches!(ast.tokens.kind[tok as usize], IDENT | NUMBER);
                    let name = if named { cx.text(def.ast, tok).to_string() } else { k.to_string() };
                    let fields = cx.low.c.fields(d);
                    let marker = fields.get(k).is_some_and(|f| matches!(cx.kind(f.ty), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty()) || cx.adt(f.ty).is_some_and(|(n, _)| n == "PhantomData"));
                    if !name.starts_with('_') && !marker && !cx.from_macro(def.ast) {
                        dead.push((node, tok, name));
                    }
                }
                let Some(&(node, tok, _)) = dead.first() else { continue };
                let names: Vec<String> = dead.iter().map(|f| f.2.clone()).collect();
                let what = if names.len() == 1 { "field" } else { "fields" };
                let is = if names.len() == 1 { "is" } else { "are" };
                let text = format!("{what} {} {is} never read", listed(&names));
                cx.emit_of(d, &DEAD_CODE, (def.ast, node), tok, text, vec![]);
            }
            K::Enum if !exports.has(cx, d) => {
                let all = variants.get(&d).map_or(&[][..], |v| v);
                // An enum of which nothing is built may be built in ways that are not seen.
                if !all.iter().any(|v| built.contains(v)) {
                    continue;
                }
                let dead: Vec<u32> = all.iter().copied().filter(|&v| !built.contains(&v) && !cx.name(v).starts_with('_') && !cx.from_macro(cx.def(v).ast)).collect();
                let Some(&first) = dead.first() else { continue };
                let names: Vec<String> = dead.iter().map(|&v| cx.name(v).to_string()).collect();
                let what = if names.len() == 1 { "variant" } else { "variants" };
                let is = if names.len() == 1 { "is" } else { "are" };
                let text = format!("{what} {} {is} never constructed", listed(&names));
                let at = cx.def(first);
                cx.emit_of(first, &DEAD_CODE, (at.ast, at.node), cx.ast(at.ast).nodes[at.node as usize].tok, text, vec![]);
            }
            _ => {}
        }
    }
}
