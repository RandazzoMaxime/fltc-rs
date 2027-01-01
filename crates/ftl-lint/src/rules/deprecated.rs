//! `deprecated`: what names something with `#[deprecated]`, in paths and in the typed bodies.

use std::collections::HashSet;

use ftl_resolve::To;
use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;
use ftl_syntax::lex::{IDENT, TEXT};
use ftl_types::tree::{E, P, Tree};

use super::must_use::{has_attribute, path};
use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static DEPRECATED: Lint = lint("deprecated", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[&DEPRECATED], pass: Pass::Item(paths) }, Rule { lints: &[], pass: Pass::Body(body) }];

/// What the attribute at a token says: `note`, unless the deprecation is of a release still to come.
fn note(cx: &Cx, (a, at): (u32, u32)) -> Option<String> {
    let t = &cx.ast(a).tokens;
    let s = cx.low.c.r.s;
    let string = |k: usize| {
        let from = t.start[k] as usize;
        let to = t.start.get(k + 1).map_or(s.text.len(), |&e| e as usize);
        let text = s.text.get(from..to).unwrap_or("");
        let text = &text[text.find('"').map_or(0, |i| i + 1)..];
        text[..text.rfind('"').unwrap_or(text.len())].to_string()
    };
    let at = at as usize;
    if t.kind[at + 1] == b'=' && t.kind[at + 2] == TEXT {
        return Some(format!(": {}", string(at + 2)));
    }
    let mut note = String::new();
    if t.kind[at + 1] == b'(' {
        for k in at + 2..t.data[at + 1] as usize {
            if t.kind[k] != IDENT || t.kind[k + 1] != b'=' || t.kind[k + 2] != TEXT {
                continue;
            }
            match cx.text(a, k as u32) {
                "note" => note = format!(": {}", string(k + 2)),
                "since" => {
                    let since = string(k + 2);
                    let mut parts = since.split('.').map(|p| p.parse::<u32>().ok());
                    // Only the library's own are compared with the compiler.
                    let library = matches!(cx.text_or(a, at as u32), "rustc_deprecated") || since == "TBD";
                    if library || matches!((parts.next().flatten(), parts.next().flatten()), (Some(major), Some(minor)) if (major, minor) > (1, 101)) {
                        return None;
                    }
                }
                _ => {}
            }
        }
    }
    Some(note)
}

/// Nothing is said inside of what is deprecated itself.
fn inside_deprecated(cx: &Cx) -> bool {
    let krate = cx.krate();
    let mut x = cx.d;
    while x != 0 && cx.def(x).krate == krate {
        if has_attribute(cx, x, "deprecated").is_some() {
            return true;
        }
        x = cx.parent(x);
    }
    false
}

fn say(cx: &mut Cx, place: (u32, Id), tok: u32, what: &str, name: String, note: String) {
    if cx.from_macro(place.0) || cx.ast(place.0).tokens.from(tok) != 0 {
        return;
    }
    cx.emit_at(&DEPRECATED, place, tok, format!("use of deprecated {what} `{name}`{note}"), vec![]);
}

fn kind_of(cx: &mut Cx, d: u32, value: bool) -> &'static str {
    let def = cx.def(d);
    let parent = cx.def(def.parent).kind;
    match def.kind {
        K::Fn if parent == K::Trait => "method",
        K::Fn if parent == K::Impl => {
            let params = cx.parts(d)[2];
            let ast = cx.ast(def.ast);
            let has_self = params != 0 && ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam);
            if has_self { "method" } else { "associated function" }
        }
        K::Fn => "function",
        K::Const if matches!(parent, K::Impl | K::Trait) => "associated constant",
        K::Const => "constant",
        K::Static => "static",
        K::Struct if value => {
            let body = cx.parts(d)[2];
            if body == 0 { "unit struct" } else if cx.ast(def.ast).nodes[body as usize].kind == K::Tuple { "tuple struct" } else { "struct" }
        }
        K::Struct => "struct",
        K::Union => "union",
        K::Enum => "enum",
        K::Trait => "trait",
        K::TypeAlias => "type alias",
        K::Variant => {
            let body = cx.ast(def.ast).nodes[def.node as usize].a;
            if body == 0 { "unit variant" } else if cx.ast(def.ast).nodes[body as usize].kind == K::Tuple { "tuple variant" } else { "struct variant" }
        }
        K::Mod => "module",
        _ => "item",
    }
}

fn check(cx: &mut Cx, d: u32, place: (u32, Id), tok: u32, value: bool) {
    let Some(at) = has_attribute(cx, d, "deprecated") else { return };
    let Some(note) = note(cx, at) else { return };
    let what = kind_of(cx, d, value);
    let name = path(cx, d);
    say(cx, place, tok, what, name, note);
}

/// The token of the last segment of a path.
fn last_token(cx: &Cx, a: u32, x: Id) -> Option<u32> {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    let &last = ast.list(n.a).last()?;
    Some(ast.nodes[last as usize].tok)
}

