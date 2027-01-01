//! More of `m_signatures`.


use ftl_syntax::Kind as K;
use ftl_types::ty::{Kind, Ty};

use crate::exports::Exports;
use crate::{Cx, Fact};
use crate::rules::m_signatures::*;

/// Whether the type has `this` in it, or may have it where that cannot be seen.
pub(super) fn mentions(cx: &mut Cx, t: Ty, this: Ty, in_trait: bool) -> bool {
    if t == this {
        return true;
    }
    match cx.kind(t) {
        Kind::Adt(d, l) => {
            let same = matches!(cx.kind(this), Kind::Adt(e, _) if e == d);
            same || cx.low.c.t.get(l).to_vec().into_iter().any(|u| mentions(cx, u, this, in_trait))
        }
        Kind::Ref(_, u) | Kind::Ptr(_, u) | Kind::Slice(u) | Kind::Array(u, _) => mentions(cx, u, this, in_trait),
        Kind::Tuple(l) => cx.low.c.t.get(l).to_vec().into_iter().any(|u| mentions(cx, u, this, in_trait)),
        k @ Kind::Opaque(..) => {
            let bounds = cx.low.c.alias_bounds(k);
            let lists = bounds.traits.iter().map(|t| t.1).chain(bounds.equal.iter().map(|e| e.1));
            let mut all: Vec<Ty> = lists.flat_map(|l| cx.low.c.t.get(l).to_vec()).collect();
            all.extend(bounds.equal.iter().map(|e| e.2));
            // The first argument of a bound is the hidden type itself.
            all.into_iter().filter(|&u| u != t).any(|u| mentions(cx, u, this, in_trait))
        }
        Kind::Dyn(..) | Kind::Error => true,
        Kind::Assoc(_, l) => in_trait || cx.low.c.t.get(l).to_vec().into_iter().any(|u| mentions(cx, u, this, in_trait)),
        _ => false,
    }
}

pub(super) fn exported(cx: &mut Cx, facts: &[Fact]) {
    if !facts.iter().any(|f| f.text.starts_with("trait-like ") || f.text.starts_with("self-like ")) {
        return;
    }
    let mut exports = Exports::new(cx, facts).as_library();
    for f in facts {
        let Some((what, rest)) = f.text.split_once(' ') else { continue };
        if what != "trait-like" && what != "self-like" {
            continue;
        }
        let Some((d, rest)) = rest.split_once(' ') else { continue };
        let Ok(d) = d.parse::<u32>() else { continue };
        let def = cx.def(d);
        if what == "trait-like" {
            if !exports.has(cx, d) {
                continue;
            }
            let name = cx.name(d);
            let msg = format!("method `{name}` can be confused for the standard trait method `{rest}::{name}`");
            let help = format!("help: consider implementing the trait `{rest}` or choosing a less ambiguous method name");
            cx.emit_in(d, &TRAIT, (def.ast, def.node), msg, vec![(crate::NOWHERE, help)]);
        } else {
            // What others use keeps its name (`avoid-breaking-exported-api`).
            if cx.settings.avoid_breaking_exported_api && cx.def(def.parent).kind != K::Trait && exports.has(cx, d) {
                continue;
            }
            let params = cx.parts(d)[2];
            let Some(&p) = cx.ast(def.ast).list(params).first() else { continue };
            let help = "help: consider choosing a less ambiguous name".to_string();
            // From the `&`, which is before the name that the node points to.
            let ast = cx.ast(def.ast);
            let mut tok = ast.nodes[p as usize].tok;
            while tok > 0 && matches!(ast.tokens.kind[tok as usize - 1], b'&' | ftl_syntax::lex::LIFETIME) || cx.text_or(def.ast, tok.saturating_sub(1)) == "mut" {
                tok -= 1;
            }
            let at = (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok));
            cx.emit_in(d, &SELF, at, rest.to_string(), vec![(crate::NOWHERE, help)]);
        }
    }
}

pub static RULES: &[crate::Rule] = &[];
