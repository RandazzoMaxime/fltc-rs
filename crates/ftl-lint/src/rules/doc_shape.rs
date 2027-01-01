//! How documentation comments are laid out.

use std::collections::BTreeMap;

use crate::attrs::{self, Attr};
use crate::docs::{self, Block, Line, Part};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

use super::doc_markdown;

static EMPTY: Lint = lint("clippy::empty_docs", Group::Suspicious);
static SUSPICIOUS: Lint = lint("clippy::suspicious_doc_comments", Group::Suspicious);
static LAZY: Lint = lint("clippy::doc_lazy_continuation", Group::Style);
static OVERINDENTED: Lint = lint("clippy::doc_overindented_list_items", Group::Style);
static DOCTEST_MAIN: Lint = lint("clippy::needless_doctest_main", Group::Style);
static INCLUDE: Lint = lint("clippy::doc_include_without_cfg", Group::Restriction);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&EMPTY, &SUSPICIOUS, &LAZY, &OVERINDENTED, &DOCTEST_MAIN, &INCLUDE, &doc_markdown::MARKDOWN, &doc_markdown::QUOTES],
    pass: Pass::Item(shape),
}];

fn shape(cx: &mut Cx) {
    let mut items: BTreeMap<(u32, u32), Vec<Attr>> = BTreeMap::new();
    for a in attrs::of(cx) {
        if a.live && (a.is_doc(cx) || a.name(cx) == "doc" || a.name(cx) == "cfg_attr") {
            items.entry((a.ast, a.on)).or_default().push(a);
        }
    }
    for list in items.values() {
        item(cx, list);
    }
}

fn item(cx: &mut Cx, list: &[Attr]) {
    let level_at = list[0].at();
    let s = cx.low.c.r.s;
    let mut outer = vec![];
    for a in list {
        let after = |k| cx.text_or(a.ast, a.open + k);
        if a.name(cx) == "doc" && !a.is_doc(cx) {
            if after(2) == "hidden" || cx.ast(a.ast).tokens.kind[a.open as usize + 2] == b'(' && after(3) == "hidden" {
                return;
            }
            if after(3) == "include_str" {
                let help = "help: use `cfg_attr(doc, doc = \"...\")`";
                cx.emit_shown(&INCLUDE, level_at, a.start(cx), "included a file in documentation unconditionally", vec![(NOWHERE, help.into())]);
            }
        }
        if a.is_doc(cx) && !a.inner(cx) {
            let text = &s.text[cx.ast(a.ast).tokens.start[a.open as usize] as usize..];
            if text.starts_with("///!") || text.starts_with("/**!") {
                outer.push(a);
            }
        }
    }
    if let Some(a) = outer.first() {
        let text = "this is an outer doc comment and does not apply to the parent module or crate";
        cx.emit_shown(&SUSPICIOUS, level_at, a.start(cx), text, vec![(NOWHERE, "help: use an inner doc comment to document the parent module or crate".into())]);
        return;
    }
    let Some(lines) = docs::lines(cx, list) else { return };
    let Some(first) = list.iter().find(|a| a.is_doc(cx) || a.name(cx) == "doc") else { return };
    if lines.iter().all(|l| l.text.trim().is_empty()) {
        if !lines.is_empty() {
            cx.emit_shown(&EMPTY, level_at, first.start(cx), "empty doc comment", vec![(NOWHERE, "help: consider removing or filling it".into())]);
        }
        return;
    }
    let parts = docs::parts(&lines);
    continuation(cx, level_at, &lines, &parts);
    doctest(cx, level_at, &lines, &parts);
    if cx.wants(&doc_markdown::MARKDOWN, level_at) || cx.wants(&doc_markdown::QUOTES, level_at) {
        doc_markdown::check(cx, level_at, &lines, &parts);
    }
}

fn continuation(cx: &mut Cx, level_at: (u32, u32), lines: &[Line], parts: &[Part]) {
    for (line, p) in lines.iter().zip(parts) {
        let at = (u32::MAX, line.pos);
        if p.lazy_quote {
            cx.emit_shown(&LAZY, level_at, at, "doc quote line without `>` marker", vec![(NOWHERE, "help: add markers to start of line".into())]);
        } else if let Some((have, want)) = p.indent {
            if have < want {
                cx.emit_shown(&LAZY, level_at, at, "doc list item without indentation", vec![(NOWHERE, "help: indent this line".into())]);
            } else if have > want {
                let help = format!("help: try using `{}` ({want} spaces)", " ".repeat(want));
                cx.emit_shown(&OVERINDENTED, level_at, at, "doc list item overindented", vec![(NOWHERE, help)]);
            }
        }
    }
}

/// A code block that is nothing but `fn main() { .. }`.
fn doctest(cx: &mut Cx, level_at: (u32, u32), lines: &[Line], parts: &[Part]) {
    let mut k = 0;
    while k < parts.len() {
        if parts[k].block != Block::Rust {
            k += 1;
            continue;
        }
        let id = parts[k].id;
        let start = k;
        let mut code = String::new();
        while let Some(p) = parts.get(k).filter(|p| p.id == id && p.block == Block::Rust) {
            code.push_str(p.text);
            code.push('\n');
            k += 1;
        }
        if only_main(&code) {
            let found = (start..k).find(|&j| parts[j].text.trim_start().starts_with("fn "));
            if let Some(j) = found {
                let at = (u32::MAX, lines[j].pos + parts[j].text.find("fn ").unwrap_or(0) as u32);
                cx.emit_shown(&DOCTEST_MAIN, level_at, at, "needless `fn main` in doctest", vec![]);
            }
        }
    }
}

fn only_main(code: &str) -> bool {
    // The words and marks of the code, without comments and what is in strings.
    let mut tokens: Vec<&str> = vec![];
    let b = code.as_bytes();
    let mut k = 0;
    while k < b.len() {
        match b[k] {
            b'/' if b.get(k + 1) == Some(&b'/') => k += code[k..].find('\n').unwrap_or(code.len() - k),
            b'/' if b.get(k + 1) == Some(&b'*') => k += code[k..].find("*/").map_or(code.len() - k, |n| n + 2),
            b'"' => {
                let mut j = k + 1;
                while j < b.len() && b[j] != b'"' {
                    j += 1 + usize::from(b[j] == b'\\');
                }
                tokens.push("\"");
                k = j + 1;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let n = b[k..].iter().take_while(|&&c| c.is_ascii_alphanumeric() || c == b'_').count();
                tokens.push(&code[k..k + n]);
                k += n;
            }
            c => {
                if !c.is_ascii_whitespace() {
                    tokens.push(code.get(k..k + 1).unwrap_or("?"));
                }
                k += 1;
            }
        }
    }
    let body = match tokens.as_slice() {
        ["fn", "main", "(", ")", "{", rest @ ..] => rest,
        ["fn", "main", "(", ")", "-", ">", "(", ")", "{", rest @ ..] => rest,
        _ => return false,
    };
    let mut depth = 1;
    for (k, &t) in body.iter().enumerate() {
        depth += i32::from(t == "{") - i32::from(t == "}");
        if depth == 0 {
            return k + 1 == body.len();
        }
    }
    false
}
