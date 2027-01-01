//! What a function does with what it is given.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty};
use crate::exports::Exports;
use crate::{Cx, Group, Lint, Pass, Rule, lint};

static RAW_DEREF: Lint = lint("clippy::not_unsafe_ptr_arg_deref", Group::Correctness);
static GETTERS: Lint = lint("clippy::misnamed_getters", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&RAW_DEREF, &GETTERS], pass: Pass::Body(functions) }];

fn functions(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || tree.number != cx.d || cx.from_macro(def.ast) {
        return;
    }
    getter(cx, tree);
    raw_deref(cx, tree);
}

fn raw_deref(cx: &mut Cx, tree: &Tree) {
    if expr::declared_unsafe(cx, cx.d) || !Exports::by_path(cx, cx.d) {
        return;
    }
    let pointers: Vec<u32> = tree
        .params
        .iter()
        .filter_map(|&(p, t)| match tree.pats[p as usize].p {
            P::Bind(local, ..) if matches!(cx.kind(t), Kind::Ptr(..)) => Some(local),
            _ => None,
        })
        .collect();
    if pointers.is_empty() {
        return;
    }
    let mut found = vec![];
    for k in expr::walk(cx, tree).order {
        let checked: Vec<Id> = match tree.exprs[k as usize].e {
            E::Deref(p) if matches!(cx.kind(ty(tree, p)), Kind::Ptr(..)) => vec![p],
            E::Call(f, ref args) => {
                let unsafe_call = match cx.kind(ty(tree, f)) {
                    Kind::FnDef(d, _) => expr::declared_unsafe(cx, d),
                    Kind::FnPtr(..) => false,
                    _ => false,
                };
                if unsafe_call { args.to_vec() } else { vec![] }
            }
            _ => vec![],
        };
        for x in checked {
            let x = expr::unadjusted(tree, x);
            if matches!(tree.exprs[x as usize].e, E::Local(l) if pointers.contains(&l)) {
                found.push(x);
            }
        }
    }
    for x in found {
        let text = "this public function might dereference a raw pointer but is not marked `unsafe`";
        cx.emit(&RAW_DEREF, expr::at(tree, x), text, vec![]);
    }
}

/// `fn name(&self) -> &T { &self.other }` where there is a `self.name` of the same type.
fn getter(cx: &mut Cx, tree: &Tree) {
    let &[(this, _)] = &tree.params[..] else { return };
    let P::Bind(this, ..) = tree.pats[this as usize].p else { return };
    let params = cx.parts(cx.d)[2];
    let ast = cx.ast(cx.def(cx.d).ast);
    if params == 0 || !ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam) {
        return;
    }
    // A block of one expression, or of an `unsafe` block of one.
    let mut x = tree.root;
    loop {
        x = match tree.exprs[x as usize].e {
            E::Block(ref stmts, Some(end)) if stmts.is_empty() => end,
            E::Coerce(y) | E::Ref(_, y) | E::Deref(y) if tree.spans[x as usize] == tree.spans[y as usize] => y,
            _ => break,
        };
    }
    let whole = x;
    if let E::Ref(_, y) = tree.exprs[x as usize].e {
        x = y;
    }
    let E::Field(of, index) = tree.exprs[x as usize].e else { return };
    let base = expr::unadjusted(tree, of);
    let mut inner = base;
    while let E::Field(y, _) = tree.exprs[inner as usize].e {
        inner = expr::unadjusted(tree, y);
    }
    if !matches!(tree.exprs[inner as usize].e, E::Local(l) if l == this) {
        return;
    }
    let owner = cx.peel(ty(tree, of));
    let Kind::Adt(d, _) = cx.kind(owner) else { return };
    let fields = cx.low.c.fields(d);
    let mut name = cx.name(cx.d);
    if matches!(cx.kind(tree.params[0].1), Kind::Ref(true, _)) {
        let Some(n) = name.strip_suffix("_mut") else { return };
        name = n;
    }
    if expr::declared_unsafe(cx, cx.d) {
        name = name.strip_suffix("_unchecked").unwrap_or(name);
    }
    let Some(used) = fields.get(index as usize) else { return };
    // The fields of a tuple have no names.
    if fields.iter().any(|f| f.name == u32::MAX) {
        return;
    }
    if cx.low.c.r.s.names.get(used.name) == name {
        return;
    }
    let Some(correct) = fields.iter().find(|f| cx.low.c.r.s.names.get(f.name) == name) else { return };
    if correct.ty != used.ty {
        return;
    }
    let written = expr::snippet(cx, tree, whole);
    let suggestion = match written.rsplit_once('.') {
        Some((left, _)) => format!("{left}.{name}"),
        None => return,
    };
    let at = (cx.def(cx.d).ast, cx.def(cx.d).node);
    let notes = vec![(expr::at(tree, whole), format!("help: consider using: `{suggestion}`"))];
    cx.emit(&GETTERS, at, "getter function appears to return the wrong field", notes);
}
