//! Gives a struct the fields of a new one, and derives its traits again. The impls that come out have to
//! differ from the old ones in bodies only, and all their functions are typed again.

use ftl_syntax::Kind;
use ftl_syntax::lex::{IDENT, kw};

use crate::diff::{Change, Diff};
use crate::mentions::Scan;
use crate::patch::Patched;
use crate::{Found, Session, Wanted};

/// A struct with other fields.
pub struct Reshaped {
    pub tree: u32,
    pub node: u32,
    /// The node of the fields that it had.
    pub old: u32,
    /// The names of those that came, went, or are other ones now.
    pub(crate) fields: Vec<u32>,
    pub(crate) name: u32,
    /// For an enum, the names of the variants that it had; `old` is then their list.
    pub(crate) variants: Vec<u32>,
    pub(crate) crates: Vec<usize>,
}

impl Session {
    /// The tokens of each field, by its name.
    fn field_tokens(&self, a: u32, fields: u32) -> Vec<(u32, Vec<(u8, u32)>)> {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let mut at = ast.nodes[fields as usize].tok as usize + 1;
        let end = t.data[at - 1] as usize;
        let mut out = vec![];
        while at < end {
            // One field: up to a `,` that is not in brackets.
            let (from, mut depth, mut name) = (at, 0i32, 0);
            while at < end && !(depth == 0 && t.kind[at] == b',') {
                match t.kind[at] {
                    b'<' => depth += 1,
                    b'>' if t.kind[at - 1] != b'-' => depth -= 1,
                    b'#' if t.kind[at + 1] == b'[' => at = t.data[at + 1] as usize,
                    b'(' | b'[' | b'{' => at = t.data[at] as usize,
                    b':' if name == 0 && depth == 0 && t.kind[at - 1] == IDENT => name = t.data[at - 1],
                    _ => {}
                }
                at += 1;
            }
            let said = |k: usize| {
                let data = match t.kind[k] {
                    IDENT => t.data[k],
                    ftl_syntax::lex::NUMBER | ftl_syntax::lex::TEXT => {
                        self.names.find(crate::rules::text_of(&self.text, t.start[k]).as_bytes()).unwrap_or(t.start[k])
                    }
                    _ => 0,
                };
                (t.kind[k], data)
            };
            out.push((name, (from..at).map(said).collect()));
            at += 1;
        }
        out
    }

    /// Gives struct `old` the fields of the one at `new`, and notes what `derive` makes of them now.
    pub(crate) fn refield(&mut self, c: &Change, old: u32, new: u32, modules: &[u32], scan: &mut Scan, out: &mut Patched) -> Result<(), String> {
        let a = c.ast;
        let ast = &self.asts[a as usize];
        let (to, from) = (ast.nodes[old as usize].a as usize, ast.nodes[new as usize].a as usize);
        let (was, is) = (ast.extra[to + 1 + 2], ast.extra[from + 1 + 2]);
        if was == 0 || is == 0 || ast.nodes[was as usize].kind != Kind::Fields || ast.nodes[is as usize].kind != Kind::Fields {
            return Err("a struct without named fields changed".into());
        }
        let name = ast.tokens.data[ast.nodes[old as usize].tok as usize];
        let (before, after) = (self.field_tokens(a, was), self.field_tokens(a, is));
        let differs = |x: &[(u32, Vec<(u8, u32)>)], y: &[(u32, Vec<(u8, u32)>)]| x.iter().filter(|f| !y.contains(f)).map(|f| f.0).collect::<Vec<_>>();
        let mut fields = differs(&before, &after);
        fields.extend(differs(&after, &before));
        fields.sort_unstable();
        fields.dedup();
        let ast = &mut self.asts[a as usize];
        ast.extra[to + 1 + 2] = is;
        ast.nodes[old as usize].tok = ast.nodes[new as usize].tok;
        out.reshaped.push(Reshaped { tree: a, node: old, old: was, fields, name, variants: vec![], crates: self.seen_by(c) });
        self.derive_again(c, old, modules, scan, out)
    }

