//! `large_enum_variant`: a variant much larger than all others.

use ftl_syntax::Kind as K;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static LARGE_ENUM_VARIANT: Lint = lint("clippy::large_enum_variant", Group::Perf);

pub static RULES: &[Rule] = &[Rule { lints: &[&LARGE_ENUM_VARIANT], pass: Pass::Item(large_enum_variant) }];

fn large_enum_variant(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Enum || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    // Layouts are only known without parameters that are types or values.
    let generics = cx.parts(cx.d)[1];
    let ast = cx.ast(def.ast);
    if generics != 0 {
        let params = ast.nodes[generics as usize].a;
        if params != 0 && ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind != K::LifetimeParam) {
            return;
        }
    }
    let mut sizes: Vec<(u64, String)> = vec![];
    for v in cx.defs().collect::<Vec<_>>() {
        if cx.def(v).parent != cx.d || cx.def(v).kind != K::Variant {
            continue;
        }
        let fields = cx.low.c.fields(v);
        let size = fields.iter().map(|f| cx.low.layout(f.ty).size).sum();
        sizes.push((size, cx.name(v).to_string()));
    }
    if sizes.len() < 2 {
        return;
    }
    sizes.sort_by_key(|s| std::cmp::Reverse(s.0));
    if sizes[0].0 - sizes[1].0 <= cx.settings.enum_variant_size {
        return;
    }
    let notes = vec![
        (NOWHERE, format!("note: the largest variant `{}` contains at least {} bytes", sizes[0].1, sizes[0].0)),
        (NOWHERE, format!("note: the second-largest variant contains at least {} bytes", sizes[1].0)),
        (NOWHERE, "help: consider boxing the large fields or introducing indirection in some other way to reduce the total size of the enum".into()),
    ];
    let tok = syntax::first_token(ast, def.node).min(ast.nodes[def.node as usize].tok);
    let tok = if tok > 0 && cx.text_or(def.ast, tok - 1) == "enum" { tok - 1 } else { tok };
    cx.emit_at(&LARGE_ENUM_VARIANT, (def.ast, def.node), tok, "large size difference between variants", notes);
}