fn paths(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 || cx.from_macro(def.ast) || inside_deprecated(cx) {
        return;
    }
    let a = def.ast;
    let ast = cx.ast(a);
    let mut found = vec![];
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::With && cx.low.c.r.strip(a, x).is_none() || x != def.node && super::names::is_item(n.kind) {
            return false;
        }
        match n.kind {
            K::Path => found.push((x, x)),
            K::StructExpr | K::StructPat if n.a != 0 => found.push((x, n.a)),
            _ => {}
        }
        true
    });
    let mut seen = HashSet::new();
    for (node, p) in found {
        let res = match cx.low.c.r.at(a, p) {
            r if r.to() == To::None => cx.low.c.r.at(a, node),
            r => r,
        };
        if res.rest() != 0 {
            continue;
        }
        let (To::Def(d), Some(tok)) = (res.to(), last_token(cx, a, p)) else { continue };
        if seen.insert(tok) {
            let value = node != p;
            check(cx, d, (a, node), tok, value);
        }
    }
}

/// The attribute on the field of a struct or variant, and its name.
fn field(cx: &Cx, d: u32, k: u32) -> Option<((u32, u32), String)> {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let mut fields = 0;
    syntax::walk(ast, def.node, &mut |x| {
        if matches!(ast.nodes[x as usize].kind, K::Fields) && fields == 0 {
            fields = x;
        }
        fields == 0
    });
    if fields == 0 {
        return None;
    }
    let f = ast.list(ast.nodes[fields as usize].a).iter().filter(|&&f| cx.low.c.r.strip(def.ast, f).is_some()).nth(k as usize).copied()?;
    let node = cx.low.c.r.strip(def.ast, f)?;
    let mut found = None;
    for list in crate::around(cx, def.ast, node) {
        cx.low.c.r.s.attributes(def.krate as usize, ast, list, |at| {
            if cx.text_or(def.ast, at as u32) == "deprecated" {
                found = Some((def.ast, at as u32));
            }
        });
    }
    Some((found?, cx.text(def.ast, ast.nodes[node as usize].tok).to_string()))
}

fn say_field(cx: &mut Cx, d: u32, k: u32, place: (u32, Id), tok: u32) {
    let Some((at, name)) = field(cx, d, k) else { return };
    let Some(note) = note(cx, at) else { return };
    let owner = path(cx, d);
    say(cx, place, tok, "field", format!("{owner}::{name}"), note);
}

/// The token of the name that a struct expression or pattern gives for a field.
fn named(cx: &Cx, a: u32, x: Id, name: u32) -> Option<(Id, u32)> {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    if !matches!(n.kind, K::StructExpr | K::StructPat) {
        return None;
    }
    ast.list(n.b).iter().find_map(|&f| {
        let tok = ast.nodes[cx.low.c.r.strip(a, f)? as usize].tok;
        (ast.tokens.kind[tok as usize] == IDENT && ast.tokens.data[tok as usize] == name).then_some((f, tok))
    })
}

/// What only the types tell: methods, associated items of a type, and fields.
fn body(cx: &mut Cx, tree: &Tree) {
    if inside_deprecated(cx) {
        return;
    }
    let field_name = |cx: &Cx, d: u32, k: u32| {
        let def = cx.def(d);
        let ast = cx.ast(def.ast);
        let mut names = vec![];
        syntax::walk(ast, def.node, &mut |x| {
            let n = ast.nodes[x as usize];
            if n.kind == K::Field && cx.low.c.r.strip(def.ast, x).is_some() {
                names.push(ast.tokens.data[n.tok as usize]);
            }
            true
        });
        names.get(k as usize).copied()
    };
    for (x, e) in tree.exprs.iter().enumerate() {
        let (a, node) = tree.spans[x];
        if node == 0 || cx.from_macro(a) {
            continue;
        }
        let n = cx.ast(a).nodes[node as usize];
        let d = match &e.e {
            E::Fn => cx.called(tree, x as u32),
            E::Const(d, _) | E::Static(d) => Some(*d),
            E::Field(of, k) => {
                if n.kind == K::FieldOf
                    && let ftl_types::ty::Kind::Adt(d, _) = cx.kind(tree.exprs[*of as usize].ty)
                    && cx.def(d).kind == K::Struct
                {
                    let from = syntax::first_token(cx.ast(a), node);
                    say_field(cx, d, *k, (a, node), from);
                }
                None
            }
            E::Adt(d, fields, _) => {
                for &(k, _) in fields.iter() {
                    if let Some(name) = field_name(cx, *d, k)
                        && let Some((f, tok)) = named(cx, a, node, name)
                    {
                        say_field(cx, *d, k, (a, f), tok);
                    }
                }
                None
            }
            _ => None,
        };
        let Some(d) = d else { continue };
        match n.kind {
            K::Method => {
                let ast = cx.ast(a);
                if let [segment, _] = ast.list(n.b)[..] {
                    let tok = ast.nodes[segment as usize].tok;
                    check(cx, d, (a, node), tok, true);
                }
            }
            // A path that names resolution followed to the end has been looked at.
            K::Path if cx.low.c.r.at(a, node).rest() != 0 => {
                if let Some(tok) = last_token(cx, a, node) {
                    check(cx, d, (a, node), tok, true);
                }
            }
            _ => {}
        }
    }
    for (p, pat) in tree.pats.iter().enumerate() {
        let P::Adt(d, fields) = &pat.p else { continue };
        let Some(&(a, node)) = tree.pat_spans.get(p) else { continue };
        if node == 0 || cx.from_macro(a) {
            continue;
        }
        for &(k, _) in fields {
            if let Some(name) = field_name(cx, *d, k)
                && let Some((f, tok)) = named(cx, a, node, name)
            {
                say_field(cx, *d, k, (a, f), tok);
            }
        }
    }
}
