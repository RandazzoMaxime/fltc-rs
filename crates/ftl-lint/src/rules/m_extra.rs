//! Rules about one method each, the chain of settings of a file among them.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, parents};
use crate::rules::m_extra_b::*;

pub(super) static SUSPICIOUS_OPEN: Lint = lint("clippy::suspicious_open_options", Group::Suspicious);

pub(super) static NONSENSICAL_OPEN: Lint = lint("clippy::nonsensical_open_options", Group::Correctness);

pub(super) static ASCII: Lint = lint("clippy::needless_character_iteration", Group::Suspicious);

pub(super) static CHARS_ANY: Lint = lint("clippy::string_lit_chars_any", Group::Restriction);

pub(super) static REF_CLONED: Lint = lint("clippy::option_as_ref_cloned", Group::Pedantic);

pub(super) static LITERAL_OFFSET: Lint = lint("clippy::ptr_offset_by_literal", Group::Pedantic);

pub(super) static REF_PTR: Lint = lint("clippy::clone_on_ref_ptr", Group::Restriction);

pub(super) static IS_SOME: Lint = lint("clippy::iter_filter_is_some", Group::Pedantic);

pub(super) static IS_OK: Lint = lint("clippy::iter_filter_is_ok", Group::Pedantic);

pub(super) static NEWLINE: Lint = lint("clippy::str_split_at_newline", Group::Pedantic);

pub(super) static VARIANT_AND: Lint = lint("clippy::manual_is_variant_and", Group::Pedantic);

pub(super) static BYTECOUNT: Lint = lint("clippy::naive_bytecount", Group::Pedantic);

pub(super) static CONST_UNWRAP: Lint = lint("clippy::useless_nonzero_new_unchecked", Group::Complexity);

pub static RULES: &[Rule] = &[Rule {
    lints: &[
        &SUSPICIOUS_OPEN,
        &NONSENSICAL_OPEN,
        &ASCII,
        &CHARS_ANY,
        &REF_CLONED,
        &LITERAL_OFFSET,
        &REF_PTR,
        &IS_SOME,
        &IS_OK,
        &NEWLINE,
        &VARIANT_AND,
        &BYTECOUNT,
        &CONST_UNWRAP,
    ],
    pass: Pass::Body(extra),
}];

pub(super) fn help(text: &str) -> Vec<((u32, u32), String)> {
    vec![(NOWHERE, format!("help: {text}"))]
}

pub(super) fn extra(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        function(cx, tree, k, &mut up);
        compared(cx, tree, k);
        let Some(m) = mcall(cx, tree, k) else { continue };
        // `Clone::clone` of a type of the program has the same name.
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("OpenOptions", "open", 1) => open_options(cx, tree, &m),
            ("Iterator", "all" | "any", 1) => {
                ascii(cx, tree, &m);
                if m.name == "any" {
                    chars_any(cx, tree, &m);
                }
            }
            ("Option", "cloned", 0) => {
                if inner(cx, tree, &m).is_some_and(|c| c.std && c.of == "Option" && matches!(c.name, "as_ref" | "as_mut")) && msrv(cx, 1, 35) {
                    let c = inner(cx, tree, &m).unwrap();
                    let msg = format!("cloning an `Option<_>` using `.{}().cloned()`", c.name);
                    cx.emit(&REF_CLONED, after_receiver(cx, c.name_at), msg, help("this can be written more concisely by cloning the `Option<_>` directly"));
                }
            }
            ("const_ptr" | "mut_ptr" | "" | "NonNull", "offset" | "add" | "sub" | "wrapping_offset" | "wrapping_add" | "wrapping_sub" | "byte_add" | "byte_sub", 1) => {
                literal_offset(cx, tree, &m);
            }
            ("Clone", "clone", 0) => ref_ptr(cx, tree, &m, m.recv),
            ("Iterator", "filter", 1) => filter_variant(cx, tree, &m),
            ("str", "split", 1) => newline(cx, tree, &m),
            ("Option" | "Result", "unwrap_or_default", 0) => variant_and(cx, tree, &m),
            ("Iterator", "count", 0) => bytecount(cx, tree, &m),
            _ => {}
        }
    }
}

