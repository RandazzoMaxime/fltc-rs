//! Where a node starts and ends in its file, for the underlines in messages about it.

use ftl_syntax::lex::{IDENT, LIFETIME, NUMBER, TEXT};
use ftl_syntax::{Ast, Kind as K};

use crate::{BY_TOKEN, Session};

/// The last of the main tokens of a node and of what is in it.
fn last_token(ast: &Ast, x: u32) -> u32 {
    let (mut last, mut left) = (0, vec![x]);
    while let Some(x) = left.pop() {
        let n = ast.nodes[x as usize];
        last = last.max(n.tok);
        let list = |at: u32| if at == 0 { &[][..] } else { ast.list(at) };
        match n.kind {
            K::Call => {
                left.push(n.a);
                left.extend(list(n.b));
            }
            K::Method => {
                left.push(n.a);
                if let [segment, args] = list(n.b)[..] {
                    left.push(segment);
                    left.extend(list(args));
                }
            }
            K::Match => {
                left.push(n.a);
                left.extend(list(n.b));
            }
            K::StructExpr | K::StructPat | K::CallPat => {
                left.push(n.a);
                left.extend(list(n.b));
            }
            // The last of their parts is a label, which is a token and no node.
            K::While => left.extend(&list(n.a)[..2]),
            K::For => left.extend(&list(n.a)[..3]),
            K::Path | K::TupleExpr | K::ArrayExpr | K::Block | K::If | K::Let | K::Arm | K::TuplePat | K::SlicePat | K::Or => left.extend(list(n.a)),
            K::Closure => left.extend(list(n.a).get(2)),
            K::FieldOf
            | K::Try
            | K::Await
            | K::Neg
            | K::Not
            | K::Deref
            | K::RawConst
            | K::RawMut
            | K::Cast
            | K::Paren
            | K::Semi
            | K::Loop
            | K::Return
            | K::Break
            | K::Ref
            | K::RefMut
            | K::FieldInit
            | K::Base
            | K::Bind
            | K::FieldPat
            | K::RefPat
            | K::RefMutPat => left.push(n.a),
            K::With => left.push(n.b),
            K::Index | K::Repeat | K::LetCond | K::Range | K::RangeInclusive | K::Assign | K::AssignOp => left.extend([n.a, n.b]),
            K::Mul
            | K::Div
            | K::Rem
            | K::Add
            | K::Sub
            | K::Shl
            | K::Shr
            | K::BitAnd
            | K::BitXor
            | K::BitOr
            | K::Eq
            | K::Ne
            | K::Lt
            | K::Gt
            | K::Le
            | K::Ge
            | K::And
            | K::LogicOr => left.extend([n.a, n.b]),
            _ => {}
        }
        left.retain(|&y| y != 0);
    }
    last
}

/// How many bytes the token at the start of `text` has.
fn length(kind: u8, text: &str) -> usize {
    let word = |from: usize| text[from..].find(|c: char| c != '_' && !c.is_alphanumeric()).map_or(text.len(), |k| from + k);
    let quoted = |q: u8| {
        let b = text.as_bytes();
        let mut k = text.find(q as char).map_or(text.len(), |k| k + 1);
        while k < b.len() && b[k] != q {
            k += if b[k] == b'\\' { 2 } else { 1 };
        }
        (k + 1).min(text.len())
    };
    match kind {
        IDENT if text.starts_with("r#") => word(2),
        IDENT => word(0),
        NUMBER => number(text),
        LIFETIME => word(1),
        TEXT if text.starts_with('\'') || text.starts_with("b'") => quoted(b'\''),
        TEXT if text.starts_with('r') || text.starts_with("br") || text.starts_with("cr") => {
            let marks = text.find('"').map_or(0, |k| text[..k].matches('#').count());
            let end = format!("\"{}", "#".repeat(marks));
            let from = text.find('"').map_or(text.len(), |k| k + 1);
            text[from..].find(&end).map_or(text.len(), |k| from + k + end.len())
        }
        TEXT => quoted(b'"'),
        _ => text.chars().next().map_or(0, char::len_utf8),
    }
}

