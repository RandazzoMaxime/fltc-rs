//! Lints that the code asks for and that we do not have, which is said at the end of a run, and what it expects.

use ftl_syntax::Kind as K;

use crate::{Cx, Level, Pass, Rule, around, levels};

pub static RULES: &[Rule] = &[Rule { lints: &[], pass: Pass::Item(requested) }];

/// Those that stand for many, of which we have some.
const GROUPS: [&str; 10] =
    ["warnings", "unused", "clippy::all", "clippy::style", "clippy::complexity", "clippy::perf", "clippy::correctness", "clippy::suspicious", "clippy::pedantic", "clippy::nursery"];

fn requested(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let mut lists: Vec<(u32, u32)> = around(cx, def.ast, def.node).into_iter().map(|l| (def.ast, l)).collect();
    let file = if def.kind == K::File {
        Some(def.ast)
    } else if def.kind == K::Mod {
        cx.low.c.r.s.inside.get(&(def.ast, def.node)).copied()
    } else {
        None
    };
    if let Some(a) = file {
        let n = cx.ast(a).nodes[cx.ast(a).root as usize];
        if n.kind == K::With {
            lists.push((a, n.a));
        }
    }
    let krate = cx.krate();
    for (a, list) in lists {
        for (tok, set) in levels::attributes(cx.low, krate, a, list) {
            // Only of a lint that we have is it known whether it is fulfilled.
            // Nor of one of clippy in a crate that clippy does not look at.
            if set.expect && crate::known(&set.name).is_some_and(|l| !cx.settings.rustc_only || l.group == crate::Group::Rustc) {
                cx.fact(format!("expect {a} {tok}"));
            }
            if set.level >= Level::Warn && !set.expect && crate::known(&set.name).is_none() && !GROUPS.contains(&set.name.as_str()) {
                cx.fact(format!("missing {}", set.name));
            }
        }
    }
}
