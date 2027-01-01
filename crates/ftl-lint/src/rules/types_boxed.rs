//! Types as written that allocate or borrow more than they need.

use ftl_resolve::{PRIMITIVES, To};
use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;
use ftl_types::ty::Kind;

use super::types_heap::{heap, owned_cow};
use crate::cx::Fact;
use crate::exports::Exports;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static BORROWED_BOX: Lint = lint("clippy::borrowed_box", Group::Complexity);
pub(super) static BOX_COLLECTION: Lint = lint("clippy::box_collection", Group::Perf);
pub(super) static REDUNDANT: Lint = lint("clippy::redundant_allocation", Group::Perf);
pub(super) static VEC_BOX: Lint = lint("clippy::vec_box", Group::Complexity);
pub(super) static OPTION_OPTION: Lint = lint("clippy::option_option", Group::Pedantic);
pub(super) static LINKEDLIST: Lint = lint("clippy::linkedlist", Group::Pedantic);
pub(super) static RC_BUFFER: Lint = lint("clippy::rc_buffer", Group::Restriction);
pub(super) static RC_MUTEX: Lint = lint("clippy::rc_mutex", Group::Restriction);
pub(super) static OWNED_COW: Lint = lint("clippy::owned_cow", Group::Style);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&BORROWED_BOX, &BOX_COLLECTION, &REDUNDANT, &VEC_BOX, &OPTION_OPTION, &LINKEDLIST, &RC_BUFFER, &RC_MUTEX, &OWNED_COW],
    pass: Pass::Finish(written_types),
}];

/// Where a type is written.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub(super) d: u32,
    pub(super) ast: u32,
    /// In a body, clippy looks no further than the references.
    pub(super) local: bool,
    /// What others may see is not to be changed.
    pub(super) exported: bool,
}

fn written_types(cx: &mut Cx, facts: &[Fact]) {
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    for d in defs {
        let def = cx.def(d);
        if def.node == 0 || cx.from_macro(def.ast) {
            continue;
        }
        let parent = cx.def(def.parent);
        let trait_impl = parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
        let ast = cx.ast(def.ast);
        let mut types: Vec<(Id, bool)> = vec![];
        let mut body = 0;
        match def.kind {
            K::Fn => {
                let parts = cx.parts(d);
                body = parts[4];
                if !trait_impl {
                    for &p in if parts[2] == 0 { &[][..] } else { ast.list(parts[2]) } {
                        if let Some(p) = cx.low.c.r.strip(def.ast, p)
                            && ast.nodes[p as usize].kind == K::Param
                        {
                            types.push((ast.nodes[p as usize].b, true));
                        }
                    }
                    types.push((parts[3], true));
                }
            }
            K::Const if !trait_impl => types.push((cx.parts(d)[2], true)),
            K::Static => types.push((cx.parts(d)[1], true)),
            K::TypeAlias if parent.kind == K::Trait => types.push((cx.parts(d)[3], true)),
            K::Struct | K::Union | K::Enum => {
                let in_enum = def.kind == K::Enum;
                syntax::walk(ast, def.node, &mut |x| {
                    let n = ast.nodes[x as usize];
                    if n.kind == K::Field {
                        types.push((n.b, in_enum || n.a != 0 && ast.nodes[n.a as usize].a == 0));
                    }
                    true
                });
            }
            _ => continue,
        }
        let exported = !types.is_empty() && exports.has(cx, d);
        for (t, public) in types {
            check(cx, Place { d, ast: def.ast, local: false, exported: exported && public && cx.settings.avoid_breaking_exported_api }, t, false);
        }
        if body != 0 {
            let mut lets = vec![];
            syntax::walk(ast, body, &mut |x| {
                let n = ast.nodes[x as usize];
                if n.kind == K::Let {
                    lets.push(ast.list(n.a)[1]);
                }
                !matches!(n.kind, K::Fn | K::Struct | K::Enum | K::Impl | K::Mod | K::Trait)
            });
            for t in lets {
                check(cx, Place { d, ast: def.ast, local: true, exported: false }, t, false);
            }
        }
    }
}

/// What a written path names: its name and crate, for the types of the standard library.
pub(super) fn named<'a>(cx: &Cx<'_, 'a>, a: u32, x: Id) -> Option<(&'a str, &'a str)> {
    if x == 0 || cx.ast(a).nodes[x as usize].kind != K::Path {
        return None;
    }
    let To::Def(d) = cx.low.c.r.at(a, x).to() else { return None };
    let krate = cx.crate_of(d);
    matches!(krate, "core" | "alloc" | "std").then(|| (cx.name(d), krate))
}

pub(super) fn name_of<'a>(cx: &Cx<'_, 'a>, a: u32, x: Id) -> &'a str {
    named(cx, a, x).map_or("", |n| n.0)
}

/// The types among the arguments of the segments of a path, those of the last one only if asked.
pub(super) fn arguments(cx: &Cx, a: u32, x: Id, last: bool) -> Vec<Id> {
    let ast = cx.ast(a);
    let segments = ast.list(ast.nodes[x as usize].a);
    let segments = if last { &segments[segments.len().saturating_sub(1)..] } else { segments };
    let mut out = vec![];
    for &s in segments {
        let args = ast.nodes[s as usize].a;
        if args != 0 {
            out.extend(ast.list(args).iter().copied().filter(|&t| !matches!(ast.nodes[t as usize].kind, K::Lifetime | K::Assoc)));
        }
    }
    out
}

