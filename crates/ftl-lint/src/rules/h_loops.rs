//! `for` over `x.iter()` where `&x` does, and over a range without an end that nothing leaves.

use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, expr, lint};

static EXPLICIT_ITER: Lint = lint("clippy::explicit_iter_loop", Group::Pedantic);
static UNBOUNDED: Lint = lint("clippy::for_unbounded_range", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&EXPLICIT_ITER, &UNBOUNDED], pass: Pass::Body(loops) }];

fn loops(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let E::For(label, _, it, _, body) = tree.exprs[k as usize].e else { continue };
        if macro_written(cx, tree.spans[k as usize]) {
            continue;
        }
        let it = expr::for_over(cx, tree, it);
        explicit_iter(cx, tree, it);
        unbounded(cx, tree, k, label, it, body);
    }
}

fn explicit_iter(cx: &mut Cx, tree: &Tree, it: Id) {
    let Some(m) = mcall(cx, tree, it) else { return };
    if !m.std || !m.args.is_empty() || !matches!(m.name, "iter" | "iter_mut") {
        return;
    }
    let t = ty(tree, m.recv);
    let inner = cx.peel(t);
    let known = matches!(cx.kind(inner), Kind::Slice(_) | Kind::Array(..))
        || matches!(std_adt(cx, inner), "Vec" | "VecDeque" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "LinkedList" | "BinaryHeap");
    // Where `&*x` or `&mut *x` would have to be written, the call is kept.
    let borrows_again = match cx.kind(t) {
        Kind::Ref(mutable, u) => mutable || m.name == "iter_mut" || matches!(cx.kind(u), Kind::Ref(..)),
        _ => false,
    };
    if !known || borrows_again {
        return;
    }
    let before = if m.name == "iter_mut" { "&mut " } else { "&" };
    let before = if matches!(cx.kind(t), Kind::Ref(..)) { "" } else { before };
    let help = format!("help: to write this more concisely, try `{before}{}`", text(cx, tree, m.recv));
    let msg = "it is more concise to loop over references to containers instead of using explicit iteration methods";
    cx.emit(&EXPLICIT_ITER, m.at, msg, vec![(NOWHERE, help)]);
}

fn unbounded(cx: &mut Cx, tree: &Tree, k: Id, label: u32, it: Id, body: Id) {
    let x = strip(tree, it);
    let E::Adt(d, ref fields, None) = tree.exprs[x as usize].e else { return };
    if std_name(cx, d) != "RangeFrom" || fields.len() != 1 {
        return;
    }
    let t = ty(tree, fields[0].1);
    if !expr::is_integer(cx, t) && t != ftl_types::ty::CHAR {
        return;
    }
    // Something leaves the loop: `break` of it, `return`, `?`, or what never returns.
    let mut inner = vec![];
    each_own(cx, tree, body, &mut |y| {
        if let E::Loop(l, _) | E::While(l, ..) | E::For(l, ..) = tree.exprs[y as usize].e {
            inner.push(l);
        }
    });
    let mut leaves = false;
    each_own(cx, tree, body, &mut |y| {
        leaves |= match tree.exprs[y as usize].e {
            E::Break(to, _) => to == label || !inner.contains(&to),
            E::Continue(to) => to != label && !inner.contains(&to),
            E::Return(_) | E::Try(..) | E::Panic(_) | E::Never(_) => true,
            E::Call(..) => ty(tree, y) == ftl_types::ty::NEVER,
            _ => false,
        }
    });
    if leaves {
        return;
    }
    let name = cx.low.c.show(t);
    let help = format!("help: for loops over unbounded ranges will wrap around and may panic, consider adding an inclusive high bound: `={name}::MAX`");
    cx.emit(&UNBOUNDED, tree.spans[k as usize], "for loop on unbounded range", vec![(NOWHERE, help)]);
}
