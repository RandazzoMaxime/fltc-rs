//! Documentation comments as lines, and the little of Markdown that lints about them need.

use ftl_syntax::lex::{DOC, TEXT};

use crate::Cx;
use crate::attrs::Attr;

pub struct Line<'a> {
    /// Without the comment's marker and the indentation that all lines have.
    pub text: &'a str,
    /// Where `text` starts, among the text of all files.
    pub pos: u32,
}

/// The lines of the documentation of one item, or `None` if part of it comes from a macro or a file.
pub fn lines<'a>(cx: &Cx<'_, 'a>, attrs: &[Attr]) -> Option<Vec<Line<'a>>> {
    let s = cx.low.c.r.s;
    let mut out: Vec<Line<'a>> = vec![];
    for a in attrs {
        let t = &cx.ast(a.ast).tokens;
        let start = |k: u32| t.start[k as usize] as usize;
        if t.kind[a.open as usize] == DOC {
            let text = &s.text[start(a.open)..];
            let block = text.as_bytes().get(1) == Some(&b'*');
            let len = if block { text.find("*/").map_or(text.len(), |k| k + 2) } else { text.find('\n').unwrap_or(text.len()) };
            let text = &text[..len];
            if block {
                let mut at = start(a.open) + 3;
                for (k, l) in text[3..len - 2].split('\n').enumerate() {
                    let trimmed = l.trim_start();
                    let skip = if k > 0 && trimmed.starts_with('*') { l.len() - trimmed.len() + 1 } else { 0 };
                    out.push(Line { text: l[skip..].trim_end(), pos: (at + skip) as u32 });
                    at += l.len() + 1;
                }
            } else {
                out.push(Line { text: text.get(3..).unwrap_or("").trim_end(), pos: (start(a.open) + 3) as u32 });
            }
        } else {
            let name = a.name(cx);
            let end = t.data[a.open as usize];
            if name == "doc" && t.kind.get(a.open as usize + 2) == Some(&b'=') {
                let value = a.open + 3;
                let word = s.token_text(a.ast, value);
                if t.kind[value as usize] != TEXT || value + 1 != end || !word.starts_with('"') || word.contains('\\') {
                    return None;
                }
                let mut at = start(value) + 1;
                for l in s.text[at..at + word.len() - 2].split('\n') {
                    out.push(Line { text: l.trim_end(), pos: at as u32 });
                    at += l.len() + 1;
                }
            } else if name == "cfg_attr" && (a.open..end).any(|k| cx.text_or(a.ast, k) == "doc") {
                return None;
            }
        }
    }
    let indent = out.iter().filter(|l| !l.text.is_empty()).map(|l| l.text.len() - l.text.trim_start_matches(' ').len()).min().unwrap_or(0);
    for l in &mut out {
        let k = indent.min(l.text.len() - l.text.trim_start_matches(' ').len());
        l.text = &l.text[k..];
        l.pos += k as u32;
    }
    Some(out)
}

#[derive(PartialEq, Clone, Copy)]
pub enum Block {
    Paragraph,
    Heading,
    /// A line of a code block of Rust that is run or at least compiled.
    Rust,
    Code,
    Other,
}

/// What a line is, and what is written in it after the markers of lists and quotes.
pub struct Part<'a> {
    pub block: Block,
    pub text: &'a str,
    /// Of `text` in its line.
    pub at: usize,
    pub quoted: bool,
    /// Whether it is the first line of its block.
    pub first: bool,
    /// The number of the block.
    pub id: u32,
    /// Of a line that goes on with a paragraph: how far it is from where the lists around it are written,
    /// and whether quotes around it are without their `>`.
    pub indent: Option<(usize, usize)>,
    pub lazy_quote: bool,
}

enum Container {
    Quote,
    /// Where the item starts, and how far its text is from there.
    Item(usize, usize),
}

/// The length of the marker of a list item and the blanks behind it.
fn marker(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut k = match b.first() {
        Some(b'-' | b'*' | b'+') => 1,
        Some(b'0'..=b'9') => {
            let d = b.iter().take_while(|c| c.is_ascii_digit()).count();
            if d > 9 || !matches!(b.get(d), Some(b'.' | b')')) {
                return None;
            }
            d + 1
        }
        _ => return None,
    };
    if k == b.len() {
        return Some(k);
    }
    if b[k] != b' ' {
        return None;
    }
    let blanks = b[k..].iter().take_while(|&&c| c == b' ').count();
    k += if blanks > 4 { 1 } else { blanks };
    Some(k)
}

fn fence(s: &str) -> Option<(u8, usize)> {
    let c = *s.as_bytes().first()?;
    let n = s.bytes().take_while(|&x| x == c).count();
    (matches!(c, b'`' | b'~') && n >= 3 && !(c == b'`' && s[n..].contains('`'))).then_some((c, n))
}

/// Whether code of this language is Rust that is compiled.
fn is_rust(lang: &str) -> bool {
    lang.split([',', ' ', '\t']).all(|w| matches!(w, "" | "rust" | "no_run" | "should_panic" | "test_harness" | "standalone_crate") || w.starts_with("edition"))
}

fn heading(s: &str) -> bool {
    let n = s.bytes().take_while(|&c| c == b'#').count();
    (1..=6).contains(&n) && matches!(s.as_bytes().get(n), None | Some(b' '))
}

fn rule(s: &str) -> bool {
    let c = s.bytes().next().unwrap_or(0);
    matches!(c, b'-' | b'*' | b'_') && s.bytes().all(|x| x == c || x == b' ') && s.bytes().filter(|&x| x == c).count() >= 3
}