/// `Arc::clone(&x)` written as `x.clone()`, and `NonZero::new_unchecked` where `new(..).unwrap()` does.
pub(super) fn function(cx: &mut Cx, tree: &Tree, k: Id, up: &mut Option<Vec<Id>>) {
    let Some((d, args)) = path_call(cx, tree, k) else { return };
    let at = tree.spans[k as usize];
    if args.len() != 1 || cx.from_macro(at.0) || std_name(cx, d) != "new_unchecked" || !peeled(cx, ty(tree, k)).starts_with("NonZero") || !msrv(cx, 1, 83) {
        return;
    }
    let up = up.get_or_insert_with(|| parents(tree));
    let mut x = k;
    while x != Id::MAX && !matches!(tree.exprs[x as usize].e, E::Ahead(_)) {
        x = up[x as usize];
    }
    if x != Id::MAX || matches!(cx.def(cx.d).kind, K::Const | K::Static) {
        let ty = cx.low.c.show(ty(tree, k));
        let msg = format!("`{ty}::new()` and `Option::unwrap()` can be safely used in a `const` context");
        cx.emit(&CONST_UNWRAP, at, msg, help("use instead"));
    }
}

pub(super) fn ref_ptr(cx: &mut Cx, tree: &Tree, m: &Mcall, recv: Id) {
    let t = ty(tree, m.k);
    if !matches!(std_adt(cx, t), "Rc" | "Arc" | "Weak") || in_macro(cx, tree, recv) {
        return;
    }
    cx.emit(&REF_PTR, m.at, "using `.clone()` on a ref-counted pointer", help("try"));
}

/// The settings of the options that `x` builds: name, what it is set to where written, and where it is.
pub(super) fn settings<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id, out: &mut Vec<(&'a str, Option<bool>, (u32, u32))>) -> bool {
    let x = strip(tree, x);
    if let Some(c) = mcall_any(cx, tree, x) {
        if c.of != "OpenOptions" && !(c.std && c.args.len() == 1) {
            return false;
        }
        if matches!(c.name, "read" | "write" | "create" | "create_new" | "append" | "truncate")
            && let [a] = c.args[..]
            && c.of == "OpenOptions"
        {
            out.push((c.name, lit_bool(tree, a), c.name_at));
        } else if c.of != "OpenOptions" {
            return false;
        }
        return settings(cx, tree, c.recv, out);
    }
    path_call(cx, tree, x).is_some_and(|(d, args)| args.is_empty() && matches!(std_name(cx, d), "new" | "options"))
}

pub(super) fn open_options(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let mut set = vec![];
    if !settings(cx, tree, m.recv, &mut set) {
        return;
    }
    set.reverse();
    let get = |name: &str| set.iter().rev().find(|s| s.0 == name);
    let on = |name: &str| get(name).is_some_and(|s| s.1 == Some(true));
    let off = |name: &str| get(name).is_none_or(|s| s.1 == Some(false));
    for (i, s) in set.iter().enumerate() {
        if set[..i].iter().any(|b| b.0 == s.0) {
            cx.emit(&NONSENSICAL_OPEN, s.2, format!("the method `{}` is called more than once", s.0), vec![]);
        }
    }
    if on("read") && on("truncate") && off("write") {
        cx.emit(&NONSENSICAL_OPEN, m.at, "file opened with `truncate` and `read`", vec![]);
    }
    if on("append") && on("truncate") {
        cx.emit(&NONSENSICAL_OPEN, m.at, "file opened with `append` and `truncate`", vec![]);
    }
    if on("create") && get("truncate").is_none() && off("append") {
        let at = get("create").map_or(m.at, |s| s.2);
        let notes = vec![
            (NOWHERE, "help: if you intend to overwrite an existing file entirely, call `.truncate(true)`".into()),
            (NOWHERE, "help: if you instead know that you may want to keep some parts of the old file, call `.truncate(false)`".into()),
            (NOWHERE, "help: alternatively, use `.append(true)` to append to the file instead of overwriting it".into()),
        ];
        cx.emit(&SUSPICIOUS_OPEN, at, "file opened with `create`, but `truncate` behavior not defined", notes);
    }
}

