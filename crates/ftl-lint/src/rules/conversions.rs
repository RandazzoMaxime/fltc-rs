//! Conversions of a type into itself.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint, parents};

static USELESS_CONVERSION: Lint = lint("clippy::useless_conversion", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&USELESS_CONVERSION], pass: Pass::Body(useless_conversion) }];

/// `into_iter` that a `&mut self` method after it relies on: of a local without `mut`, or with a closure.
fn needed(tree: &Tree, k: usize) -> bool {
    let E::Call(_, ref args) = tree.exprs[k].e else { return false };
    let local = matches!(tree.exprs[args[0] as usize].e, E::Local(_));
    let up = parents(tree);
    let p = up[k];
    if p == u32::MAX || !matches!(tree.exprs[p as usize].e, E::Ref(true, _)) {
        return false;
    }
    let call = up[p as usize];
    local || call != u32::MAX && matches!(&tree.exprs[call as usize].e, E::Call(_, l) if l.len() > 1)
}

fn useless_conversion(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if cx.macro_written(at) {
            continue;
        }
        let kind = cx.ast(at.0).nodes[at.1 as usize].kind;
        // What is converted: the value of a call, or the parameter of a function that is passed on.
        let (d, from, to) = match &x.e {
            E::Call(f, args) if args.len() == 1 && matches!(kind, K::Method | K::Call) => {
                let Some(d) = cx.called(tree, *f) else { continue };
                // The receiver as written, before what a method call adds to it.
                let from = if kind == K::Method { crate::expr::unadjusted(tree, args[0]) } else { args[0] };
                (d, tree.exprs[from as usize].ty, x.ty)
            }
            E::Fn if kind == K::Path => {
                let Kind::FnDef(d, args) = cx.kind(x.ty) else { continue };
                let args = cx.low.c.t.get(args).to_vec();
                // Those that are called are seen as calls.
                let parent = tree.exprs.iter().any(|y| matches!(y.e, E::Call(f, _) if f as usize == k));
                let &[a, b] = &args[..] else { continue };
                if parent {
                    continue;
                }
                (d, a, b)
            }
            _ => continue,
        };
        let Some(MethodOf::Trait(of, "core")) = cx.method_of(d) else { continue };
        let name = cx.name(d);
        let is = matches!((of, name), ("Into", "into") | ("From", "from") | ("TryInto", "try_into") | ("TryFrom", "try_from") | ("IntoIterator", "into_iter"));
        if !is {
            continue;
        }
        let same = match name {
            // The result is `Result<T, _>`.
            "try_into" | "try_from" => match cx.kind(to) {
                Kind::Adt(_, args) => cx.low.c.t.get(args).first() == Some(&from),
                _ => false,
            },
            "into_iter" => kind == K::Method && from == to,
            _ => from == to,
        };
        // What is copied is not changed by `into_iter` of the copy, and `a..b` may one day not be an iterator.
        if name == "into_iter" && kind == K::Method {
            let written = crate::syntax::snippet(cx.low.c.r.s, at.0, at.1);
            let range = cx.adt(to).is_some_and(|a| a.0.starts_with("Range"))
                && written.split(".into_iter").next().is_some_and(|recv| recv.contains(".."))
                && !tree.exprs.iter().any(|y| matches!(y.e, E::For(_, _, it, _, _) if crate::expr::unadjusted(tree, it) as usize == k));
            if range || crate::rules::mutil::is_copy(cx, to) {
                continue;
            }
        }
        // `Alias::from(x)` says what the alias is, which may be another type elsewhere.
        if kind == K::Call && matches!(name, "from" | "try_from") {
            let E::Call(f, _) = x.e else { continue };
            let path = crate::expr::snippet(cx, tree, f);
            let before = path.split("::<").next().unwrap_or("").rsplit("::").nth(1).unwrap_or("");
            if !matches!(before, "" | "From" | "TryFrom" | "Self") && !cx.low.c.show(from).contains(before) {
                continue;
            }
        }
        if same && !(name == "into_iter" && needed(tree, k)) {
            let text = format!("useless conversion to the same type: `{}`", cx.low.c.show(from));
            // `.map(f64::from)` is said of the whole call.
            let mapped = matches!(x.e, E::Fn)
                .then(|| tree.exprs.iter().position(|y| matches!(y.e, E::Call(_, ref a) if a.len() == 2 && a[1] as usize == k)))
                .flatten()
                .map(|p| tree.spans[p])
                .filter(|&(a, node)| matches!(cx.ast(a).nodes[node as usize].kind, K::Method));
            if let Some(call) = mapped {
                // From the dot on, which is what is to be removed.
                let tok = cx.ast(call.0).nodes[call.1 as usize].tok - 1;
                cx.emit_at(&USELESS_CONVERSION, call, tok, text, vec![]);
                continue;
            }
            // In a copy that a macro made, a node stands at its own token, which is not where it starts.
            if cx.from_macro(at.0) || kind == K::Path {
                let tok = first_token(cx, at);
                cx.emit_at(&USELESS_CONVERSION, at, tok, text, vec![]);
            } else {
                cx.emit(&USELESS_CONVERSION, at, text, vec![]);
            }
        }
    }
}

fn first_token(cx: &Cx, (a, mut x): (u32, u32)) -> u32 {
    let ast = cx.ast(a);
    loop {
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Method | K::Call | K::Field => x = n.a,
            K::Path if n.a != 0 => return ast.list(n.a).first().map_or(n.tok, |&s| ast.nodes[s as usize].tok),
            _ => return n.tok,
        }
    }
}
