//! Arguments of a format string that could be written into it.

use ftl_syntax::lex::IDENT;
use ftl_types::tree::Tree;

use super::print_macros::{holes, string};
use crate::macros::{self, Call};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static UNINLINED: Lint = lint("clippy::uninlined_format_args", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNINLINED], pass: Pass::Body(uninlined) }];

/// The place of the format string among the arguments.
fn template(c: &Call) -> Option<usize> {
    if !matches!(&*c.of, "std" | "core" | "alloc") {
        return None;
    }
    Some(match &*c.name {
        "format" | "format_args" | "print" | "println" | "eprint" | "eprintln" | "panic" | "unreachable" | "todo" | "unimplemented" => 0,
        "write" | "writeln" | "assert" | "debug_assert" => 1,
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
        _ => return None,
    })
}

fn uninlined(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    if !cx.settings.msrv_is(1, 58) {
        return;
    }
    for c in macros::calls(cx, tree) {
        if c.outer
            && let Some(at) = template(&c)
            && all_names(cx, &c, at)
        {
            cx.emit(&UNINLINED, c.at, "variables can be used directly in the `format!` string", vec![(NOWHERE, "help: change this to".into())]);
        }
    }
}

/// Whether every argument is a name or already in the string, and one is a name behind it.
fn all_names(cx: &Cx, c: &Call, first: usize) -> bool {
    let s = cx.low.c.r.s;
    let a = c.at.0;
    let t = &cx.ast(a).tokens;
    let args = macros::arguments(cx, c);
    let Some(&(from, to)) = args.get(first) else { return false };
    let args = &args[first + 1..];
    if to != from + 1 || args.is_empty() {
        return false;
    }
    let Some((text, raw)) = string(s.token_text(a, from)) else { return false };
    // `panic!` and `assert!` took one string as it is before 2021.
    if matches!(&*c.name, "panic" | "assert" | "debug_assert") && s.crates[cx.krate() as usize].unit.edition < 2021 {
        return false;
    }
    let named = |k: usize| {
        let (from, to) = args[k];
        (to > from + 2 && t.kind[from as usize] == IDENT && t.kind[from as usize + 1] == b'=').then(|| cx.text(a, from))
    };
    let mut next = 0;
    let mut fixed = false;
    for h in holes(text, raw) {
        if h.spec.contains(".*") {
            return false;
        }
        // The value, and what gives the width and the precision.
        let name = h.name.trim();
        let name = if name.starts_with('\\') { "" } else { name };
        let mut used = vec![(name, name.is_empty() || name.bytes().all(|b| b.is_ascii_digit()))];
        for part in h.spec.split_inclusive('$') {
            if let Some(part) = part.strip_suffix('$') {
                let word = part.rsplit(|ch: char| !ch.is_alphanumeric() && ch != '_').next().unwrap_or("");
                // `05$` pads with zeros up to what the sixth argument says.
                let word = word.strip_prefix('0').filter(|w| !w.is_empty()).unwrap_or(word);
                used.push((word, word.bytes().all(|b| b.is_ascii_digit())));
            }
        }
        for (name, by_number) in used {
            let k = if name.is_empty() {
                next += 1;
                Some(next - 1)
            } else if by_number {
                name.parse().ok()
            } else {
                (0..args.len()).find(|&k| named(k) == Some(name))
            };
            // Captured already.
            let Some(k) = k else { continue };
            let Some(&(from, to)) = args.get(k) else { return false };
            let value = if named(k).is_some() { from + 2 } else { from };
            if to != value + 1 || !is_name(cx.text_or(a, value)) || t.from.get(value as usize).copied().unwrap_or(0) != 0 {
                return false;
            }
            fixed = true;
        }
    }
    fixed
}

fn is_name(word: &str) -> bool {
    !word.is_empty() && !matches!(word, "true" | "false")
}
