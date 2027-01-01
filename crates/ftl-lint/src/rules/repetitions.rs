//! Names that say again what is around them.

use ftl_syntax::Kind as K;

use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, NOWHERE, Pass, Rule, lint};

static MODULE: Lint = lint("clippy::module_name_repetitions", Group::Restriction);
static VARIANTS: Lint = lint("clippy::enum_variant_names", Group::Style);
static FIELDS: Lint = lint("clippy::struct_field_names", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&MODULE, &VARIANTS, &FIELDS], pass: Pass::Finish(repetitions) }];

/// The byte where the last hump that starts at `from` or behind it begins, going back from the end.
fn hump(s: &str, from: usize) -> usize {
    let mut chars = s.char_indices().rev();
    let mut last = s.len();
    match chars.next() {
        Some((_, c)) if c.is_lowercase() => {}
        _ => return last,
    }
    let mut down = true;
    for (at, c) in chars {
        if at < from {
            break;
        }
        if down {
            if c.is_uppercase() {
                down = false;
                last = at;
            } else if !c.is_lowercase() {
                return last;
            }
        } else if c.is_lowercase() {
            down = true;
        } else if c.is_uppercase() {
            last = at;
        } else {
            return last;
        }
    }
    last
}

/// The words of a name in camel case.
fn words(s: &str) -> Vec<&str> {
    let mut at = vec![];
    let mut next = hump(s, 0);
    while next < s.len() {
        at.push(next);
        next = hump(s, next + 1);
    }
    at.push(next);
    if at[0] != 0 {
        at.insert(0, 0);
    }
    at.windows(2).map(|w| &s[w[0]..w[1]]).collect()
}

fn camel(s: &str) -> String {
    if s.contains(char::is_uppercase) {
        return s.to_string();
    }
    s.split('_').flat_map(|w| w.chars().next().map(|c| c.to_uppercase().chain(w.chars().skip(1)).collect::<String>())).collect()
}

fn snake(s: &str) -> String {
    let mut out = String::new();
    for (k, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if k != 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// What all of the lists start with and end with.
fn affixes<'a>(all: &[Vec<&'a str>]) -> (Vec<&'a str>, Vec<&'a str>) {
    let Some(first) = all.first() else { return (vec![], vec![]) };
    let (mut pre, mut post) = (first.clone(), first.iter().rev().copied().collect::<Vec<_>>());
    for words in all {
        pre.truncate(pre.iter().zip(words).take_while(|(a, b)| a == b).count());
        post.truncate(post.iter().zip(words.iter().rev()).take_while(|(a, b)| a == b).count());
    }
    post.reverse();
    (pre, post)
}

/// Where the item starts: at `pub` or at the word before its name.
fn start(cx: &Cx, d: u32) -> (u32, u32) {
    let def = cx.def(d);
    let v = Exports::visibility(cx, d);
    if v != 0 {
        return (def.ast, v);
    }
    let tok = cx.ast(def.ast).nodes[def.node as usize].tok;
    (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok - 1))
}

fn repetitions(cx: &mut Cx, facts: &[Fact]) {
    // `pub` in a program counts as exported here, as for clippy.
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        if d == root || def.node == 0 || cx.from_macro(def.ast) || cx.derived(def.ast) {
            continue;
        }
        // The level of a lint is the one around the item.
        cx.d = d;
        if matches!(def.kind, K::Mod | K::Enum | K::Struct | K::Const | K::Fn | K::Static | K::Trait | K::TypeAlias | K::Union) {
            module(cx, d, root);
        }
        match def.kind {
            K::Enum => variants(cx, d, &mut exports),
            K::Struct => fields(cx, d, &mut exports),
            _ => {}
        }
    }
    cx.d = root;
}

fn module(cx: &mut Cx, d: u32, root: u32) {
    let def = cx.def(d);
    let around = def.parent;
    if around == root || cx.def(around).kind != K::Mod || !Exports::is_public(cx, around) || !Exports::is_public(cx, d) {
        return;
    }
    let (name, outer) = (camel(cx.name(d)), camel(cx.name(around)));
    let text = if name == outer {
        if cx.settings.allow_exact_repetitions {
            return;
        }
        "item name is the same as its containing module's name"
    } else if name.len() <= outer.len() {
        return;
    } else if name.strip_prefix(&outer).is_some_and(|s| s.starts_with(|c: char| c == '_' || c.is_uppercase() || c.is_numeric())) {
        "item name starts with its containing module's name"
    } else if name.strip_suffix(&outer).is_some_and(|s| !["To", "As", "Into", "From", "TryInto", "TryFrom"].contains(&s)) {
        "item name ends with its containing module's name"
    } else {
        return;
    };
    let tok = cx.ast(def.ast).nodes[def.node as usize].tok;
    let at = (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok));
    cx.emit_shown(&MODULE, (def.ast, def.node), at, text, vec![]);
}

