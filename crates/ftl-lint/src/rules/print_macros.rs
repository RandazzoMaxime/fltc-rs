//! What `print!`, `write!` and their kind are told to write.

use crate::macros::{self, Call};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};
use ftl_types::tree::Tree;

static STDOUT: Lint = lint("clippy::print_stdout", Group::Restriction);
static STDERR: Lint = lint("clippy::print_stderr", Group::Restriction);
static USE_DEBUG: Lint = lint("clippy::use_debug", Group::Restriction);
static PRINT_NEWLINE: Lint = lint("clippy::print_with_newline", Group::Style);
static WRITE_NEWLINE: Lint = lint("clippy::write_with_newline", Group::Style);
static PRINTLN_EMPTY: Lint = lint("clippy::println_empty_string", Group::Style);
static WRITELN_EMPTY: Lint = lint("clippy::writeln_empty_string", Group::Style);
static PRINT_LITERAL: Lint = lint("clippy::print_literal", Group::Style);
static WRITE_LITERAL: Lint = lint("clippy::write_literal", Group::Style);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&STDOUT, &STDERR, &USE_DEBUG, &PRINT_NEWLINE, &WRITE_NEWLINE, &PRINTLN_EMPTY, &WRITELN_EMPTY, &PRINT_LITERAL, &WRITE_LITERAL],
    pass: Pass::Body(print),
}];

fn print(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let calls = macros::calls(cx, tree);
    if calls.is_empty() {
        return;
    }
    let mut test = None;
    let debug_impl = cx.in_impl_of("Debug", "core");
    for c in &calls {
        if !c.outer {
            continue;
        }
        let writes = c.std("write") || c.std("writeln");
        let prints = c.std("print") || c.std("println");
        let errs = c.std("eprint") || c.std("eprintln");
        if !(writes || prints || errs) {
            continue;
        }
        if prints || errs {
            let allowed = cx.settings.print_in_tests && *test.get_or_insert_with(|| cx.in_test());
            let script = cx.low.c.r.s.crates[cx.krate() as usize].unit.name.starts_with("build_script");
            if !allowed && !(prints && script) {
                let l = if prints { &STDOUT } else { &STDERR };
                cx.emit(l, c.at, format!("use of `{}!`", c.name), vec![]);
            }
        }
        template(cx, c, writes, debug_impl);
    }
}

/// The text of a string literal between its quotes, and whether it is raw.
pub fn string(lit: &str) -> Option<(&str, bool)> {
    let (lit, raw) = match lit.strip_prefix('r') {
        Some(s) => (s.trim_matches('#'), true),
        None => (lit, false),
    };
    Some((lit.strip_prefix('"')?.strip_suffix('"')?, raw))
}

/// What a literal stands for; `\u{..}` and the like are left as they are written.
fn value(text: &str, raw: bool) -> String {
    let mut out = String::new();
    let mut c = text.chars().peekable();
    while let Some(x) = c.next() {
        if x != '\\' || raw {
            out.push(x);
            continue;
        }
        match c.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\n' | '\r') => while c.next_if(|y| y.is_whitespace()).is_some() {},
            Some(y) => out.extend(['\\', y]),
            None => out.push(x),
        }
    }
    out
}

/// A `{..}` of a template: what names the argument, and what says how it is shown.
pub struct Hole<'a> {
    pub name: &'a str,
    pub spec: &'a str,
    /// Where `{` is, in the literal as it is written.
    at: usize,
}

pub fn holes(text: &str, raw: bool) -> Vec<Hole<'_>> {
    let b = text.as_bytes();
    let (mut out, mut k) = (vec![], 0);
    while k < b.len() {
        match b[k] {
            b'\\' if !raw && b.get(k + 1) == Some(&b'u') => k += text[k..].find('}').unwrap_or(1),
            b'\\' if !raw => k += 1,
            b'{' if b.get(k + 1) == Some(&b'{') => k += 1,
            b'{' => {
                let Some(end) = text[k..].find('}') else { break };
                let inner = &text[k + 1..k + end];
                let (name, spec) = inner.split_once(':').unwrap_or((inner, ""));
                out.push(Hole { name, spec, at: k });
                k += end;
            }
            _ => {}
        }
        k += 1;
    }
    out
}

