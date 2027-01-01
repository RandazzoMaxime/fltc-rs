//! Calls of `transmute` that are wrong, useless, or that something plainer says.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static USELESS: Lint = lint("clippy::useless_transmute", Group::Complexity);
static WRONG: Lint = lint("clippy::wrong_transmute", Group::Correctness);
static CROSSPOINTER: Lint = lint("clippy::crosspointer_transmute", Group::Suspicious);
static PTR_TO_REF: Lint = lint("clippy::transmute_ptr_to_ref", Group::Complexity);
static TO_BOOL: Lint = lint("clippy::transmute_int_to_bool", Group::Complexity);
static NULL: Lint = lint("clippy::transmuting_null", Group::Correctness);
static NULL_FN: Lint = lint("clippy::transmute_null_to_fn", Group::Correctness);
static COLLECTION: Lint = lint("clippy::unsound_collection_transmute", Group::Correctness);
static ANNOTATIONS: Lint = lint("clippy::missing_transmute_annotations", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&USELESS, &WRONG, &CROSSPOINTER, &PTR_TO_REF, &TO_BOOL, &NULL, &NULL_FN, &COLLECTION, &ANNOTATIONS],
    pass: Pass::Body(transmutes),
}];

fn transmutes(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        let E::Call(f, ref args) = tree.exprs[k as usize].e else { continue };
        let &[argument] = &args[..] else { continue };
        let Some(d) = cx.called(tree, f) else { continue };
        if cx.name(d) != "transmute" || cx.crate_of(d) != "core" || !written(cx, tree, k) || !written(cx, tree, f) {
            continue;
        }
        let (from, to) = (ty(tree, argument), ty(tree, k));
        if matches!(cx.kind(from), Kind::Error) || matches!(cx.kind(to), Kind::Error) {
            continue;
        }
        let at = expr::at(tree, k);
        if useless(cx, at, from, to) {
            continue;
        }
        kinds(cx, at, from, to);
        null(cx, tree, at, expr::unadjusted(tree, argument), to);
        annotations(cx, tree, &walk, k, f);
    }
}

fn useless(cx: &mut Cx, at: (u32, u32), from: Ty, to: Ty) -> bool {
    let has_reference = |cx: &mut Cx, t: Ty| cx.low.c.show(t).contains('&');
    // Lifetimes are not kept: a type with arguments may hide two different ones.
    let plain = {
        let shown = cx.low.c.show(from);
        !shown.contains('<') && !shown.contains("dyn ") && !shown.contains('&')
    };
    if from == to && plain {
        let text = format!("transmute from a type (`{}`) to itself", cx.low.c.show(from));
        cx.emit(&USELESS, at, text, vec![]);
        return true;
    }
    match (cx.kind(from), cx.kind(to)) {
        (Kind::Ref(_, t), Kind::Ptr(..)) => {
            if !has_reference(cx, t) {
                cx.emit(&USELESS, at, "transmute from a reference to a pointer", vec![]);
            }
            true
        }
        // The compiler says it.
        (Kind::Prim(_), Kind::Ptr(..)) => expr::is_integer(cx, from),
        _ => false,
    }
}

fn kinds(cx: &mut Cx, at: (u32, u32), from: Ty, to: Ty) {
    let (f, t) = (cx.low.c.show(from), cx.low.c.show(to));
    let pointer = matches!(cx.kind(to), Kind::Ref(..) | Kind::Ptr(..));
    if (expr::is_float(cx, from) || f == "char") && pointer {
        cx.emit(&WRONG, at, format!("transmute from a `{f}` to a pointer"), vec![]);
    }
    if let Kind::Ptr(_, pointee) = cx.kind(from)
        && pointee == to
    {
        cx.emit(&CROSSPOINTER, at, format!("transmute from a type (`{f}`) to the type that it points to (`{t}`)"), vec![]);
    } else if let Kind::Ptr(_, pointee) = cx.kind(to)
        && pointee == from
    {
        cx.emit(&CROSSPOINTER, at, format!("transmute from a type (`{f}`) to a pointer to that type (`{t}`)"), vec![]);
    }
    if matches!(cx.kind(from), Kind::Ptr(..))
        && let Kind::Ref(..) = cx.kind(to)
    {
        cx.emit(&PTR_TO_REF, at, format!("transmute from a pointer type (`{f}`) to a reference type (`{t}`)"), vec![]);
    }
    if matches!(f.as_str(), "i8" | "u8") && t == "bool" {
        cx.emit(&TO_BOOL, at, format!("transmute from a `{f}` to a `bool`"), vec![]);
    }
    if let (Kind::Adt(a, x), Kind::Adt(b, y)) = (cx.kind(from), cx.kind(to))
        && a == b
        && matches!(cx.name(a), "BTreeMap" | "BTreeSet" | "BinaryHeap" | "HashMap" | "HashSet" | "Vec" | "VecDeque")
        && matches!(cx.crate_of(a), "std" | "alloc")
    {
        let (x, y) = (cx.low.c.t.get(x).to_vec(), cx.low.c.t.get(y).to_vec());
        let differs = x.iter().zip(&y).any(|(&p, &q)| {
            let plain = |cx: &mut Cx, t: Ty| match cx.kind(t) {
                Kind::Prim(_) => true,
                Kind::Array(e, _) => matches!(cx.kind(e), Kind::Prim(_)),
                _ => false,
            };
            if !plain(cx, p) || !plain(cx, q) {
                return false;
            }
            let (l, r) = (cx.low.layout(p), cx.low.layout(q));
            l.size != r.size || l.align != r.align
        });
        if differs {
            cx.emit(&COLLECTION, at, format!("transmute from `{f}` to `{t}` with mismatched layout is unsound"), vec![]);
        }
    }
}

