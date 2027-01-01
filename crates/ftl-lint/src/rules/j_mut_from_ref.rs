//! `mut_from_ref`: a `&mut` that comes out of shared references only, by `unsafe`.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::LIFETIME;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static MUT_FROM_REF: Lint = lint("clippy::mut_from_ref", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&MUT_FROM_REF], pass: Pass::Item(check) }];

fn check(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    // The signature of a method of a trait impl is that of the trait.
    if cx.def(def.parent).kind == K::Impl && cx.low.c.implementation(def.parent).of.is_some() {
        return;
    }
    let a = def.ast;
    let t = &cx.ast(a).tokens;
    let len = t.kind.len();
    let word = |k: usize| cx.text_or(a, k as u32);
    let from = cx.ast(a).nodes[def.node as usize].tok as usize;
    let Some(name) = (from.saturating_sub(4)..len.min(from + 8)).find(|&k| word(k) == "fn") else { return };
    // The parameters are the first parentheses outside of the generics.
    let mut open = name + 2;
    let mut depth = 0i32;
    while open < len && (depth > 0 || t.kind[open] != b'(') {
        match t.kind[open] {
            b'<' => depth += 1,
            b'>' if t.kind[open - 1] != b'-' => depth -= 1,
            _ => {}
        }
        open += 1;
    }
    if open >= len {
        return;
    }
    let close = t.data[open] as usize;
    // The body, or the `;` without one.
    let mut end = close + 1;
    while end < len && !matches!(t.kind[end], b'{' | b';') && word(end) != "where" {
        end += 1;
    }
    let mut body = end;
    while body < len && !matches!(t.kind[body], b'{' | b';') {
        body += 1;
    }
    if body >= len {
        return;
    }
    // A reference at `k`: its lifetime, whether it is `mut`, and the token after that.
    let reference = |k: usize| {
        let mut x = k + 1;
        let life = (t.kind[x] == LIFETIME).then(|| {
            x += 1;
            cx.text(a, x as u32 - 1)
        });
        (life.filter(|l| !l.ends_with('_')), word(x) == "mut", x)
    };
    let inputs: Vec<_> = (open + 1..close)
        .filter(|&k| t.kind[k] == b'&')
        .map(|k| {
            let (life, mutable, x) = reference(k);
            let of_self = word(x + usize::from(mutable)) == "self";
            (life, mutable, of_self)
        })
        .collect();
    let unsafe_fn = (name.saturating_sub(3)..name).any(|k| word(k) == "unsafe");
    let has_unsafe = t.kind[body] == b';' || unsafe_fn || (body..t.data[body] as usize).any(|k| word(k) == "unsafe");
    if !has_unsafe {
        return;
    }
    let mut found = vec![];
    for k in close + 1..end {
        if t.kind[k] != b'&' {
            continue;
        }
        let (life, mutable, _) = reference(k);
        if !mutable {
            continue;
        }
        let only_shared = match life {
            Some(l) => {
                // A lifetime that a type takes, as in `Foo<'a>`, may carry a `&mut`.
                let carried = (open + 1..close).any(|x| t.kind[x] == LIFETIME && t.kind[x - 1] != b'&' && cx.text(a, x as u32) == l);
                let from: Vec<_> = inputs.iter().filter(|i| i.0 == Some(l)).collect();
                !carried && !from.is_empty() && from.iter().all(|i| !i.1)
            }
            // Elided: that of `&self`, or else of the only reference.
            None => match inputs.iter().find(|i| i.2) {
                Some(this) => !this.1,
                None => inputs.len() == 1 && !inputs[0].1,
            },
        };
        if only_shared {
            found.push(k as u32);
        }
    }
    for k in found {
        let at = (u32::MAX, cx.low.c.r.s.token_at(a, k));
        cx.emit_shown(&MUT_FROM_REF, (a, def.node), at, "mutable borrow from immutable input(s)", vec![(NOWHERE, "note: immutable borrow here".into())]);
    }
}
