//! A `match` that says by hand what a `let`, a method or an `if` says.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id as Node;
use ftl_types::tree::{By, E, Id, P, Pid, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, Written, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static BOOL: Lint = lint("clippy::match_bool", Group::Pedantic);
static WILD_ERR: Lint = lint("clippy::match_wild_err_arm", Group::Pedantic);
static AS_REF: Lint = lint("clippy::match_as_ref", Group::Complexity);
static CASE: Lint = lint("clippy::match_str_case_mismatch", Group::Correctness);
static DESTRUCTURE: Lint = lint("clippy::infallible_destructuring_match", Group::Style);
static SINGLE_BINDING: Lint = lint("clippy::match_single_binding", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&BOOL, &WILD_ERR, &AS_REF, &CASE, &DESTRUCTURE, &SINGLE_BINDING], pass: Pass::Body(matches) }];

fn matches(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        let Some(m) = expr::written_match(cx, tree, k) else { continue };
        if !written(cx, tree, k) {
            continue;
        }
        let E::Match(scrutinee, ref arms) = tree.exprs[k as usize].e else { continue };
        let arms = arms.to_vec();
        boolean(cx, tree, k, scrutinee, &arms);
        wild_error(cx, tree, scrutinee, &arms, &m);
        as_ref(cx, tree, k, &arms, &m);
        case_mismatch(cx, tree, scrutinee, &arms);
        if arms.len() == 1 && arms[0].1.is_none() {
            single_binding(cx, tree, &walk, k, scrutinee, arms[0].0, arms[0].2, &m);
        }
    }
}

fn boolean(cx: &mut Cx, tree: &Tree, k: Id, scrutinee: Id, arms: &[(Pid, Option<Id>, Id)]) {
    if arms.len() != 2 || cx.low.c.show(ty(tree, scrutinee)) != "bool" || arms.iter().any(|a| matches!(tree.pats[a.0 as usize].p, P::Bind(..))) {
        return;
    }
    let help = "help: consider using an `if`/`else` expression".to_string();
    cx.emit(&BOOL, expr::at(tree, k), "`match` on a boolean expression", vec![(NOWHERE, help)]);
}

/// Whether the pattern is the variant of `Option` or `Result` with this name, and its fields.
fn variant<'t>(cx: &Cx, tree: &'t Tree, p: Pid, name: &str) -> Option<&'t [(u32, Pid)]> {
    let P::Adt(d, ref fields) = tree.pats[expr::without_deref(tree, p) as usize].p else { return None };
    (cx.name(d) == name && cx.crate_of(d) == "core").then_some(&fields[..])
}

fn wild_error(cx: &mut Cx, tree: &Tree, scrutinee: Id, arms: &[(Pid, Option<Id>, Id)], m: &Written) {
    if expr::in_const(cx) || !matches!(cx.adt(cx.peel(ty(tree, scrutinee))), Some(("Result", "core"))) {
        return;
    }
    for (i, &(pattern, _, body)) in arms.iter().enumerate() {
        let Some(fields) = variant(cx, tree, pattern, "Err") else { continue };
        let name = fields.iter().find_map(|f| match tree.pats[f.1 as usize].p {
            P::Wild => Some("_".to_string()),
            P::Bind(local, _, None) => {
                let (a, n) = tree.pat_spans[f.1 as usize];
                let name = syntax::snippet(cx.low.c.r.s, a, n);
                (name.starts_with('_') && !expr::uses(cx, tree, body, local)).then(|| name.to_string())
            }
            _ => None,
        });
        let Some(name) = name else { continue };
        // The body is a `panic!`, maybe in a block.
        let (a, _) = m.at;
        let written: String = syntax::snippet(cx.low.c.r.s, a, m.arms[i].2).trim_start_matches('{').trim_start().to_string();
        if written.starts_with("panic") {
            let note = "note: match each error separately or use the error output, or use `.expect(msg)` if the error case is unreachable".to_string();
            cx.emit(&WILD_ERR, (a, m.arms[i].0), format!("`Err({name})` matches all errors"), vec![(NOWHERE, note)]);
        }
    }
}

/// `Some(ref x) => Some(x), None => None`
fn as_ref(cx: &mut Cx, tree: &Tree, k: Id, arms: &[(Pid, Option<Id>, Id)], m: &Written) {
    if arms.len() != 2 || arms.iter().any(|a| a.1.is_some()) {
        return;
    }
    let (a, node) = m.at;
    let text = |cx: &Cx, x: Node| syntax::snippet(cx.low.c.r.s, a, x).chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let none = |cx: &Cx, i: usize| text(cx, m.arms[i].0) == "None" && text(cx, m.arms[i].2) == "None";
    let other = if none(cx, 0) {
        1
    } else if none(cx, 1) {
        0
    } else {
        return;
    };
    let pattern = text(cx, m.arms[other].0);
    let body = text(cx, m.arms[other].2);
    let body = body.trim_start_matches('{').trim_end_matches('}');
    let (method, name) = if let Some(name) = pattern.strip_prefix("Some(refmut").and_then(|p| p.strip_suffix(')')) {
        ("as_mut", name)
    } else if let Some(name) = pattern.strip_prefix("Some(ref").and_then(|p| p.strip_suffix(')')) {
        ("as_ref", name)
    } else {
        return;
    };
    if body != format!("Some({name})") || !matches!(cx.adt(ty(tree, k)), Some(("Option", "core"))) {
        return;
    }
    let help = format!("help: use `Option::{method}()` directly: `{}.{method}()`", syntax::snippet(cx.low.c.r.s, a, m.scrutinee));
    cx.emit(&AS_REF, (a, node), format!("manual implementation of `Option::{method}`"), vec![(NOWHERE, help)]);
}

