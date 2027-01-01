//! `unused_variables` and `unused_mut`: how each binding of a body is used.

use std::collections::{HashMap, HashSet};

use ftl_syntax::lex::{IDENT, kw};
use ftl_types::tree::{By, E, Future, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, parents};

static UNUSED_VARIABLES: Lint = lint("unused_variables", Group::Rustc);
static UNUSED_MUT: Lint = lint("unused_mut", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNUSED_VARIABLES, &UNUSED_MUT], pass: Pass::Body(unused) }];

/// The local that a place is part of, if changing the place needs that local to be `mut`.
fn root(cx: &Cx, tree: &Tree, mut x: Id) -> Option<u32> {
    loop {
        x = match &tree.exprs[x as usize].e {
            E::Local(l) => return Some(*l),
            E::Field(y, _) | E::Index(y, _) | E::OverIndex(y, _) | E::OverDeref(y) | E::Coerce(y) => *y,
            // What `OverIndex` and `OverDeref` borrow.
            E::Ref(_, y) => *y,
            E::Deref(y) => match cx.kind(tree.exprs[*y as usize].ty) {
                // Writing through a reference asks nothing of what holds it, but autoref borrows it.
                Kind::Ref(..) | Kind::Ptr(..) => match &tree.exprs[*y as usize].e {
                    E::Ref(_, z) => *z,
                    _ => return None,
                },
                _ => *y,
            },
            _ => return None,
        };
    }
}

fn binds_by_ref_mut(tree: &Tree, p: u32) -> bool {
    let has = |q: &u32| binds_by_ref_mut(tree, *q);
    match &tree.pats[p as usize].p {
        P::Bind(_, by, sub) => *by == By::RefMut || sub.iter().any(has),
        P::Adt(_, l) | P::Tuple(l) => l.iter().any(|f| has(&f.1)),
        P::Slice(a, b, c) => a.iter().chain(b).chain(c).any(has),
        P::Or(l) => l.iter().any(has),
        P::Deref(s) => has(s),
        _ => false,
    }
}

fn unused(cx: &mut Cx, tree: &Tree) {
    let up = parents(tree);
    // What a closure writes to is used by it.
    let closures: HashSet<Id> = tree
        .exprs
        .iter()
        .filter_map(|x| match x.e {
            E::Closure(n) => Some(&cx.low.c.closures[n as usize]),
            _ => None,
        })
        .filter(|c| c.future != Future::Fn)
        .map(|c| c.body)
        .collect();
    let in_closure = |mut x: Id| loop {
        if closures.contains(&x) {
            return true;
        }
        x = up[x as usize];
        if x == Id::MAX {
            return false;
        }
    };
    let mut targets = HashSet::new();
    let mut written = HashSet::new();
    let mut changed = HashSet::new();
    for (k, x) in tree.exprs.iter().enumerate() {
        let mut change = |y: Id| changed.extend(root(cx, tree, y));
        match &x.e {
            E::Assign(to, _) | E::AssignOp(_, to, _) => {
                change(*to);
                let mut y = *to;
                let mut field = false;
                while let E::Field(z, _) | E::Coerce(z) = &tree.exprs[y as usize].e {
                    field |= matches!(tree.exprs[y as usize].e, E::Field(..));
                    y = *z;
                }
                if let E::Local(l) = tree.exprs[y as usize].e
                    && !in_closure(k as Id)
                    // A value with a destructor is read when it goes, with what was written to its fields.
                    && !(field && cx.low.needs_drop(tree.exprs[y as usize].ty))
                {
                    targets.insert(y);
                    written.insert(l);
                }
            }
            E::Ref(true, y) | E::Raw(true, y) => change(*y),
            E::Match(of, arms) => {
                if arms.iter().any(|a| binds_by_ref_mut(tree, a.0)) {
                    change(*of);
                }
            }
            E::Let(p, of) if binds_by_ref_mut(tree, *p) => change(*of),
            E::Block(stmts, _) => {
                for s in stmts {
                    if let Stmt::Let(p, Some(of), _) = s
                        && binds_by_ref_mut(tree, *p)
                    {
                        change(*of);
                    }
                }
            }
            // A closure that changes what it took is called through a `&mut` that is not written down.
            E::CallTrait(t, f, _) if cx.name(*t) != "Fn" => change(*f),
            E::Call(f, _) if matches!(cx.kind(tree.exprs[*f as usize].ty), Kind::Closure(..)) => change(*f),
            E::Asm(_, operands) => operands.iter().filter_map(|o| o.output).for_each(change),
            _ => {}
        }
    }
    let used: HashSet<u32> = tree
        .exprs
        .iter()
        .enumerate()
        .filter_map(|(k, x)| match x.e {
            E::Local(l) if !targets.contains(&(k as Id)) => Some(l),
            _ => None,
        })
        .collect();
    // Where each local is bound; more than once in alternatives.
    let mut bound: HashMap<u32, u32> = HashMap::new();
    for (p, pat) in tree.pats.iter().enumerate() {
        if let P::Bind(l, _, _) = pat.p
            && (l as usize) < cx.low.c.r.locals.len()
        {
            bound.entry(l).or_insert(p as u32);
        }
    }
    let mut bound: Vec<(u32, u32)> = bound.into_iter().collect();
    bound.sort_unstable_by_key(|b| b.1);
    for (l, p) in bound {
        let (a, tok) = cx.low.c.r.locals[l as usize];
        let tokens = &cx.ast(a).tokens;
        if cx.from_macro(a) || tokens.kind[tok as usize] != IDENT || tokens.from(tok) != 0 {
            continue;
        }
        let name = cx.text(a, tok);
        if name.starts_with('_') || tokens.data[tok as usize] == kw::self_ {
            continue;
        }
        let Some(&(sa, node)) = tree.pat_spans.get(p as usize) else { continue };
        if sa != a {
            continue;
        }
        let is_mut = tok > 0 && tokens.kind[tok as usize - 1] == IDENT && tokens.data[tok as usize - 1] == kw::mut_;
        let by_value = matches!(tree.pats[p as usize].p, P::Bind(_, By::Value, _));
        if is_mut && by_value && !changed.contains(&l) {
            cx.emit_at(&UNUSED_MUT, (a, node), tok, "variable does not need to be mutable", vec![(NOWHERE, "help: remove this `mut`".into())]);
        }
        // The pattern as a whole, with what stands before the name.
        let from = if is_mut { tok - 1 } else { tok };
        if used.contains(&l) {
            continue;
        }
        if written.contains(&l) {
            let notes = vec![(NOWHERE, format!("note: consider using `_{name}` instead"))];
            cx.emit_at(&UNUSED_VARIABLES, (a, node), from, format!("variable `{name}` is assigned to, but never used"), notes);
        } else {
            // A field written short, as in `S { a }`.
            let field = matches!(tokens.kind.get(tok as usize + 1), Some(b',' | b'}')) && matches!(tokens.kind.get(tok as usize - 1), Some(b'{' | b','))
                && cx.ast(a).nodes[node as usize].kind == ftl_syntax::Kind::FieldPat;
            let help = if field { format!("help: try ignoring the field: `{name}: _`") } else { format!("help: if this is intentional, prefix it with an underscore: `_{name}`") };
            cx.emit_at(&UNUSED_VARIABLES, (a, node), from, format!("unused variable: `{name}`"), vec![(NOWHERE, help)]);
        }
    }
}
