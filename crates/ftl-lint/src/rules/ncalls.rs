//! Calls and patterns with more than they need.

use std::collections::HashMap;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use super::bcommon::{body_nodes, tokens, upward};
use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint, syntax};

static MUT_PASSED: Lint = lint("clippy::unnecessary_mut_passed", Group::Style);
static CLOSURE_CALL: Lint = lint("clippy::redundant_closure_call", Group::Complexity);
static STRUCT_PATTERN: Lint = lint("clippy::unneeded_struct_pattern", Group::Style);
static MAP_ON: Lint = lint("clippy::unnecessary_map_on_constructor", Group::Complexity);
static OCTAL: Lint = lint("clippy::non_octal_unix_permissions", Group::Correctness);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&MUT_PASSED, &MAP_ON, &OCTAL], pass: Pass::Body(calls) },
    Rule { lints: &[&CLOSURE_CALL], pass: Pass::Item(closure_calls) },
    Rule { lints: &[&STRUCT_PATTERN], pass: Pass::Body(struct_patterns) },
];

fn calls(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Call(f, ref args) = x.e else { continue };
        let (a, x) = tree.spans[k];
        if cx.from_macro(a) {
            continue;
        }
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        if ast.tokens.from(n.tok) != 0 {
            continue;
        }
        let written: Vec<u32> = match n.kind {
            K::Call if n.b != 0 && ast.nodes[n.a as usize].kind == K::Path => ast.list(n.b).to_vec(),
            K::Method => {
                let Some(&list) = ast.list(n.b).get(1) else { continue };
                let mut all = vec![n.a];
                if list != 0 {
                    all.extend(ast.list(list));
                }
                all
            }
            _ => continue,
        };
        if written.len() != args.len() {
            continue;
        }
        let Some(d) = cx.called(tree, f) else { continue };
        mut_passed(cx, a, x, d, &written);
        if n.kind == K::Call && args.len() == 1 && cx.name(d) == "from_mode" && matches!(cx.method_of(d), Some(MethodOf::Trait("PermissionsExt", _))) {
            literal_mode(cx, a, written[0]);
        }
        if n.kind == K::Method && matches!(cx.crate_of(d), "core" | "std") && args.len() == 2 {
            map_on_constructor(cx, tree, a, x, d, args[0], written[0], written[1]);
            mode(cx, d, tree.exprs[args[0] as usize].ty, a, written[1]);
        }
    }
}

/// `f(&mut x)` where `f` takes a shared reference.
fn mut_passed(cx: &mut Cx, a: u32, x: u32, d: u32, written: &[u32]) {
    let ast = cx.ast(a);
    if cx.def(d).kind != K::Fn || !written.iter().any(|&w| ast.nodes[w as usize].kind == K::RefMut) {
        return;
    }
    let sig = cx.low.c.sig(d);
    let n = ast.nodes[x as usize];
    let (kind, name) = if n.kind == K::Method {
        ("method", cx.text_or(a, ast.nodes[ast.list(n.b)[0] as usize].tok).to_string())
    } else {
        ("function", tokens(cx, a, n.a).iter().map(|t| if t.1.is_empty() { (t.0 as char).to_string() } else { t.1.to_string() }).collect())
    };
    for (&w, &p) in written.iter().zip(&sig.params) {
        if ast.nodes[w as usize].kind == K::RefMut && matches!(cx.kind(p), Kind::Ref(false, _) | Kind::Ptr(false, _)) {
            cx.emit(&MUT_PASSED, (a, w), format!("the {kind} `{name}` doesn't need a mutable reference"), vec![]);
        }
    }
}

/// `Some(x).map(f)`
#[allow(clippy::too_many_arguments)]
fn map_on_constructor(cx: &mut Cx, tree: &Tree, a: u32, x: u32, d: u32, value: Id, recv: u32, map: u32) {
    let name = cx.name(d);
    let ast = cx.ast(a);
    if !matches!(name, "map" | "map_err") || ast.nodes[map as usize].kind != K::Path || ast.nodes[recv as usize].kind != K::Call {
        return;
    }
    if !matches!(cx.adt(tree.exprs[value as usize].ty), Some(("Option" | "Result", "core"))) {
        return;
    }
    let callee = ast.nodes[recv as usize].a;
    if ast.nodes[callee as usize].kind != K::Path || ast.tokens.from(ast.nodes[callee as usize].tok) != 0 {
        return;
    }
    let path = tokens(cx, a, callee);
    let last = path.iter().rev().find(|t| !t.1.is_empty()).map_or("", |t| t.1);
    if matches!((last, name), ("Some" | "Ok", "map") | ("Err", "map_err")) {
        cx.emit(&MAP_ON, (a, x), format!("unnecessary `{name}` on constructor `{last}(_)`"), vec![]);
    }
}