/// A pattern that the change of case can never give.
fn case_mismatch(cx: &mut Cx, tree: &Tree, scrutinee: Id, arms: &[(Pid, Option<Id>, Id)]) {
    if !matches!(cx.kind(ty(tree, scrutinee)), Kind::Ref(_, t) if cx.low.c.show(t) == "str") {
        return;
    }
    let method = expr::subtree(cx, tree, scrutinee).into_iter().find_map(|x| {
        let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
        if args.len() != 1 {
            return None;
        }
        let d = cx.called(tree, f)?;
        let name = cx.name(d);
        (matches!(name, "to_lowercase" | "to_ascii_lowercase" | "to_uppercase" | "to_ascii_uppercase") && matches!(cx.crate_of(d), "core" | "alloc")).then_some(name)
    });
    let Some(method) = method else { return };
    let mut patterns: Vec<Pid> = arms.iter().rev().map(|a| a.0).collect();
    while let Some(p) = patterns.pop() {
        if let P::Or(ref l) = tree.pats[expr::without_deref(tree, p) as usize].p {
            patterns.extend(l.iter().rev());
            continue;
        }
        let (a, n) = tree.pat_spans[p as usize];
        let written = syntax::snippet(cx.low.c.r.s, a, n);
        let Some(literal) = written.strip_prefix('"').and_then(|w| w.strip_suffix('"')) else { continue };
        if literal.contains('\\') {
            continue;
        }
        let fits = match method {
            "to_lowercase" => literal.chars().all(|c| c.to_lowercase().next() == Some(c)),
            "to_ascii_lowercase" => !literal.chars().any(|c| c.is_ascii_uppercase()),
            "to_uppercase" => literal.chars().all(|c| c.to_uppercase().next() == Some(c)),
            _ => !literal.chars().any(|c| c.is_ascii_lowercase()),
        };
        if !fits {
            let fixed = match method {
                "to_lowercase" => literal.to_lowercase(),
                "to_ascii_lowercase" => literal.to_ascii_lowercase(),
                "to_uppercase" => literal.to_uppercase(),
                _ => literal.to_ascii_uppercase(),
            };
            let help = format!("help: consider changing the case of this arm to respect `{method}`: `\"{fixed}\"`");
            cx.emit(&CASE, (a, n), "this `match` arm has a differing case than its expression", vec![(NOWHERE, help)]);
            return;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn single_binding(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, k: Id, scrutinee: Id, pattern: Pid, body: Id, m: &Written) {
    if !expr::irrefutable(cx, tree, pattern) {
        // A variant that is the only one.
        let P::Adt(d, _) = tree.pats[expr::without_deref(tree, pattern) as usize].p else { return };
        if cx.def(d).kind != K::Variant || cx.low.variants(cx.def(d).parent).len() != 1 {
            return;
        }
    }
    let (a, node) = m.at;
    let kind = cx.ast(a).nodes[m.arms[0].0 as usize].kind;
    // What binds the value of the `match`.
    let mut x = k;
    let mut bound = false;
    while let Some(p) = walk.parent(x) {
        match tree.exprs[p as usize].e {
            E::Block(ref stmts, _) => {
                bound = stmts.iter().any(|s| matches!(*s, ftl_types::tree::Stmt::Let(_, Some(v), _) if v == x));
                break;
            }
            E::Coerce(_) => x = p,
            _ => break,
        }
    }
    let inner = {
        let mut p = tree.pats[expr::without_deref(tree, pattern) as usize].p.clone();
        if let P::Adt(_, ref fields) = p
            && fields.len() == 1
        {
            p = tree.pats[fields[0].1 as usize].p.clone();
        }
        p
    };
    let mut value = body;
    while let E::Block(ref stmts, Some(end)) = tree.exprs[value as usize].e {
        if !stmts.is_empty() {
            break;
        }
        value = end;
    }
    let returns_binding = matches!(inner, P::Bind(l, By::Value, None) if matches!(tree.exprs[expr::unadjusted(tree, value) as usize].e, E::Local(v) if v == l));
    // `let x = match e { W(y) => y };`
    if bound && kind == K::CallPat && returns_binding {
        let help = "help: consider using `let`".to_string();
        let text = "you seem to be trying to use `match` to destructure a single infallible pattern";
        cx.emit(&DESTRUCTURE, (a, node), text, vec![(NOWHERE, help)]);
        return;
    }
    let text = match kind {
        K::Bind | K::Tuple | K::TuplePat | K::StructPat => {
            if !bound && returns_binding && matches!(kind, K::Bind) {
                "this match could be replaced by its body itself"
            } else {
                "this match could be written as a `let` statement"
            }
        }
        K::Wild => {
            let effects = expr::subtree(cx, tree, scrutinee).into_iter().any(|x| matches!(tree.exprs[x as usize].e, E::Call(..) | E::CallTrait(..) | E::Assign(..)));
            if effects { "this match could be replaced by its scrutinee and body" } else { "this match could be replaced by its body itself" }
        }
        _ => return,
    };
    cx.emit(&SINGLE_BINDING, (a, node), text, vec![]);
}