pub fn parts<'a>(lines: &[Line<'a>]) -> Vec<Part<'a>> {
    let mut out: Vec<Part<'a>> = vec![];
    let mut open: Vec<Container> = vec![];
    let mut code: Option<((u8, usize), Block)> = None;
    let mut paragraph = false;
    let mut html = false;
    let mut id = 0;
    for line in lines {
        let full = line.text;
        let mut rest = full.trim_start();
        let mut col = full.len() - rest.len();
        let part = |block, rest: &'a str, col, quoted, first, id| Part { block, text: rest, at: col, quoted, first, id, indent: None, lazy_quote: false };
        let quotes = open.iter().filter(|c| matches!(c, Container::Quote)).count();
        if let Some((f, kind)) = code {
            let mut inner = rest;
            for _ in 0..quotes {
                inner = inner.strip_prefix('>').map_or(inner, str::trim_start);
            }
            if fence(inner).is_some_and(|g| g.0 == f.0 && g.1 >= f.1 && inner.trim_end_matches(g.0 as char).is_empty()) {
                code = None;
                out.push(part(Block::Other, "", col, quotes > 0, true, id));
            } else {
                out.push(part(kind, full, 0, quotes > 0, false, id));
            }
            continue;
        }
        if rest.is_empty() {
            (paragraph, html) = (false, false);
            open.retain(|c| !matches!(c, Container::Quote));
            out.push(part(Block::Other, "", col, false, true, id));
            continue;
        }
        // What starts as HTML stays so up to an empty line.
        if html
            || !paragraph
                && rest.len() > 1
                && rest.starts_with('<')
                && rest[1..].starts_with(|c: char| c == '!' || c == '/' || c.is_ascii_alphabetic())
                && !rest.contains("://")
                && !rest.starts_with("<code>")
        {
            html = true;
            out.push(part(Block::Other, "", col, false, true, id));
            continue;
        }
        // The quotes that go on.
        let mut seen = 0;
        while rest.starts_with('>') {
            let after = rest[1..].trim_start();
            col += rest.len() - after.len();
            rest = after;
            seen += 1;
        }
        let starts = marker(rest).is_some_and(|k| k < rest.len() || !paragraph)
            && !rule(rest)
            && !(paragraph
                && rest.as_bytes()[0].is_ascii_digit()
                && !rest.starts_with("1.")
                && !rest.starts_with("1)")
                && !open.iter().any(|c| matches!(c, Container::Item(..))));
        let breaks = starts || heading(rest) || fence(rest).is_some() || rest.starts_with('<') || rule(rest) || rest.starts_with('|') || seen > quotes;
        if paragraph && !breaks {
            // An item starts where what it is in does, so that its indentation is where its text starts.
            let lists = open.iter().rev().find_map(|c| if let Container::Item(at, w) = c { Some(at + w) } else { None }).unwrap_or(0);
            // Setext underlines make a heading of the paragraph.
            if (rest.bytes().all(|c| c == b'=') || rest.bytes().all(|c| c == b'-')) && seen == quotes {
                for p in out.iter_mut().rev().take_while(|p| p.id == id) {
                    p.block = Block::Heading;
                }
                paragraph = false;
                out.push(part(Block::Other, "", col, seen > 0, true, id));
                continue;
            }
            let mut p = part(Block::Paragraph, rest, col, quotes > 0, false, id);
            p.lazy_quote = seen < quotes;
            if !p.lazy_quote && !(seen > 0 && quotes > 0) {
                p.indent = (!full.starts_with('\t') && !open.is_empty()).then_some((full.len() - full.trim_start_matches(' ').len(), lists));
            }
            out.push(p);
            continue;
        }
        // A new block: what does it stay in?
        if seen == 0 {
            open.retain(|c| !matches!(c, Container::Quote));
        }
        open.retain(|c| match c {
            Container::Item(at, w) => col >= at + w || (starts && col > *at),
            Container::Quote => true,
        });
        let have = open.iter().filter(|c| matches!(c, Container::Quote)).count();
        (have..seen).for_each(|_| open.push(Container::Quote));
        id += 1;
        paragraph = false;
        if starts {
            // `- - a` starts two lists.
            while let Some(k) = marker(rest).filter(|_| !rule(rest)) {
                open.push(Container::Item(col, k));
                col += k;
                rest = &rest[k..];
            }
        }
        let quoted = open.iter().any(|c| matches!(c, Container::Quote));
        let in_list = open.iter().any(|c| matches!(c, Container::Item(..)));
        if let Some(f) = fence(rest) {
            let lang = rest[f.1..].trim();
            code = Some((f, if is_rust(lang) { Block::Rust } else { Block::Code }));
            out.push(part(Block::Other, "", col, quoted, true, id));
        } else if heading(rest) {
            let t = rest.trim_start_matches('#').trim_start();
            col += rest.len() - t.len();
            out.push(part(Block::Heading, t.trim_end_matches(['#', ' ']), col, quoted, true, id));
        } else if col >= 4 && !in_list && !quoted && out.last().is_none_or(|p| p.text.is_empty() || p.block == Block::Rust) {
            out.push(part(Block::Rust, full, 0, quoted, false, id));
        } else if rule(rest) || rest.starts_with('<') || link_definition(rest) {
            out.push(part(Block::Other, rest, col, quoted, true, id));
        } else {
            paragraph = !rest.is_empty();
            out.push(part(Block::Paragraph, rest, col, quoted, true, id));
        }
    }
    out
}

/// `[name]: target`
fn link_definition(s: &str) -> bool {
    s.starts_with('[') && !s.starts_with("[^") && s.find(']').is_some_and(|k| s[k + 1..].starts_with(':'))
}
