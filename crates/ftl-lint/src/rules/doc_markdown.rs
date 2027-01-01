//! Words of documentation that are code, and how links are written.

use crate::docs::{Block, Line, Part};
use crate::{Cx, Group, Lint, NOWHERE, lint};

pub static MARKDOWN: Lint = lint("clippy::doc_markdown", Group::Pedantic);
pub static QUOTES: Lint = lint("clippy::doc_link_with_quotes", Group::Pedantic);

// They are run with the other lints about documentation.
pub static RULES: &[crate::Rule] = &[];

/// `DEFAULT_DOC_VALID_IDENTS` of clippy.
const VALID: &str = "KiB MiB GiB TiB PiB EiB MHz GHz THz AccessKit CoAP CoreFoundation CoreGraphics CoreText DevOps Direct2D Direct3D \
DirectWrite DirectX ECMAScript GPLv2 GPLv3 GitHub GitLab IPv4 IPv6 InfiniBand RoCE ClojureScript CoffeeScript JavaScript PostScript \
PureScript TypeScript PowerPC PowerShell WebAssembly NaN NaNs OAuth GraphQL SQLite MySQL PostgreSQL MariaDB MongoDB OCaml OpenAL \
OpenDNS OpenGL OpenMP OpenSSH OpenSSL OpenStreetMap OpenTelemetry OpenType WebAuthn WebGL WebGL2 WebGPU WebRTC WebSocket \
WebTransport WebP OpenExr YCbCr sRGB TensorFlow TrueType iOS macOS FreeBSD NetBSD OpenBSD NixOS TeX LaTeX BibTeX BibLaTeX MinGW \
CamelCase x86_64 CommonMark IntelliJ";

/// The text of a block, with where each of its lines is.
struct Text {
    text: String,
    /// The start of each line in `text`, its place in the source, and whether it is quoted.
    lines: Vec<(usize, u32, bool)>,
}

impl Text {
    fn pos(&self, at: usize) -> (u32, bool) {
        let k = self.lines.partition_point(|l| l.0 <= at) - 1;
        (self.lines[k].1 + (at - self.lines[k].0) as u32, self.lines[k].2)
    }
}

/// Checks the paragraphs and headings of the documentation of one item.
pub fn check(cx: &mut Cx, level_at: (u32, u32), lines: &[Line], parts: &[Part]) {
    // `[name]: https://..`, by which links to other sites are written.
    let outside: Vec<String> = parts
        .iter()
        .filter_map(|p| {
            let (name, target) = p.text.strip_prefix('[')?.split_once("]:")?;
            target.trim_start().trim_start_matches('<').starts_with("http").then(|| name.to_lowercase())
        })
        .collect();
    let mut k = 0;
    while k < parts.len() {
        let id = parts[k].id;
        let mut t = Text { text: String::new(), lines: vec![] };
        while let Some(p) = parts.get(k).filter(|p| p.id == id) {
            if matches!(p.block, Block::Paragraph | Block::Heading) {
                t.lines.push((t.text.len(), lines[k].pos + p.at as u32, p.quoted));
                t.text.push_str(p.text);
                t.text.push('\n');
            }
            k += 1;
        }
        if !t.lines.is_empty() {
            block(cx, level_at, &t, &outside);
        }
    }
}

