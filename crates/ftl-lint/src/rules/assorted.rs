//! Assertions without a message, `pub use`, byte orders and unions without a layout.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::IDENT;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, exprs, lint, macros};

static NO_MESSAGE: Lint = lint("clippy::missing_assert_message", Group::Restriction);
static PUB_USE: Lint = lint("clippy::pub_use", Group::Restriction);
static HOST: Lint = lint("clippy::host_endian_bytes", Group::Restriction);
static BIG: Lint = lint("clippy::big_endian_bytes", Group::Restriction);
static LITTLE: Lint = lint("clippy::little_endian_bytes", Group::Restriction);
static UNION: Lint = lint("clippy::default_union_representation", Group::Restriction);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&NO_MESSAGE], pass: Pass::Body(assertions) },
    Rule { lints: &[&HOST, &BIG, &LITTLE], pass: Pass::Body(bytes) },
    Rule { lints: &[&PUB_USE, &UNION], pass: Pass::Item(items) },
];

fn assertions(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) || cx.in_test() {
        return;
    }
    for call in macros::calls(cx, tree) {
        let given = if call.std("assert") || call.std("debug_assert") {
            1
        } else if ["assert_eq", "assert_ne", "debug_assert_eq", "debug_assert_ne"].iter().any(|n| call.std(n)) {
            2
        } else {
            continue;
        };
        if macros::arguments(cx, &call).len() == given && !cx.in_test_at(call.at.0, call.at.1) {
            let help = vec![(NOWHERE, "help: consider describing why the failing assert is problematic".to_string())];
            cx.emit(&NO_MESSAGE, call.at, "assert without any message", help);
        }
    }
}

fn bytes(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if !matches!(x.e, E::Fn) || !cx.by_user(at) {
            continue;
        }
        let Kind::FnDef(d, _) = cx.kind(x.ty) else { continue };
        if cx.crate_of(d) != "core" {
            continue;
        }
        let name = cx.name(d);
        let l = match name {
            "to_ne_bytes" | "from_ne_bytes" => &HOST,
            "to_be_bytes" | "from_be_bytes" => &BIG,
            "to_le_bytes" | "from_le_bytes" => &LITTLE,
            _ => continue,
        };
        // At the name of the method.
        let ast = cx.ast(at.0);
        let n = ast.nodes[at.1 as usize];
        let tok = match n.kind {
            K::Method => n.tok,
            K::Path => ast.list(n.a).last().map_or(n.tok, |&s| ast.nodes[s as usize].tok),
            _ => continue,
        };
        let shown = (u32::MAX, cx.low.c.r.s.token_at(at.0, tok));
        cx.emit_shown(l, at, shown, format!("use of `{name}`"), vec![]);
    }
}

fn items(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind == K::Union && def.node != 0 && !cx.from_macro(def.ast) {
        let ast = cx.ast(def.ast);
        let body = cx.parts(cx.d)[2];
        let sized = ast
            .list(ast.nodes[body as usize].a)
            .iter()
            .filter(|&&f| {
                let text = crate::syntax::snippet(cx.low.c.r.s, def.ast, ast.nodes[f as usize].b);
                text != "()" && !text.contains("PhantomData") && !text.ends_with("; 0]")
            })
            .count();
        let mut c_like = false;
        if def.attrs != 0 {
            cx.low.c.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
                c_like |= ast.tokens.kind[k] == IDENT && cx.text(def.ast, k as u32) == "repr" && cx.text_or(def.ast, k as u32 + 2) == "C";
            });
        }
        if sized >= 2 && !c_like {
            let tok = ast.nodes[def.node as usize].tok;
            let v = crate::exports::Exports::visibility(cx, cx.d);
            let start = if v != 0 { (def.ast, v) } else { (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok - 1)) };
            cx.emit_shown(&UNION, (def.ast, def.node), start, "this union has the default representation", vec![]);
        }
    }
    for (a, x) in exprs::own_nodes(cx) {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        if n.kind != K::Use {
            continue;
        }
        let v = ast.list(n.a)[0];
        // `pub`, and not `pub(crate)`.
        if v != 0 && ast.nodes[v as usize].a == 0 {
            let help = vec![(NOWHERE, "help: move the exported item to a public module instead".to_string())];
            cx.emit(&PUB_USE, (a, v), "using `pub use`", help);
        }
    }
}