/// Whether the value is a null pointer.
fn is_null(cx: &mut Cx, tree: &Tree, x: Id, depth: u32) -> bool {
    if depth > 4 {
        return false;
    }
    match tree.exprs[x as usize].e {
        E::Cast(y) => expr::int(cx, tree, y) == Some(0) || is_null(cx, tree, y, depth + 1),
        E::Block(ref stmts, Some(end)) if stmts.is_empty() => is_null(cx, tree, end, depth + 1),
        E::Call(f, ref args) => {
            let args = args.to_vec();
            cx.called(tree, f).is_some_and(|d| {
                cx.crate_of(d) == "core"
                    && match (cx.name(d), &args[..]) {
                        ("null" | "null_mut", []) => true,
                        ("without_provenance" | "without_provenance_mut", &[a]) => expr::int(cx, tree, a) == Some(0),
                        _ => false,
                    }
            })
        }
        _ => false,
    }
}

fn null(cx: &mut Cx, tree: &Tree, at: (u32, u32), argument: Id, to: Ty) {
    if !is_null(cx, tree, argument, 0) {
        return;
    }
    match cx.kind(to) {
        Kind::Ref(..) => cx.emit(&NULL, at, "transmuting a known null pointer into a reference", vec![]),
        Kind::FnPtr(..) => {
            let help = "help: try wrapping your function pointer type in `Option<T>` instead, and using `None` as a null pointer value".to_string();
            cx.emit(&NULL_FN, at, "transmuting a known null pointer into a function pointer", vec![(NOWHERE, help)]);
        }
        _ => {}
    }
}

fn annotations(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, k: Id, f: Id) {
    let (a, node) = expr::at(tree, f);
    let written = syntax::snippet(cx.low.c.r.s, a, node);
    // Both types written.
    if let Some((_, rest)) = written.split_once("::<") {
        let arguments = rest.trim_end_matches('>');
        if !arguments.split(',').any(|x| x.trim() == "_") {
            return;
        }
    }
    // The `let` that it is the value of has a type, or it is all of the body.
    let mut x = k;
    while let Some(p) = walk.parent(x) {
        match tree.exprs[p as usize].e {
            E::Block(ref stmts, end) => {
                let bound = stmts.iter().find_map(|s| match *s {
                    ftl_types::tree::Stmt::Let(pattern, Some(v), _) if v == x => Some(pattern),
                    _ => None,
                });
                if let Some(pattern) = bound {
                    let (a, n) = tree.pat_spans[pattern as usize];
                    let ast = cx.ast(a);
                    let typed = (0..ast.nodes.len()).any(|l| {
                        ast.nodes[l].kind == K::Let && {
                            let parts = ast.list(ast.nodes[l].a);
                            parts[0] == n && parts[1] != 0 && ast.nodes[parts[1] as usize].kind != K::Wild
                        }
                    });
                    if typed {
                        return;
                    }
                    break;
                }
                if end != Some(x) {
                    break;
                }
            }
            E::Coerce(_) => {}
            _ => break,
        }
        x = p;
    }
    let mut outer = tree.root;
    while let E::Block(ref stmts, Some(end)) = tree.exprs[outer as usize].e {
        if !stmts.is_empty() {
            break;
        }
        outer = end;
    }
    if outer == k {
        return;
    }
    let (from, to) = match tree.exprs[k as usize].e {
        E::Call(_, ref args) => (ty(tree, args[0]), ty(tree, k)),
        _ => return,
    };
    let help = format!("help: consider adding missing annotations: `transmute::<{}, {}>`", cx.low.c.show(from), cx.low.c.show(to));
    cx.emit(&ANNOTATIONS, (a, node), "transmute used without annotations", vec![(NOWHERE, help)]);
}