fn template(cx: &mut Cx, c: &Call, writes: bool, debug_impl: bool) {
    let s = cx.low.c.r.s;
    let a = c.at.0;
    let args = macros::arguments(cx, c);
    let first = usize::from(writes);
    let Some(&(from, to)) = args.get(first) else { return };
    if to != from + 1 {
        return;
    }
    let Some((text, raw)) = string(s.token_text(a, from)) else { return };
    let value = value(text, raw);
    let ends = value.ends_with('\n') && value.matches(['\n', '\r']).count() == 1;
    if !c.name.ends_with("ln") {
        if ends {
            let l = if writes { &WRITE_NEWLINE } else { &PRINT_NEWLINE };
            cx.emit(l, c.at, format!("using `{}!()` with a format string that ends in a single newline", c.name), vec![]);
        }
    } else if value.is_empty() && args.len() == first + 1 {
        let l = if writes { &WRITELN_EMPTY } else { &PRINTLN_EMPTY };
        cx.emit(l, c.at, format!("empty string literal in `{}!`", c.name), vec![]);
    }
    let holes = holes(text, raw);
    if !debug_impl {
        for h in holes.iter().filter(|h| h.spec.ends_with('?')) {
            let at = (u32::MAX, s.token_at(a, from) + h.at as u32 + u32::from(raw) + 1);
            cx.emit_shown(&USE_DEBUG, c.at, at, "use of `Debug`-based formatting", vec![]);
        }
    }
    literals(cx, c, writes, raw, &holes, &args[first + 1..]);
}

/// Arguments that are literals, which may be written in the template.
fn literals(cx: &mut Cx, c: &Call, writes: bool, template_raw: bool, holes: &[Hole], args: &[(u32, u32)]) {
    let s = cx.low.c.r.s;
    let a = c.at.0;
    let t = &cx.ast(a).tokens;
    let mut next = 0;
    let mut used = vec![0u32; args.len()];
    let named = |k: usize| args[k].1 - args[k].0 > 2 && t.kind[args[k].0 as usize] == ftl_syntax::lex::IDENT && t.kind[args[k].0 as usize + 1] == b'=';
    let of: Vec<Option<usize>> = holes
        .iter()
        .map(|h| {
            // `{:.*}` takes one more.
            if h.spec.contains(".*") {
                next += 1;
            }
            let k = if h.name.is_empty() {
                next += 1;
                Some(next - 1)
            } else if let Ok(n) = h.name.parse() {
                Some(n)
            } else {
                (0..args.len()).find(|&k| named(k) && cx.text(a, args[k].0) == h.name)
            };
            if let Some(k) = k.filter(|&k| k < used.len()) {
                used[k] += 1;
            }
            // `{:w$}` and `{:.p$}` take others.
            for part in h.spec.split('$').rev().skip(1) {
                let word = part.rsplit(|ch: char| !ch.is_alphanumeric() && ch != '_').next().unwrap_or("");
                let other = word.parse().ok().or_else(|| (0..args.len()).find(|&k| named(k) && cx.text(a, args[k].0) == word));
                if let Some(o) = other.filter(|&o: &usize| o < used.len()) {
                    used[o] += 1;
                }
            }
            k
        })
        .collect();
    let mut at = None;
    for (h, k) in holes.iter().zip(of) {
        let Some(k) = k.filter(|&k| k < args.len()) else { continue };
        let value = if named(k) { args[k].0 + 2 } else { args[k].0 };
        if !h.spec.is_empty() || used[k] != 1 || value + 1 != args[k].1 {
            continue;
        }
        let word = s.token_text(a, value);
        let literal = string(word).is_some() || word.len() > 2 && word.starts_with('\'') && word.ends_with('\'') || word == "true" || word == "false";
        // In a raw template, what the literal escapes would have to be written out.
        let escapes = template_raw && !word.starts_with('r') && word.replace("\\\\", "").replace("\\\"", "").contains('\\');
        if literal && !escapes && t.from.get(value as usize).copied().unwrap_or(0) == 0 {
            at.get_or_insert(value);
        }
    }
    if let Some(value) = at {
        let l = if writes { &WRITE_LITERAL } else { &PRINT_LITERAL };
        cx.emit_shown(l, c.at, (u32::MAX, s.token_at(a, value)), "literal with an empty format string", vec![(NOWHERE, "help: try".into())]);
    }
}