fn block(cx: &mut Cx, level_at: (u32, u32), t: &Text, outside: &[String]) {
    let b = t.text.as_bytes();
    let mut words: Vec<(usize, usize, i32, i32)> = vec![];
    let (mut from, mut k) = (0, 0);
    let (mut code, mut quote) = (0, 0);
    macro_rules! cut {
        ($to:expr, $next:expr) => {{
            if $to > from {
                words.push((from, $to, code, quote));
            }
            k = $next;
            from = k;
        }};
    }
    while k < b.len() {
        match b[k] {
            b'\\' if b.get(k + 1).is_some_and(u8::is_ascii_punctuation) => {
                cut!(k, k + 1);
                k += 1;
            }
            b'`' => {
                let n = b[k..].iter().take_while(|&&c| c == b'`').count();
                let mut j = k + n;
                let mut close = None;
                while j < b.len() {
                    let m = b[j..].iter().take_while(|&&c| c == b'`').count();
                    if m == n {
                        close = Some(j + m);
                        break;
                    }
                    j += m.max(1);
                }
                let Some(end) = close else {
                    let at = (u32::MAX, t.lines[0].1);
                    let help = "help: a backtick may be missing a pair";
                    cx.emit_shown(&MARKDOWN, level_at, at, "backticks are unbalanced", vec![(NOWHERE, help.into())]);
                    return;
                };
                cut!(k, end);
            }
            b'<' => {
                let tag = &t.text[k + 1..];
                let named = tag.trim_start_matches('/').starts_with(|c: char| c.is_ascii_alphabetic()) || tag.starts_with("!--");
                match tag.find('>').filter(|_| named) {
                    Some(end) => {
                        let inner = &tag[..end];
                        code += i32::from(inner.starts_with("code")) - i32::from(inner.starts_with("/code"));
                        quote += i32::from(inner.starts_with("blockquote") || inner == "q") - i32::from(inner.starts_with("/blockquote") || inner == "/q");
                        cut!(k, k + end + 2);
                    }
                    None => k += 1,
                }
            }
            b'[' => {
                let Some(close) = matching(b, k, b'[', b']') else {
                    cut!(k, k + 1);
                    continue;
                };
                if b.get(k + 1) == Some(&b'^') {
                    cut!(k, close + 1);
                    continue;
                }
                let label = t.text[k + 1..close].trim();
                if label.len() > 1 && (label.starts_with('"') && label.ends_with('"') || label.starts_with('\'') && label.ends_with('\'')) {
                    let at = (u32::MAX, t.pos(k + 1).0);
                    cx.emit_shown(&QUOTES, level_at, at, "possible intra-doc link using quotes instead of backticks", vec![]);
                }
                let url = &t.text[close + 1..];
                // What a link to another site shows is not looked at.
                let reference = url.strip_prefix('[').and_then(|r| r.split_once(']')).map(|r| r.0).filter(|r| !r.is_empty());
                if url.starts_with("(http://") || url.starts_with("(https://") {
                    let end = matching(b, close + 1, b'(', b')').unwrap_or(close);
                    cut!(k, end + 1);
                } else if !url.starts_with('(') && outside.contains(&reference.unwrap_or(label).to_lowercase()) {
                    let end = if url.starts_with('[') { matching(b, close + 1, b'[', b']').unwrap_or(close) } else { close };
                    cut!(k, end + 1);
                } else {
                    cut!(k, k + 1);
                }
            }
            b']' => {
                let end = match b.get(k + 1) {
                    Some(b'(') => matching(b, k + 1, b'(', b')'),
                    Some(b'[') => matching(b, k + 1, b'[', b']'),
                    _ => None,
                };
                cut!(k, end.unwrap_or(k) + 1);
            }
            _ => k += 1,
        }
    }
    if b.len() > from {
        words.push((from, b.len(), code, quote));
    }
    for (from, to, code, quote) in words {
        for orig in t.text[from..to].split(|c: char| c.is_whitespace() || c == '\'') {
            word(cx, level_at, t, orig, code > 0 || quote > 0);
        }
    }
}

fn matching(b: &[u8], from: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0;
    for (k, &c) in b.iter().enumerate().skip(from) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

fn word(cx: &mut Cx, level_at: (u32, u32), t: &Text, orig: &str, in_code: bool) {
    let trim = |c: char| !c.is_alphanumeric() && c != ':';
    let mut word = orig.trim_end_matches(trim);
    if let Some(with) = orig.get(..word.len() + 2).filter(|w| w.ends_with("()")) {
        word = with;
    }
    let len = word.len();
    word = word.trim_start_matches(trim);
    if word.starts_with(':') && !word.starts_with("::") {
        word = word.trim_start_matches(':');
    }
    if word.ends_with(':') && !word.ends_with("::") {
        word = word.trim_end_matches(':');
    }
    if word.chars().all(|c| c == ':') || valid(cx, word) {
        return;
    }
    let skipped = len - word.len();
    let mut open = word.matches('(').count().saturating_sub(word.matches(')').count());
    while open > 0
        && let Some(more) = orig.get(skipped..=word.len() + skipped).filter(|w| w.ends_with(')'))
    {
        word = more;
        open -= 1;
    }
    let at = word.as_ptr() as usize - t.text.as_ptr() as usize;
    let (pos, quoted) = t.pos(at);
    let at = (u32::MAX, pos);
    let url = word.split_once(":/").is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if url {
        let help = format!("help: try: `<{word}>`");
        cx.emit_shown(&MARKDOWN, level_at, at, "you should put bare URLs between `<`/`>` or make a proper Markdown link", vec![(NOWHERE, help)]);
        return;
    }
    let underscore = word != "_" && word.contains('_');
    if in_code || quoted || underscore && word != "-" && word.contains('-') {
        return;
    }
    if underscore || word.contains("::") || is_camel_case(word) || word.ends_with("()") {
        cx.emit_shown(&MARKDOWN, level_at, at, "item in documentation is missing backticks", vec![(NOWHERE, format!("help: try: `` `{word}` ``"))]);
    }
}

fn valid(cx: &Cx, word: &str) -> bool {
    let own = &cx.settings.doc_valid_idents;
    let defaults = own.is_empty() || own.iter().any(|w| w == "..");
    own.iter().any(|w| w == word) || defaults && VALID.split_whitespace().any(|w| w == word)
}

/// At least two capitals and a small letter, but not the plural of an abbreviation.
fn is_camel_case(s: &str) -> bool {
    if s.starts_with(|c: char| c.is_ascii_digit() || c.is_ascii_lowercase()) {
        return false;
    }
    let capitals = |p: &&str| p.chars().all(|c| c.is_ascii_uppercase());
    let s = if let Some(p) = s.strip_suffix("es").filter(capitals).filter(|p| p.ends_with(['S', 'X'])) {
        p
    } else if let Some(p) = s.strip_suffix("ified").filter(capitals) {
        p
    } else {
        s.strip_suffix('s').unwrap_or(s)
    };
    s.chars().all(char::is_alphanumeric) && s.chars().filter(|c| c.is_uppercase()).count() > 1 && s.chars().any(char::is_lowercase)
}