    /// The name and tokens of each variant in a list.
    fn variant_tokens(&self, a: u32, open: usize) -> Vec<(u32, Vec<(u8, u32)>)> {
        let t = &self.asts[a as usize].tokens;
        let (mut at, end) = (open + 1, t.data[open] as usize);
        let mut out = vec![];
        while at < end {
            let (from, mut name) = (at, 0);
            while at < end && t.kind[at] != b',' {
                match t.kind[at] {
                    b'#' if t.kind[at + 1] == b'[' => at = t.data[at + 1] as usize,
                    b'(' | b'{' => at = t.data[at] as usize,
                    IDENT if name == 0 => name = t.data[at],
                    _ => {}
                }
                at += 1;
            }
            let said = |k: usize| {
                let data = match t.kind[k] {
                    IDENT => t.data[k],
                    ftl_syntax::lex::NUMBER | ftl_syntax::lex::TEXT => {
                        self.names.find(crate::rules::text_of(&self.text, t.start[k]).as_bytes()).unwrap_or(t.start[k])
                    }
                    _ => 0,
                };
                (t.kind[k], data)
            };
            out.push((name, (from..at).map(said).collect()));
            at += 1;
        }
        out
    }

    /// Gives enum `old` the variants of the one at `new`, which has all that it had, as they were, and more.
    pub(crate) fn revariant(&mut self, c: &Change, old: u32, new: u32, modules: &[u32], scan: &mut Scan, out: &mut Patched) -> Result<(), String> {
        let a = c.ast;
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let (to, from) = (ast.nodes[old as usize].a as usize, ast.nodes[new as usize].a as usize);
        let (was, is) = (ast.extra[to + 1 + 2], ast.extra[from + 1 + 2]);
        let open = |node: u32| (ast.nodes[node as usize].tok as usize..t.len()).find(|&k| t.kind[k] == b'{');
        let (Some(p), Some(q)) = (open(old), open(new)) else { return Err("an enum without braces changed".into()) };
        // A number that a variant is given would have to be evaluated again.
        if [p, q].iter().any(|&open| (open..t.data[open] as usize).any(|k| t.kind[k] == b'=')) {
            return Err("an enum with discriminants changed".into());
        }
        let (before, after) = (self.variant_tokens(a, p), self.variant_tokens(a, q));
        // With one variant, a pattern that names it may not fail, and may be in a signature.
        if before.len() < 2 {
            return Err("an enum with less than two variants changed".into());
        }
        let mut left = after.iter();
        if !before.iter().all(|v| left.any(|w| w == v)) {
            return Err("a variant went or is another one".into());
        }
        // One without fields can be cast to its number, by code that does not name it.
        let unit = |l: &[(u32, Vec<(u8, u32)>)]| l.iter().all(|v| !v.1.iter().any(|k| matches!(k.0, b'(' | b'{')));
        if unit(&before) != unit(&after) {
            return Err("an enum has fields now that had none".into());
        }
        // Where a number of a variant can be seen, by a cast or through a pointer, and may be in a
        // constant, those that there were keep theirs: the new ones come last.
        let at = ast.nodes[old as usize].tok as usize;
        let mut attrs = (0..at).rev().take_while(|&k| !matches!(t.kind[k], b'}' | b';'));
        let repr = attrs.any(|k| t.kind[k] == IDENT && t.data[k] == self.words.repr);
        if (unit(&before) || repr) && !after.starts_with(&before) {
            return Err("a variant came before others whose numbers can be seen".into());
        }
        let name = t.data[at];
        let ast = &mut self.asts[a as usize];
        ast.extra[to + 1 + 2] = is;
        ast.nodes[old as usize].tok = ast.nodes[new as usize].tok;
        let variants = before.into_iter().map(|v| v.0).collect();
        out.reshaped.push(Reshaped { tree: a, node: old, old: was, fields: vec![], name, variants, crates: self.seen_by(c) });
        self.derive_again(c, old, modules, scan, out)
    }

