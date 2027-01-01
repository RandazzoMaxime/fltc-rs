//! `or_fun_call`: a value that costs something, made even where it is not used.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint};

static OR_FUN: Lint = lint("clippy::or_fun_call", Group::Nursery);

pub static RULES: &[Rule] = &[Rule { lints: &[&OR_FUN], pass: Pass::Body(or_fun) }];

/// As `eager_or_lazy` of clippy, in the order in which one wins.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Eagerness {
    Eager,
    Keep,
    Lazy,
    /// Cannot be moved into a closure.
    Stays,
}

fn constant(tree: &Tree, x: Id) -> bool {
    match tree.exprs[x as usize].e {
        E::Int(_) | E::Float(_) | E::Str(_) | E::Bytes(_) | E::Const(..) | E::Param(_) => true,
        E::Ref(_, y) | E::Coerce(y) | E::Cast(y) | E::Neg(y) => constant(tree, y),
        E::Bin(_, a, b) => constant(tree, a) && constant(tree, b),
        E::Tuple(ref l) | E::Array(ref l) => l.iter().all(|&y| constant(tree, y)),
        _ => false,
    }
}

/// What a call of `d` says by itself.
fn function(cx: &mut Cx, tree: &Tree, d: u32, args: &[Id]) -> Eagerness {
    if matches!(cx.def(d).kind, K::Struct | K::Variant) {
        return Eagerness::Eager;
    }
    // A `const fn` of constants can be evaluated when the program is built.
    if crate::help::qualifier(cx, d, "const") && args.iter().all(|&a| constant(tree, a)) {
        return Eagerness::Keep;
    }
    let name = cx.name(d);
    let Some(MethodOf::Type(this)) = cx.method_of(d) else { return Eagerness::Lazy };
    if (matches!(name, "len" | "is_empty") || name.starts_with("as_")) && !args.is_empty() {
        return if matches!(cx.crate_of(d), "core" | "alloc" | "std") { Eagerness::Eager } else { Eagerness::Keep };
    }
    // What only passes on values of type parameters is taken to be cheap by clippy, sometimes: not said.
    let generic = matches!(cx.kind(this), Kind::Adt(_, args) if cx.low.c.t.get(args).iter().any(|&a| matches!(cx.kind(cx.peel(a)), Kind::Param(..))));
    if generic { Eagerness::Keep } else { Eagerness::Lazy }
}

fn eagerness(cx: &mut Cx, tree: &Tree, x: Id) -> Eagerness {
    use Eagerness::*;
    let mut worst = Eager;
    let mut below = vec![];
    match tree.exprs[x as usize].e {
        E::Call(f, ref args) => {
            worst = match cx.called(tree, f) {
                Some(d) => function(cx, tree, d, args),
                None => Lazy,
            };
            below.extend(args.iter().copied());
        }
        E::CallTrait(..) | E::Loop(..) | E::While(..) | E::For(..) => return Lazy,
        E::Break(..) | E::Continue(_) | E::Return(_) | E::Try(..) | E::Await(_) | E::Asm(..) => return Stays,
        E::Index(a, i) | E::OverIndex(a, i) => {
            worst = if is_copy(cx, tree.exprs[i as usize].ty) { Keep } else { Lazy };
            below.extend([a, i]);
        }
        E::Bin(_, a, b) => {
            let primitive = |cx: &Cx, y: Id| matches!(cx.kind(tree.exprs[y as usize].ty), Kind::Prim(_));
            worst = if primitive(cx, a) && primitive(cx, b) { Keep } else { Lazy };
            below.extend([a, b]);
        }
        E::Adt(_, ref fields, base) => {
            if crate::expr::has_drop(cx, tree.exprs[x as usize].ty, 0) {
                return Stays;
            }
            below.extend(fields.iter().map(|f| f.1).chain(base));
        }
        E::OverDeref(a) => {
            worst = Keep;
            below.push(a);
        }
        E::Block(ref stmts, end) => {
            if !stmts.is_empty() {
                worst = Keep;
            }
            below.extend(end);
        }
        E::Assign(..) | E::AssignOp(..) => worst = Keep,
        _ => crate::expr::each_child(cx, tree, x, &mut |y| below.push(y)),
    }
    for y in below {
        worst = worst.max(eagerness(cx, tree, y));
    }
    worst
}

/// Whether there is a call in the argument that `or_fun_call` looks at; `unwrap_or_default` has `T::new()`.
fn calls(cx: &mut Cx, tree: &Tree, name: &str, arg: Id) -> bool {
    let top = peel_block(tree, arg);
    let default = matches!(name, "unwrap_or" | "or_insert")
        && path_call(cx, tree, top).is_some_and(|(d, args)| args.is_empty() && matches!(cx.name(d), "new" | "default"));
    !default
        && crate::expr::subtree(cx, tree, top).into_iter().any(|y| match tree.exprs[y as usize].e {
            E::Call(f, _) => !cx.called(tree, f).is_some_and(|d| matches!(cx.def(d).kind, K::Struct | K::Variant)),
            E::Index(..) | E::OverIndex(..) => true,
            _ => false,
        })
}

fn or_fun(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std || !(1..=2).contains(&m.args.len()) || !cx.wants(&OR_FUN, m.at) {
            continue;
        }
        let known = matches!(
            (m.of, m.name),
            ("Entry", "or_insert")
                | ("Option", "map_or" | "ok_or" | "or" | "unwrap_or" | "get_or_insert" | "and")
                | ("Result", "map_or" | "or" | "unwrap_or" | "and")
        );
        let arg = m.args[0];
        if known && calls(cx, tree, m.name, arg) && eagerness(cx, tree, arg) == Eagerness::Lazy {
            cx.emit(&OR_FUN, m.name_at, format!("function call inside of `{}`", m.name), vec![(NOWHERE, "help: try".into())]);
        }
    }
}