pub(super) fn first(cx: &Cx, a: u32, x: Id) -> Option<Id> {
    arguments(cx, a, x, true).first().copied()
}

/// Whether the written type surely has a size.
pub(super) fn sized(cx: &mut Cx, a: u32, x: Id) -> bool {
    let ast = cx.ast(a);
    match ast.nodes[x as usize].kind {
        K::Slice | K::Dyn => false,
        K::Path => match cx.low.c.r.at(a, x).to() {
            To::Primitive(k) => PRIMITIVES[k as usize] != "str",
            To::Def(d) if cx.def(d).kind == K::TypeAlias => false,
            To::Def(d) => matches!(cx.def(d).kind, K::Struct | K::Enum | K::Union) && !matches!(cx.name(d), "Path" | "OsStr" | "CStr") && !unsized_tail(cx, d),
            _ => false,
        },
        _ => true,
    }
}

/// Whether the last field of a struct has no size.
fn unsized_tail(cx: &mut Cx, d: u32) -> bool {
    if cx.def(d).kind != K::Struct {
        return false;
    }
    let Some(t) = cx.low.c.fields(d).last().map(|f| f.ty) else { return false };
    match cx.kind(t) {
        Kind::Slice(_) | Kind::Dyn(..) => true,
        Kind::Prim(_) => cx.low.c.show(t) == "str",
        Kind::Adt(e, _) => e != d && unsized_tail(cx, e),
        _ => false,
    }
}

/// The size of a type of no arguments, when it is known.
pub(super) fn size(cx: &mut Cx, a: u32, x: Id) -> Option<u64> {
    let ast = cx.ast(a);
    if ast.nodes[x as usize].kind != K::Path || !arguments(cx, a, x, false).is_empty() {
        return None;
    }
    match cx.low.c.r.at(a, x).to() {
        To::Primitive(k) => {
            let name = PRIMITIVES[k as usize];
            match name {
                "bool" => Some(1),
                "char" => Some(4),
                "usize" | "isize" => Some(8),
                "str" => None,
                _ => name[1..].parse::<u64>().ok().map(|b| b / 8),
            }
        }
        To::Def(d) if matches!(cx.def(d).kind, K::Struct | K::Enum) && cx.low.c.generics(d).identity.is_empty() && !unsized_tail(cx, d) => {
            let t = cx.low.c.self_ty(d);
            cx.low.c.is_sized(t).then(|| cx.low.layout(t).size)
        }
        _ => None,
    }
}

fn check(cx: &mut Cx, at: Place, x: Id, nested: bool) {
    if x == 0 {
        return;
    }
    let a = at.ast;
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    // Where the type is very complex, nothing else is said.
    if !nested && crate::rules::types::too_complex(ast, x, cx.settings.type_complexity) {
        return;
    }
    let list = |l: u32| if l == 0 { vec![] } else { ast.list(l).to_vec() };
    match n.kind {
        K::Path => {
            if !at.exported && !at.local && heap(cx, at, x) {
                return;
            }
            if at.local {
                owned_cow(cx, at, x);
            } else {
                for t in arguments(cx, a, x, false) {
                    check(cx, at, t, true);
                }
            }
        }
        K::Ref | K::RefMut => {
            if n.kind == K::Ref && borrowed_box(cx, at, x) {
                return;
            }
            check(cx, at, n.a, true);
        }
        K::Slice | K::Array | K::PtrConst | K::PtrMut => check(cx, at, n.a, true),
        K::TupleType => {
            for t in list(n.a) {
                check(cx, at, t, true);
            }
        }
        _ => {}
    }
}

fn borrowed_box(cx: &mut Cx, at: Place, x: Id) -> bool {
    let a = at.ast;
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    let inner = n.a;
    if name_of(cx, a, inner) != "Box" || ast.list(ast.nodes[inner as usize].a).len() != 1 {
        return false;
    }
    let Some(boxed) = first(cx, a, inner) else { return false };
    let b = ast.nodes[boxed as usize];
    let text = |cx: &Cx, x: Id| syntax::snippet(cx.low.c.r.s, a, x).to_string();
    let inner_text = text(cx, boxed);
    // `&Box<dyn Any>` is something else than `&dyn Any`.
    if b.kind == K::Dyn && inner_text.contains("Any") {
        return false;
    }
    let lifetime = if n.b != 0 { format!("{} ", cx.text(a, n.b)) } else { String::new() };
    let parens = b.kind == K::Dyn && inner_text.contains('+');
    let suggestion = if parens { format!("&{lifetime}({inner_text})") } else { format!("&{lifetime}{inner_text}") };
    let mut notes = vec![(NOWHERE, format!("help: consider using just `&T`: `{suggestion}`"))];
    if b.kind == K::Dyn {
        notes.push((NOWHERE, "help: call `.as_ref()` to convert the `&Box<dyn Trait>` to a `&dyn Trait`".into()));
    }
    cx.emit_in(at.d, &BORROWED_BOX, (a, x), "you seem to be trying to use `&Box<T>`", notes);
    true
}