/// Which token starts `text`, as far as its length needs to be known.
/// Digits, with the fraction and the exponent that a float has.
fn number(text: &str) -> usize {
    let b = text.as_bytes();
    let decimal = !text.starts_with("0x") && !text.starts_with("0o") && !text.starts_with("0b");
    let (mut k, mut point) = (0, false);
    while k < b.len() {
        let next = b.get(k + 1).copied().unwrap_or(b' ');
        match b[k] {
            b'e' | b'E' if decimal && matches!(next, b'+' | b'-') => k += 2,
            c if c == b'_' || c.is_ascii_alphanumeric() => k += 1,
            // `1..2` and `1.max(2)` are not fractions, `1.` is one.
            b'.' if decimal && !point && next != b'.' && next != b'_' && !next.is_ascii_alphabetic() => {
                point = true;
                k += 1;
            }
            _ => break,
        }
    }
    k
}

fn kind_of(text: &str) -> u8 {
    let mut c = text.chars();
    match (c.next().unwrap_or(' '), c.next().unwrap_or(' ')) {
        ('"', _) | ('b' | 'c', '"') | ('b', '\'') | ('r' | 'b' | 'c', '#') | ('r', '"') => TEXT,
        ('b' | 'c', 'r') if matches!(c.next(), Some('"' | '#')) => TEXT,
        // `'a'` or `'a`
        ('\'', x) => {
            if c.next() == Some('\'') || x == '\\' {
                TEXT
            } else {
                LIFETIME
            }
        }
        (x, _) if x.is_ascii_digit() => NUMBER,
        (x, _) if x == '_' || x.is_alphabetic() => IDENT,
        _ => b'.',
    }
}

impl Session {
    /// Whether a macro wrote the tree: not that of a file.
    pub fn from_macro(&self, a: u32) -> bool {
        let call = self.outside.get(&a).is_some_and(|&(b, y)| self.asts[b as usize].nodes[y as usize].kind != K::Mod);
        call && !self.from_files.contains(&a)
    }
    /// The crate of the macro that wrote a tree, unless a derive did.
    pub fn macro_crate(&self, a: u32) -> Option<&str> {
        let id = *self.made_by.get(a as usize).filter(|&&id| id < crate::DERIVED)?;
        Some(&self.crates[self.macros[id as usize].krate as usize].unit.name)
    }
    /// A token as it is written.
    pub fn token_text(&self, a: u32, tok: u32) -> &str {
        let at = self.asts[a as usize].tokens.start[tok as usize] as usize;
        let s = self.text.get(at..).unwrap_or("");
        &s[..length(kind_of(s), s).min(s.len())]
    }
    /// The file of a node, or of a place in the text (`u32::MAX`), as messages name it, and the line and column where it starts and where it
    /// ends, behind its last character. A call of a method starts at its name, or `with_receiver` before that.
    pub fn extent(&self, a: u32, x: u32, with_receiver: bool) -> (String, [u32; 4]) {
        if a == u32::MAX {
            return self.stretch(x, x);
        }
        let ast = &self.asts[a as usize];
        let mut first = x;
        if with_receiver && x & BY_TOKEN == 0 && !self.from_macro(a) {
            while ast.nodes[first as usize].kind == K::Method {
                first = ast.nodes[first as usize].a;
            }
        }
        let from = self.written_at(a, first);
        let t = &ast.tokens;
        let mut at = from;
        // What a macro wrote is shown as the call of the macro.
        if !self.from_macro(a) && x & BY_TOKEN == 0 {
            let mut last = last_token(ast, x) as usize;
            if let Some(first) = t.start.iter().position(|&s| s == from) {
                // Brackets that open in it close in it.
                let mut k = first;
                while k <= last {
                    if matches!(t.kind[k], b'(' | b'[' | b'{') {
                        last = last.max(t.data[k] as usize);
                    }
                    k += 1;
                }
            }
            at = t.start[last].max(from);
        }
        self.stretch(from, at)
    }
    /// From a place in the text to the end of the token at another one.
    fn stretch(&self, from: u32, at: u32) -> (String, [u32; 4]) {
        let end = at + self.text.get(at as usize..).map_or(1, |s| length(kind_of(s), s).max(1)) as u32;
        let (k, line, column) = self.position(from);
        let (_, end_line, end_column) = self.position(end);
        (self.files.get(k).map_or("?".into(), |f| self.shown(&f.1)), [line, column, end_line, end_column])
    }
}
