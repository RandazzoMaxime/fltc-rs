//! Cuts the tokens of a file or of braces into items, without a parser: enough to tell which item of a
//! changed file stands for which one before.

use ftl_syntax::lex::{DOC, IDENT, Names, Tokens, kw};

#[derive(Clone, Copy)]
pub struct Item {
    /// The first token, with attributes, and the one after the last.
    pub from: usize,
    pub to: usize,
    /// The word that says what it is, such as `kw::fn_`; 0 if there is none, as for a macro call.
    pub word: u32,
    /// The token after the word, which is the name of most items.
    pub name: usize,
    /// The `{` of its body, if it ends with one.
    pub open: usize,
}

/// The items between two tokens.
pub fn split(t: &Tokens, from: usize, to: usize) -> Vec<Item> {
    let mut out = vec![];
    let mut at = from;
    while at < to {
        let item = one(t, at, to);
        at = item.to;
        out.push(item);
    }
    out
}

fn one(t: &Tokens, from: usize, to: usize) -> Item {
    let close = |k: usize| t.data[k] as usize;
    let mut k = from;
    // Attributes; one for what is around the items is an item of its own.
    loop {
        let inner = k < to && (t.kind[k] == DOC && t.data[k] == 1 || t.kind[k] == b'#' && t.kind[k + 1] == b'!');
        if inner {
            let end = if t.kind[k] == DOC { k + 1 } else { close(k + 2) + 1 };
            if k == from {
                return Item { from, to: end, word: 0, name: from, open: 0 };
            }
        }
        match t.kind[k] {
            DOC => k += 1,
            b'#' if t.kind[k + 1] == b'[' => k = close(k + 1) + 1,
            _ => break,
        }
        if k >= to {
            return Item { from, to, word: 0, name: from, open: 0 };
        }
    }
    // What comes before the word.
    let is = |k: usize, w: u32| k < to && t.kind[k] == IDENT && t.data[k] == w;
    let (mut word, mut name) = (0, k);
    while k < to && t.kind[k] == IDENT {
        let w = t.data[k];
        if w == kw::pub_ {
            k += 1;
            if t.kind[k] == b'(' {
                k = close(k) + 1;
            }
            continue;
        }
        let qualifier = w == kw::unsafe_
            || w == kw::async_
            || w == kw::default_
            || w == kw::const_ && [kw::fn_, kw::unsafe_, kw::async_, kw::extern_].iter().any(|&w| is(k + 1, w))
            || w == kw::extern_ && t.kind[k + 1] != b'{' && !is(k + 1, kw::crate_) && t.kind[k + 2] != b'{';
        if qualifier {
            k += 1 + (w == kw::extern_ && t.kind[k + 1] == ftl_syntax::lex::TEXT) as usize;
            continue;
        }
        const WORDS: [u32; 12] =
            [kw::fn_, kw::struct_, kw::union_, kw::enum_, kw::trait_, kw::impl_, kw::mod_, kw::use_, kw::const_, kw::static_, kw::type_, kw::extern_];
        if WORDS.contains(&w) {
            (word, name) = (w, k + 1);
        }
        break;
    }
    let ends_later = [kw::use_, kw::const_, kw::static_, kw::type_].contains(&word);
    while k < to {
        match t.kind[k] {
            b'(' | b'[' => k = close(k) + 1,
            b'{' => {
                let (open, mut end) = (k, close(k) + 1);
                if !ends_later {
                    while end < to && t.kind[end] == b';' {
                        end += 1;
                    }
                    return Item { from, to: end, word, name, open };
                }
                k = end;
            }
            b';' => {
                let mut end = k + 1;
                while end < to && t.kind[end] == b';' {
                    end += 1;
                }
                return Item { from, to: end, word, name, open: 0 };
            }
            _ => k += 1,
        }
    }
    Item { from, to, word, name, open: 0 }
}

impl Item {
    /// What tells it apart from others: the word, and the name or the whole header.
    pub fn key(&self, t: &Tokens, text: &str, names: &Names) -> (u32, String) {
        let of = |k: usize| match t.kind[k] {
            IDENT => names.get(t.data[k]).to_string(),
            ftl_syntax::lex::NUMBER | ftl_syntax::lex::TEXT => crate::rules::text_of(text, t.start[k]).to_string(),
            k => (k as char).to_string(),
        };
        let named = [kw::fn_, kw::struct_, kw::union_, kw::enum_, kw::trait_, kw::mod_, kw::const_, kw::static_, kw::type_];
        if named.contains(&self.word) {
            return (self.word, of(self.name));
        }
        let end = if (self.word == kw::impl_ || self.word == kw::extern_) && self.open != 0 { self.open } else { self.to };
        (self.word, (self.from..end).map(of).collect::<Vec<_>>().join(" "))
    }
}
