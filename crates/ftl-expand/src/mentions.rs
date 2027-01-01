//! Where the program names something: what may depend on an item that changed, came or went. Code that
//! does not write a name cannot mean the item of that name.

use std::collections::HashMap;

use ftl_syntax::Kind;
use ftl_syntax::lex::{IDENT, TEXT, Tokens, kw};

use crate::Session;
use crate::rules::text_of;

/// What a patch has added to trees, and what of them no longer counts.
#[derive(Default)]
pub struct Scan {
    /// The first of the trees that are new, and the first new token of each old one that grew.
    pub new_asts: u32,
    pub new_from: HashMap<u32, usize>,
    /// Ranges of tokens whose code is gone: old bodies and items.
    pub dead: Vec<(u32, usize, usize)>,
    /// Trees that are no part of the program.
    pub skip: Vec<u32>,
}

#[derive(Clone, Copy)]
pub struct Mentions {
    pub name: u32,
    /// Of an impl: only `.name` and `::name` can mean it.
    pub member: bool,
    /// A function with another signature: it may be imported under its own name.
    pub signed: bool,
    /// Whether what the patch added counts.
    pub with_new: bool,
}

impl Session {
    /// The functions, by tree and node, whose bodies name something. An error if it is named elsewhere.
    pub fn mentions(&self, scan: &Scan, what: &Mentions, crates: &[usize]) -> Result<Vec<(u32, u32)>, String> {
        let name = self.names.get(what.name).to_string();
        let spelled = |n: &str| self.names.find(n.as_bytes());
        let raw = if let Some(n) = name.strip_prefix("r#") { spelled(n) } else { spelled(&format!("r#{name}")) };
        // What a format string takes from around it.
        let captured = [format!("{{{name}}}"), format!("{{{name}:"), format!("{name}$")];
        let mut callers: HashMap<u32, (u32, u32)> = HashMap::new();
        for (&at, &b) in &self.inside {
            callers.insert(b, at);
        }
        // The tree of `mod x;` is found the same way, but no macro wrote it.
        self.file_trees.iter().for_each(|f| _ = callers.remove(&f.0));
        let mut bodies: HashMap<u32, Vec<(usize, usize, u32)>> = HashMap::new();
        let mut out = vec![];
        let new = scan.new_asts..self.asts.len() as u32;
        let trees = crates.iter().flat_map(|&k| self.crates[k].asts.clone()).filter(|&a| a < scan.new_asts).chain(new);
        for a in trees.filter(|a| !scan.skip.contains(a)) {
            let t = &self.asts[a as usize].tokens;
            for k in 0..t.len() {
                let named = match t.kind[k] {
                    IDENT => t.data[k] == what.name || Some(t.data[k]) == raw,
                    TEXT if !what.member => {
                        let s = text_of(&self.text, t.start[k]);
                        s.contains('{') && captured.iter().any(|c| s.contains(c.as_str()))
                    }
                    _ => false,
                };
                if !named {
                    continue;
                }
                let is = |k: usize, c: u8| k < t.len() && t.kind[k] == c;
                if t.kind[k] == IDENT {
                    let is_word = |w: u32| k > 0 && t.kind[k - 1] == IDENT && t.data[k - 1] == w;
                    let dot = k > 0 && is(k - 1, b'.') && !(k > 1 && is(k - 2, b'.'));
                    let path = k > 1 && is(k - 1, b':') && is(k - 2, b':');
                    // The name of a field, or of a binding with its type.
                    let labels = is(k + 1, b':') && !is(k + 2, b':');
                    if is_word(kw::fn_) || if what.member { !(dot || path) } else { dot || labels } {
                        continue;
                    }
                }
                // Where it counts: here, or where the macro is that wrote it.
                let (mut a, mut k) = (a, k);
                loop {
                    let is_new = a >= scan.new_asts || scan.new_from.get(&a).is_some_and(|&n| k >= n);
                    let gone = scan.dead.iter().any(|d| d.0 == a && (d.1..d.2).contains(&k)) || a < scan.new_asts && self.is_dead(a, k as u32);
                    if gone || is_new && !what.with_new {
                        break;
                    }
                    let found = bodies.entry(a).or_insert_with(|| self.bodies(a)).iter().filter(|b| (b.0..b.1).contains(&k)).min_by_key(|b| b.1 - b.0);
                    if let Some(&(from, _, node)) = found {
                        if in_local_value(&self.asts[a as usize].tokens, from, k) {
                            return Err(format!("`{name}` is in a constant in a body"));
                        }
                        out.push((a, node));
                        break;
                    }
                    if what.signed && self.is_import(a, k) {
                        break;
                    }
                    if let Some(&(from, node)) = callers.get(&a) {
                        k = self.asts[from as usize].nodes[node as usize].tok as usize;
                        a = from;
                        continue;
                    }
                    let (at, from) = self.place(a, k as u32);
                    return Err(format!("`{name}` is named outside of a function, at {at}{from}"));
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// The tokens of each function body of a tree, with the function's node.
    pub(crate) fn bodies(&self, a: u32) -> Vec<(usize, usize, u32)> {
        let ast = &self.asts[a as usize];
        let one = |x: usize| {
            let body = ast.list(ast.nodes[x].a)[4] as usize;
            let tok = ast.nodes.get(body).filter(|_| body != 0)?.tok as usize;
            (ast.tokens.kind[tok] == b'{').then(|| (tok, ast.tokens.data[tok] as usize, x as u32))
        };
        (0..ast.nodes.len()).filter(|&x| ast.nodes[x].kind == Kind::Fn).filter_map(one).collect()
    }

    /// Whether a name is in a `use` that does not rename it.
    fn is_import(&self, a: u32, k: usize) -> bool {
        let t = &self.asts[a as usize].tokens;
        if t.kind[k + 1] == IDENT {
            return false;
        }
        t.kind[..k]
            .iter()
            .zip(&t.data[..k])
            .rev()
            .take_while(|(c, _)| matches!(**c, IDENT | b':' | b'{' | b'}' | b',' | b'*'))
            .any(|(c, d)| *c == IDENT && *d == kw::use_)
    }
}

/// Whether a token is in the value of a `const` or `static` in the body that begins at `from`. Such an item
/// is not typed again with the body around it.
pub(crate) fn in_local_value(t: &Tokens, from: usize, k: usize) -> bool {
    (from..k).any(|j| {
        // Not `*const T`, `const { .. }` or `<const N: usize>` of a local function, which only asks more.
        let item = t.kind[j] == IDENT && matches!(t.data[j], kw::const_ | kw::static_) && t.kind[j - 1] != b'*' && t.kind[j + 1] == IDENT;
        item && {
            let mut end = j + 1;
            while end < t.len() && !matches!(t.kind[end], b';' | b'}' | b')' | b'>') {
                end = if matches!(t.kind[end], b'(' | b'[' | b'{') { t.data[end] as usize + 1 } else { end + 1 };
            }
            k < end
        }
    })
}