/// `options.mode(644)`
fn mode(cx: &mut Cx, d: u32, receiver: ftl_types::ty::Ty, a: u32, arg: u32) {
    let name = cx.name(d);
    let ty = cx.peel(receiver);
    let of = cx.adt(ty).map_or("", |t| t.0);
    let named = match name {
        "mode" => matches!(of, "OpenOptions" | "DirBuilder"),
        "set_mode" => of == "Permissions",
        _ => false,
    };
    if !named || !matches!(cx.method_of(d), Some(MethodOf::Trait(..))) {
        return;
    }
    literal_mode(cx, a, arg);
}

fn literal_mode(cx: &mut Cx, a: u32, arg: u32) {
    let n = cx.ast(a).nodes[arg as usize];
    if n.kind != K::Literal || cx.ast(a).tokens.from(n.tok) != 0 {
        return;
    }
    let text = tokens(cx, a, arg).first().map_or("", |t| t.1);
    if !["0o", "0b", "0x"].iter().any(|p| text.starts_with(p)) && text.starts_with(|c: char| c.is_ascii_digit()) {
        cx.emit(&OCTAL, (a, arg), "using a non-octal value to set unix file permissions", vec![]);
    }
}

fn closure_calls(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let def = cx.def(cx.d);
    let up = upward(cx, a, cx.parts(cx.d)[if def.kind == K::Fn { 4 } else if def.kind == K::Const { 3 } else { 2 }]);
    let unparen = |mut y: u32| {
        while ast.nodes[y as usize].kind == K::Paren {
            y = ast.nodes[y as usize].a;
        }
        y
    };
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::Call || ast.tokens.from(n.tok) != 0 {
            continue;
        }
        let closure = unparen(n.a);
        if ast.nodes[closure as usize].kind != K::Closure || ast.tokens.from(ast.nodes[closure as usize].tok) != 0 {
            continue;
        }
        // With `return` or `?` the body cannot take the place of the call.
        let mut early = false;
        syntax::walk(ast, closure, &mut |y| {
            early |= matches!(ast.nodes[y as usize].kind, K::Return | K::Try);
            true
        });
        if early {
            continue;
        }
        // `(|| || 1)()()` is one place: the outermost call.
        let mut whole = x;
        while let Some(&p) = up.get(&whole)
            && ast.nodes[p as usize].kind == K::Call
            && ast.nodes[p as usize].a == whole
        {
            whole = p;
        }
        cx.emit(&CLOSURE_CALL, (a, whole), "try not to call a closure in the expression where it is declared", vec![]);
    }
}

/// `None {}` and `Unit { .. }`
fn struct_patterns(cx: &mut Cx, tree: &Tree) {
    let mut found = vec![];
    let mut seen = HashMap::new();
    for (k, pat) in tree.pats.iter().enumerate() {
        let P::Adt(d, ref fields) = pat.p else { continue };
        let Some(&(a, x)) = tree.pat_spans.get(k) else { continue };
        if !fields.is_empty() || cx.def(d).kind != K::Variant || cx.from_macro(a) || seen.insert((a, x), ()).is_some() {
            continue;
        }
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        if n.kind != K::StructPat || ast.tokens.from(n.tok) != 0 {
            continue;
        }
        // The variant is written with neither `()` nor `{}`, in the local crate or the library.
        let def = cx.def(d);
        let body = cx.ast(def.ast).nodes[def.node as usize].a;
        if body != 0 || !(def.krate == cx.krate() || matches!(cx.crate_of(d), "core" | "std")) {
            continue;
        }
        if cx.low.c.r.ast(def.ast).nodes.is_empty() {
            continue;
        }
        // From the end of the path: the `{` that no path has.
        let mut first = u32::MAX;
        syntax::walk(ast, ast.nodes[x as usize].a, &mut |y| {
            first = first.min(ast.nodes[y as usize].tok);
            true
        });
        let t = &ast.tokens;
        let Some(brace) = (first as usize..t.len()).find(|&k| t.kind[k] == b'{') else { continue };
        let text = &cx.low.c.r.s.text;
        let end = text[..t.start[brace] as usize].trim_end().len();
        found.push(end as u32);
    }
    found.sort_unstable();
    for at in found {
        cx.emit(&STRUCT_PATTERN, (u32::MAX, at), "struct pattern is not needed for a unit variant", vec![]);
    }
}
