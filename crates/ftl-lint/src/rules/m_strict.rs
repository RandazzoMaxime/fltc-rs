//! Rules about methods that are asked for one by one, as `unwrap_used`.

use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};
use crate::rules::m_strict_b::*;

pub(super) static GET_UNWRAP: Lint = lint("clippy::get_unwrap", Group::Restriction);

pub(super) static MAP_ERR: Lint = lint("clippy::map_err_ignore", Group::Restriction);

pub(super) static FILE_TYPE: Lint = lint("clippy::filetype_is_file", Group::Restriction);

pub(super) static VERBOSE: Lint = lint("clippy::verbose_file_reads", Group::Restriction);

pub(super) static MAP_UNWRAP: Lint = lint("clippy::map_unwrap_or", Group::Pedantic);

pub(super) static IMPLICIT: Lint = lint("clippy::implicit_clone", Group::Pedantic);

pub(super) static COPIED: Lint = lint("clippy::cloned_instead_of_copied", Group::Pedantic);

pub(super) static FLAT_OPTION: Lint = lint("clippy::flat_map_option", Group::Pedantic);

pub(super) static NEXT: Lint = lint("clippy::filter_map_next", Group::Pedantic);

pub(super) static EXTENSION: Lint = lint("clippy::case_sensitive_file_extension_comparisons", Group::Pedantic);

pub(super) static FORMAT: Lint = lint("clippy::format_collect", Group::Pedantic);

pub(super) static STABLE: Lint = lint("clippy::stable_sort_primitive", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&GET_UNWRAP, &MAP_ERR, &FILE_TYPE, &VERBOSE, &MAP_UNWRAP, &IMPLICIT, &COPIED, &FLAT_OPTION, &NEXT, &EXTENSION, &FORMAT, &STABLE],
    pass: Pass::Body(strict),
}];

pub(super) fn help(text: &str) -> Vec<((u32, u32), String)> {
    vec![(NOWHERE, format!("help: {text}"))]
}

pub(super) fn strict(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("Option", "unwrap", 0) => get_unwrap(cx, tree, &m),
            ("Result", "map_err", 1) => map_err(cx, tree, &m),
            ("FileType", "is_file", 0) => filetype(cx, tree, &m),
            ("Read", "read_to_end" | "read_to_string", 1) => verbose(cx, tree, &m),
            ("Option" | "Result", "unwrap_or" | "unwrap_or_else" | "unwrap_or_default", _) => map_unwrap(cx, tree, &m),
            ("Iterator" | "Option", "cloned", 0) => cloned(cx, tree, &m),
            ("Iterator", "flat_map", 1) => flat_option(cx, tree, &m),
            ("Iterator", "next", 0) => {
                if inner(cx, tree, &m).is_some_and(|c| c.is("Iterator", "filter_map")) && msrv(cx, 1, 30) {
                    cx.emit(&NEXT, m.at, "called `filter_map(..).next()` on an `Iterator`", help("use `.find_map(..)` instead"));
                }
            }
            ("str", "ends_with", 1) => extension(cx, tree, &m),
            ("Iterator", "collect", 0) => format_collect(cx, tree, &m),
            ("slice", "sort", 0) => stable_sort(cx, tree, &m),
            _ => {}
        }
        if matches!(m.name, "to_owned" | "to_string" | "to_vec" | "to_path_buf" | "to_os_string") && m.args.is_empty() {
            implicit_clone(cx, tree, &m);
        }
    }
}

/// `v.get(0).unwrap()`, which `v[0]` says.
pub(super) fn get_unwrap<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(get) = inner(cx, tree, m) else { return };
    if !matches!(get.name, "get" | "get_mut") || get.args.len() != 1 || !get.std {
        return;
    }
    let mut t = ty(tree, get.recv_raw);
    t = cx.peel(t);
    if !matches!(cx.kind(t), Kind::Slice(_)) {
        t = ty(tree, get.recv);
        t = cx.peel(t);
    }
    let caller = match (cx.kind(t), std_adt(cx, t)) {
        (Kind::Slice(_) | Kind::Array(..), _) => "slice",
        (_, "Vec") => "Vec",
        (_, "VecDeque") => "VecDeque",
        (_, "HashMap") if get.name == "get" => "HashMap",
        (_, "BTreeMap") if get.name == "get" => "BTreeMap",
        _ => return,
    };
    let msg = format!("called `.{}().unwrap()` on a {caller}", get.name);
    cx.emit(&GET_UNWRAP, m.at, msg, help("using `[]` is clearer and more concise"));
}

pub(super) fn map_err(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let f = m.args[0];
    let Some((pats, _)) = closure(cx, tree, f) else { return };
    let [p] = pats[..] else { return };
    let (a, node) = tree.spans[f as usize];
    if !matches!(tree.pats[p as usize].p, P::Wild) || crate::syntax::snippet(cx.low.c.r.s, a, node).starts_with("move") {
        return;
    }
    let at = tree.pat_spans[p as usize];
    // From the `|`, which is before the pattern.
    let tok = cx.ast(at.0).nodes[at.1 as usize].tok;
    let at = (u32::MAX, cx.low.c.r.s.token_at(at.0, tok.saturating_sub(1)));
    let text = "consider storing the original error as a source in the new error, or silence this warning using an ignored identifier (`.map_err(|_foo| ...`)";
    cx.emit(&MAP_ERR, at, "`map_err(|_|...` wildcard pattern discards the original error", help(text));
}