    /// Writes what `derive` made of an item anew, and takes the bodies that differ.
    fn derive_again(&mut self, c: &Change, node: u32, modules: &[u32], scan: &mut Scan, out: &mut Patched) -> Result<(), String> {
        let a = c.ast;
        let Some(&was) = self.inside.get(&(a, node)) else { return Ok(()) };
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        // As `find_dead` reads the attributes.
        let with = ast.nodes.iter().position(|n| n.kind == Kind::With && self.bare(a, n.b) == node).ok_or("derived impls of an unknown item")?;
        let (mut traits, mut packed, mut others, mut unknown) = (0, false, vec![], false);
        let w_derive = self.words.derive;
        let w_repr = self.words.repr;
        let w_packed = self.words.packed;
        self.attributes(c.krate, ast, ast.nodes[with].a, |k| {
            let mut k = k;
            while t.kind[k] != b'(' && matches!(t.kind[k + 1], b':' | IDENT) {
                k += 1;
            }
            if t.kind[k] != IDENT || t.kind[k + 1] != b'(' || ![w_repr, w_derive].contains(&t.data[k]) {
                return;
            }
            let inner = k + 2..t.data[k + 1] as usize;
            if t.data[k] == w_repr {
                packed |= inner.clone().any(|p| t.kind[p] == IDENT && t.data[p] == w_packed);
                return;
            }
            let mut p = inner.start;
            while p < inner.end {
                let path = Session::path_at(t, p);
                let end = Session::path_end(t, p).max(p + 1);
                if let Some(&last) = path.last() {
                    let own = crate::derive::TRAITS.iter().position(|x| *x == self.names.get(last));
                    let other = path.len() > 1 || own.is_none() || self.imported(a, last).is_some();
                    match other.then(|| self.find_macro(c.krate, Some(a), &path, crate::Sort::Derive)).flatten() {
                        Some(m) => others.push(m),
                        None => match own {
                            Some(x) => traits |= 1 << x,
                            None => unknown = true,
                        },
                    }
                }
                p = end + 1;
            }
        });
        if unknown || traits == 0 && others.is_empty() {
            return Err("derived impls that cannot be made again".into());
        }
        let found = Found { range: (0, 0), with: with as u32, node, what: Wanted::Derive { traits, packed, others: others.clone() } };
        let place = self.place_in(c.krate, modules);
        let asts = self.asts.len() as u32;
        let now = self.derive(a, (node, traits, packed), &others, &found, &place)?.ok_or("`derive` makes nothing now")?;
        scan.skip.extend(asts..self.asts.len() as u32);
        out.skip.extend(asts..self.asts.len() as u32);
        let tokens = self.asts[now as usize].tokens.clone();
        let diff: Diff = self.compare(was, &tokens, c.krate, 0)?;
        if !diff.changes.is_empty() {
            return Err("derived items came or went".into());
        }
        // All of them see the new fields, also those that are written as before.
        out.retyped.extend(self.bodies(was).into_iter().map(|b| (was, b.2)));
        if !diff.bodies.is_empty() {
            out.grow(self, scan, was);
        }
        for b in diff.bodies {
            scan.dead.push((b.ast, b.old.0, b.old.1));
            self.replace_body(&b, &tokens, modules)?;
            out.bodies.push((b.ast, b.node));
        }
        Ok(())
    }
}

/// Whether the braces of a struct have only what needs to be read and typed.
pub(crate) fn plain_fields(t: &ftl_syntax::lex::Tokens, names: &ftl_syntax::Names, open: usize) -> bool {
    (open + 1..t.data[open] as usize).all(|k| match t.kind[k] {
        IDENT => !["cfg", "cfg_attr"].contains(&names.get(t.data[k])) && t.data[k] != kw::impl_,
        b'!' => false,
        _ => true,
    })
}