/// `s.chars().all(|c| c.is_ascii())`.
pub(super) fn ascii<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(chars) = inner(cx, tree, m) else { return };
    if chars.name != "chars" || chars.of != "str" {
        return;
    }
    let f = strip(tree, m.args[0]);
    let all = m.name == "all";
    let fits = match closure(cx, tree, f) {
        Some((pats, body)) => {
            let [p] = pats[..] else { return };
            let Some(l) = pat_local(tree, p) else { return };
            let body = peel_block(tree, body);
            let (test, negated) = match tree.exprs[body as usize].e {
                E::Not(x) => (x, true),
                _ => (body, false),
            };
            let called = if let Some(c) = mcall_any(cx, tree, test) {
                c.name == "is_ascii" && c.std && matches!(tree.exprs[c.recv as usize].e, E::Local(n) if n == l)
            } else {
                path_call(cx, tree, test).is_some_and(|(d, args)| std_name(cx, d) == "is_ascii" && args.len() == 1 && uses_local(cx, tree, args[0], l))
            };
            called && negated != all
        }
        None => all && matches!(cx.kind(ty(tree, f)), Kind::FnDef(d, _) if std_name(cx, d) == "is_ascii"),
    };
    if fits {
        cx.emit(&ASCII, m.at, "checking if a string is ascii using iterators", help("try"));
    }
}

/// `"abc".chars().any(|c| c == x)`.
pub(super) fn chars_any<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(chars) = inner(cx, tree, m) else { return };
    if chars.name != "chars" || chars.of != "str" || lit_str(tree, chars.recv).is_none() || !msrv(cx, 1, 42) {
        return;
    }
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let Some(l) = pat_local(tree, p) else { return };
    let E::Bin(K::Eq, a, b) = tree.exprs[peel_block(tree, body) as usize].e else { return };
    let is = |x: Id| matches!(tree.exprs[x as usize].e, E::Local(n) if n == l);
    let other = match (is(a), is(b)) {
        (true, false) => b,
        (false, true) => a,
        _ => return,
    };
    if matches!(tree.exprs[other as usize].e, E::Local(_)) {
        cx.emit(&CHARS_ANY, m.at, "usage of `.chars().any(...)` to check if a char matches any from a string literal", help("use `matches!(...)` instead"));
    }
}

pub(super) fn literal_offset(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let t = ty(tree, m.recv);
    if !matches!(cx.kind(t), Kind::Ptr(..)) || !msrv(cx, 1, 26) {
        return;
    }
    let (value, negative) = match tree.exprs[m.args[0] as usize].e {
        E::Neg(x) => (lit_int(tree, x), true),
        _ => (lit_int(tree, m.args[0]), false),
    };
    let Some(value) = value else { return };
    if value == 0 {
        cx.emit(&LITERAL_OFFSET, m.at, format!("use of `{}` with zero", m.name), help(&format!("remove the call to `{}`", m.name)));
    } else if matches!(m.name, "offset" | "wrapping_offset") {
        let wrapping = if m.name == "offset" { "" } else { "wrapping_" };
        let other = format!("{wrapping}{}", if negative { "sub" } else { "add" });
        cx.emit(&LITERAL_OFFSET, m.at, format!("use of `{}` with a literal", m.name), help(&format!("use `{other}` instead")));
    }
}
