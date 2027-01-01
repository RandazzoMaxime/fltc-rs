//! What the signature of a function says of its result.

use ftl_syntax::Kind as K;
use ftl_types::ty::{Kind, Ty};

use crate::cx::Fact;
use crate::exports::Exports;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static UNIT_ERR: Lint = lint("clippy::result_unit_err", Group::Style);
static LARGE_ERR: Lint = lint("clippy::result_large_err", Group::Perf);
static MUST_USE_UNIT: Lint = lint("clippy::must_use_unit", Group::Style);
static DOUBLE: Lint = lint("clippy::double_must_use", Group::Style);
static UNDERSCORE: Lint = lint("clippy::duplicate_underscore_argument", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&UNIT_ERR, &LARGE_ERR, &MUST_USE_UNIT, &DOUBLE], pass: Pass::Finish(results) },
    Rule { lints: &[&UNDERSCORE], pass: Pass::Item(underscores) },
];

fn underscores(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let params = cx.parts(cx.d)[2];
    if params == 0 {
        return;
    }
    let ast = cx.ast(def.ast);
    let mut seen: Vec<(&str, u32)> = vec![];
    for &p in ast.list(params) {
        let n = ast.nodes[p as usize];
        if n.kind != K::Param || n.a == 0 {
            continue;
        }
        let pattern = ast.nodes[n.a as usize];
        if pattern.kind != K::Bind || pattern.a != 0 {
            continue;
        }
        let name = cx.text(def.ast, pattern.tok);
        match name.strip_prefix('_') {
            Some(rest) => {
                if let Some(&(_, other)) = seen.iter().find(|s| s.0 == rest) {
                    let text = format!(
                        "`{rest}` already exists, having another argument having almost the same name makes code comprehension and documentation more difficult"
                    );
                    cx.emit(&UNDERSCORE, (def.ast, other), text, vec![]);
                }
            }
            None => seen.push((name, n.a)),
        }
    }
}

fn results(cx: &mut Cx, facts: &[Fact]) {
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    for d in defs {
        let def = cx.def(d);
        if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
            continue;
        }
        let parent = cx.def(def.parent);
        let trait_impl = parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
        let parts = cx.parts(d);
        let output = parts[3];
        if let Some(reason) = cx.low.attribute(d, "must_use") {
            must_use(cx, d, output, reason.is_empty());
        }
        if trait_impl || output == 0 {
            continue;
        }
        let asynchronous = {
            let tok = cx.ast(def.ast).nodes[def.node as usize].tok;
            (tok.saturating_sub(4)..tok + 3).any(|k| cx.text_or(def.ast, k) == "async")
        };
        if asynchronous {
            continue;
        }
        let ret = cx.low.c.sig(d).ret;
        let Kind::Adt(result, args) = cx.kind(ret) else { continue };
        if cx.name(result) != "Result" || cx.crate_of(result) != "core" {
            continue;
        }
        let args = cx.low.c.t.get(args).to_vec();
        let Some(&error) = args.get(1) else { continue };
        if matches!(cx.kind(error), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty()) && exports.has(cx, d) && Exports::by_path(cx, d) {
            let help = "help: use a custom `Error` type instead".to_string();
            cx.emit_in(d, &UNIT_ERR, (def.ast, def.node), "this returns a `Result<_, ()>`", vec![(NOWHERE, help)]);
        }
        if let Some(size) = size(cx, error, 0)
            && size >= cx.settings.large_error
        {
            let name = cx.low.c.show(error);
            let help = format!("help: try reducing the size of `{name}`, for example by boxing large elements or replacing it with `Box<{name}>`");
            cx.emit_in(d, &LARGE_ERR, (def.ast, output), "the `Err`-variant returned from this function is very large", vec![(NOWHERE, help)]);
        }
    }
}

/// The least that a value of the type takes, when it has no parameter.
fn size(cx: &mut Cx, t: Ty, depth: u32) -> Option<u64> {
    if depth > 6 {
        return None;
    }
    match cx.kind(t) {
        Kind::Prim(_) | Kind::Array(..) | Kind::Tuple(_) if known(cx, t, depth) => Some(cx.low.layout(t).size),
        Kind::Adt(_, args) if cx.low.c.t.get(args).is_empty() && known(cx, t, depth) => Some(cx.low.layout(t).size),
        _ => None,
    }
}

/// Whether nothing in the type is left open, so that it has a layout.
fn known(cx: &mut Cx, t: Ty, depth: u32) -> bool {
    if depth > 6 {
        return false;
    }
    match cx.kind(t) {
        Kind::Prim(_) | Kind::Ref(..) | Kind::Ptr(..) | Kind::FnPtr(..) | Kind::Never => cx.low.c.is_sized(t),
        Kind::Array(e, _) => known(cx, e, depth + 1),
        Kind::Tuple(l) => {
            let l = cx.low.c.t.get(l).to_vec();
            l.into_iter().all(|t| known(cx, t, depth + 1))
        }
        Kind::Adt(d, args) => {
            let kind = cx.def(d).kind;
            if !cx.low.c.t.get(args).is_empty() {
                return matches!(cx.name(d), "Vec" | "Box");
            }
            let fields = match kind {
                K::Enum => cx.low.variants(d).into_iter().flat_map(|v| cx.low.field_types(v, args)).collect::<Vec<_>>(),
                K::Struct | K::Union => cx.low.field_types(d, args),
                _ => return false,
            };
            fields.into_iter().all(|t| known(cx, t, depth + 1))
        }
        _ => false,
    }
}

fn must_be_used(cx: &mut Cx, t: Ty, depth: u32) -> bool {
    if depth > 4 {
        return false;
    }
    match cx.kind(t) {
        Kind::Array(e, _) => must_be_used(cx, e, depth + 1),
        Kind::Tuple(l) => {
            let l = cx.low.c.t.get(l).to_vec();
            l.into_iter().any(|t| must_be_used(cx, t, depth + 1))
        }
        Kind::Adt(d, args) if cx.name(d) == "Result" && cx.crate_of(d) == "core" => {
            // One that cannot fail is only as much to be used as its value.
            let args = cx.low.c.t.get(args).to_vec();
            let never = args.get(1).is_some_and(|&e| cx.kind(e) == Kind::Never || matches!(cx.kind(e), Kind::Adt(x, _) if cx.name(x) == "Infallible"));
            !never || args.first().is_some_and(|&t| must_be_used(cx, t, depth + 1))
        }
        Kind::Adt(d, _) => cx.name(d) != "ControlFlow" && cx.low.attribute(d, "must_use").is_some(),
        _ => false,
    }
}

fn must_use(cx: &mut Cx, d: u32, output: u32, without_reason: bool) {
    let def = cx.def(d);
    let unit = output == 0 || {
        let n = cx.ast(def.ast).nodes[output as usize];
        n.kind == K::TupleType && (n.a == 0 || cx.ast(def.ast).list(n.a).is_empty())
    };
    let at = (def.ast, def.node);
    if unit {
        cx.emit_in(d, &MUST_USE_UNIT, at, "this unit-returning function has a `#[must_use]` attribute", vec![(NOWHERE, "help: remove the attribute".into())]);
        return;
    }
    if !without_reason {
        return;
    }
    let ret = cx.low.c.sig(d).ret;
    if must_be_used(cx, ret, 0) {
        let text = "this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`";
        let note = "note: alternatively, you may add an explicit reason to the `must_use` attribute".to_string();
        cx.emit_in(d, &DOUBLE, at, text, vec![(NOWHERE, "help: remove the attribute".into()), (NOWHERE, note)]);
    }
}