fn variants(cx: &mut Cx, d: u32, exports: &mut Exports) {
    let def = cx.def(d);
    if cx.settings.avoid_breaking_exported_api && exports.has(cx, d) {
        return;
    }
    let ast = cx.ast(def.ast);
    let list: Vec<u32> = ast.list(cx.parts(d)[2]).iter().filter_map(|&v| cx.low.c.r.strip(def.ast, v)).collect();
    if (list.len() as u64) < cx.settings.enum_variant_threshold {
        return;
    }
    let item = cx.name(d);
    let size = item.chars().count();
    let mut all = vec![];
    for &v in &list {
        let n = ast.nodes[v as usize];
        let name = cx.text(def.ast, n.tok);
        all.push(words(name));
        // `E::Path(Path)` says what it holds.
        let holds = n.a != 0 && ast.nodes[n.a as usize].kind == K::Tuple && {
            let fields = ast.list(ast.nodes[n.a as usize].a);
            fields.len() == 1 && {
                let ty = ast.nodes[fields[0] as usize].b;
                ast.nodes[ty as usize].kind == K::Path && ast.list(ast.nodes[ty as usize].a).iter().any(|&s| cx.text(def.ast, ast.nodes[s as usize].tok) == name)
            }
        };
        let mut rest = name.chars().skip(size);
        if name.starts_with(item) && rest.next().is_some_and(|c| !c.is_lowercase()) && rest.next().is_some_and(|c| !c.is_numeric()) && !holds {
            cx.emit(&VARIANTS, (def.ast, v), "variant name starts with the enum's name", vec![]);
        }
        if name.ends_with(item) && !holds {
            cx.emit(&VARIANTS, (def.ast, v), "variant name ends with the enum's name", vec![]);
        }
    }
    if all.iter().any(|w| w.len() == 1) {
        return;
    }
    let (pre, post) = affixes(&all);
    let plain = pre.iter().all(|p| matches!(*p, "" | "_"));
    let (what, value) = match (plain, post.is_empty()) {
        (true, true) => return,
        (false, _) => ("pre", pre.concat()),
        (true, false) => ("post", post.concat()),
    };
    let help = format!("help: remove the {what}fixes and use full paths to the variants instead of glob imports");
    let at = start(cx, d);
    cx.emit_shown(&VARIANTS, (def.ast, def.node), at, format!("all variants have the same {what}fix: `{value}`"), vec![(NOWHERE, help)]);
}

fn fields(cx: &mut Cx, d: u32, exports: &mut Exports) {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let body = cx.parts(d)[2];
    if body == 0 || ast.nodes[body as usize].kind != K::Fields {
        return;
    }
    let list: Vec<u32> = ast.list(ast.nodes[body as usize].a).iter().filter_map(|&f| cx.low.c.r.strip(def.ast, f)).collect();
    if (list.len() as u64) < cx.settings.struct_field_threshold {
        return;
    }
    let exported = cx.settings.avoid_breaking_exported_api && exports.has(cx, d);
    let public = |f: u32| {
        let v = ast.nodes[f as usize].a;
        v != 0 && ast.nodes[v as usize].a == 0
    };
    let item = snake(cx.name(d));
    let item: Vec<&str> = item.split('_').collect();
    let mut all = vec![];
    for &f in &list {
        let words: Vec<&str> = cx.text(def.ast, ast.nodes[f as usize].tok).split('_').collect();
        let v = ast.nodes[f as usize].a;
        let shown = if v != 0 { v } else { f };
        if !(exported && public(f)) && words.len() >= item.len() {
            if words.iter().zip(&item).all(|(a, b)| a == b) {
                cx.emit(&FIELDS, (def.ast, shown), "field name starts with the struct's name", vec![]);
            }
            if words.len() > item.len() && words.iter().rev().zip(item.iter().rev()).all(|(a, b)| a == b) {
                cx.emit(&FIELDS, (def.ast, shown), "field name ends with the struct's name", vec![]);
            }
        }
        all.push(words);
    }
    if exported && list.iter().any(|&f| public(f)) || all.len() < 2 || all.iter().any(|w| w.len() == 1) {
        return;
    }
    if list.iter().all(|&f| {
        let t = ast.nodes[f as usize].b;
        crate::syntax::snippet(cx.low.c.r.s, def.ast, t) == "bool"
    }) {
        return;
    }
    let (pre, post) = affixes(&all);
    let prefix = pre.join("_");
    let mut postfix = post.join("_");
    if post.last() == Some(&"") {
        postfix.push('_');
    }
    let (what, value) = match (prefix.chars().all(|c| c == '_'), postfix.is_empty()) {
        (true, true) => return,
        (false, _) => ("pre", prefix),
        (true, false) => ("post", postfix),
    };
    let at = start(cx, d);
    let help = format!("help: remove the {what}fixes");
    cx.emit_shown(&FIELDS, (def.ast, def.node), at, format!("all fields have the same {what}fix: `{value}`"), vec![(NOWHERE, help)]);
}