pub(super) fn filetype(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let not = tree.exprs.iter().position(|x| matches!(x.e, E::Not(y) if y == m.k));
    let (mark, verb, other) = if not.is_some() { ("!", "denies", "") } else { ("", "covers", "!") };
    let at = not.map_or(m.at, |x| tree.spans[x]);
    let msg = format!("`{mark}FileType::is_file()` only {verb} regular files");
    cx.emit(&FILE_TYPE, at, msg, help(&format!("use `{other}FileType::is_dir()` instead")));
}

pub(super) fn verbose(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let t = ty(tree, m.recv);
    let t = cx.peel(t);
    if std_adt(cx, t) != "File" || !matches!(tree.exprs[m.recv as usize].e, E::Local(_)) {
        return;
    }
    let (msg, text) = if m.name == "read_to_end" {
        ("use of `File::read_to_end`", "consider using `fs::read` instead")
    } else {
        ("use of `File::read_to_string`", "consider using `fs::read_to_string` instead")
    };
    cx.emit(&VERBOSE, m.at, msg, help(text));
}

pub(super) fn map_unwrap<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(map) = inner(cx, tree, m) else { return };
    if map.name != "map" || map.args.len() != 1 || !map.std || map.of != m.of {
        return;
    }
    let t = ty(tree, map.recv);
    let t = cx.peel(t);
    if std_adt(cx, t) != m.of {
        return;
    }
    if m.of == "Result" && !msrv(cx, 1, 41) {
        return;
    }
    let value = if m.of == "Option" { "an `Option`" } else { "a `Result`" };
    match m.name {
        "unwrap_or_else" => {
            // What the two closures share may be changed by one of them.
            let changes = matches!(cx.kind(ty(tree, map.recv_raw)), Kind::Ref(true, _))
                || adt_args(cx, t).iter().any(|&u| matches!(cx.kind(u), Kind::Ref(true, _)));
            if changes {
                return;
            }
            let msg = format!("called `map(<f>).unwrap_or_else(<g>)` on {value} value");
            cx.emit(&MAP_UNWRAP, m.at, msg, help("try"));
        }
        "unwrap_or_default" => {
            if msrv(cx, 1, 98) && ty(tree, m.k) != ftl_types::ty::BOOL {
                cx.emit(&MAP_UNWRAP, m.at, format!("called `map(_).unwrap_or_default()` on {value} value"), help("use instead"));
            }
        }
        _ => {
            let arg = m.args[0];
            if !is_copy(cx, ty(tree, arg)) {
                // What the default borrows or takes may be what `map` takes.
                let mut shared = vec![];
                each(cx, tree, arg, &mut |x| {
                    if let E::Local(l) = tree.exprs[x as usize].e {
                        shared.push(l);
                    }
                });
                let mut borrowed = false;
                if let Some((_, body)) = closure(cx, tree, map.args[0]) {
                    let mut used = vec![];
                    each(cx, tree, body, &mut |x| {
                        if matches!(tree.exprs[x as usize].e, E::Local(_)) {
                            used.push(x);
                        }
                    });
                    borrowed = !shared.is_empty() && used.iter().any(|&x| matches!(cx.kind(ty(tree, x)), Kind::Ref(..)));
                }
                if borrowed || shared.iter().any(|&l| uses_local(cx, tree, map.args[0], l) || uses_local(cx, tree, map.recv, l)) {
                    return;
                }
            }
            if in_macro(cx, tree, arg) {
                return;
            }
            let (first, suggest) = if m.of == "Option" && matches!(ctor(cx, tree, arg), Some(("None", _))) {
                ("None", "and_then(<f>)")
            } else if lit_bool(tree, arg) == Some(false) && msrv(cx, 1, 70) {
                ("false", if m.of == "Option" { "is_some_and(<f>)" } else { "is_ok_and(<f>)" })
            } else {
                ("<a>", "map_or(<a>, <f>)")
            };
            let msg = format!("called `map(<f>).unwrap_or({first})` on {value} value");
            cx.emit(&MAP_UNWRAP, m.at, msg, help(&format!("use `{suggest}` instead")));
        }
    }
}

pub(super) fn cloned<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if !msrv(cx, 1, if m.of == "Option" { 35 } else { 36 }) {
        return;
    }
    let item = if m.of == "Option" {
        let under = cx.peel(ty(tree, m.recv));
        adt_args(cx, under).first().copied()
    } else {
        yields(cx, tree, m.recv, 0)
    };
    let Some(Kind::Ref(_, item)) = item.map(|t| cx.kind(t)) else { return };
    if is_copy(cx, item) {
        cx.emit(&COPIED, m.name_at, "used `cloned` where `copied` could be used instead", help("try"));
    }
}
