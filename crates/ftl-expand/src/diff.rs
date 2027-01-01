//! What differs between a tree and the new tokens of its file, as far as a patch can take it in.

use std::collections::HashMap;

use ftl_syntax::Kind;
use ftl_syntax::lex::{DOC, EOF, IDENT, LIFETIME, NUMBER, TEXT, Tokens, kw};

use crate::Session;
use crate::items::{self, Item};
use crate::rules::text_of;

pub(crate) struct Body {
    pub(crate) ast: u32,
    pub(crate) node: u32,
    pub(crate) krate: usize,
    pub(crate) from: usize,
    pub(crate) new: usize,
    /// Where the old one is.
    pub(crate) old: (usize, usize),
}

/// An item that came, went, or has another signature.
pub(crate) struct Change {
    pub(crate) krate: usize,
    pub(crate) ast: u32,
    /// Of the module, file or impl that it is in.
    pub(crate) around: u32,
    /// The old item and its node; `None` for one that came.
    pub(crate) old: Option<(Item, u32)>,
    /// The new tokens and which they are; `None` for one that went.
    pub(crate) new: Option<(Item, usize)>,
    /// Whether it is `pub` for other crates.
    pub(crate) public: bool,
}

#[derive(Default)]
pub(crate) struct Diff {
    /// Old and new token of each that stays.
    pub(crate) pairs: Vec<(usize, usize)>,
    pub(crate) bodies: Vec<Body>,
    pub(crate) changes: Vec<Change>,
}

/// What is being compared.
struct Sides<'a> {
    a: u32,
    krate: usize,
    which: usize,
    new: &'a Tokens,
    text: &'a str,
    /// The `{` of each function with a body in the old tree, and its node.
    open: HashMap<usize, u32>,
}

/// Whether an item has a `pub` without restriction.
fn is_public(t: &Tokens, item: &Item) -> bool {
    (item.from..item.name).any(|k| t.kind[k] == IDENT && t.data[k] == kw::pub_ && t.kind[k + 1] != b'(')
}

/// Attributes that nothing but the code of their item depends on.
pub(crate) const KNOWN: [&str; 9] = ["inline", "cold", "must_use", "allow", "warn", "deny", "expect", "doc", "track_caller"];

impl Session {
    /// What differs between tree `a` and `new`.
    pub(crate) fn compare(&self, a: u32, new: &Tokens, krate: usize, which: usize) -> Result<Diff, String> {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let open: HashMap<usize, u32> = (0..ast.nodes.len())
            .filter(|&x| ast.nodes[x].kind == Kind::Fn)
            .filter_map(|x| {
                let body = ast.list(ast.nodes[x].a)[4] as usize;
                let tok = ast.nodes.get(body).filter(|_| body != 0)?.tok as usize;
                (t.kind[tok] == b'{').then_some((tok, x as u32))
            })
            .collect();
        let sides = Sides { a, krate, which, new, text: &self.text, open };
        let mut diff = Diff::default();
        let end = |t: &Tokens| t.kind.iter().position(|&k| k == EOF).unwrap_or(t.len());
        let root = self.bare(a, ast.root);
        self.list_of(&sides, root, (0, end(t)), (0, end(new)), &mut diff)?;
        diff.pairs.push((end(t), end(new)));
        Ok(diff)
    }

    /// A node without its attributes.
    pub(crate) fn bare(&self, a: u32, mut x: u32) -> u32 {
        let ast = &self.asts[a as usize];
        while ast.nodes[x as usize].kind == Kind::With {
            x = ast.nodes[x as usize].b;
        }
        x
    }

    /// The list in a node that has the items of a file, module, impl or trait.
    pub(crate) fn items_at(&self, a: u32, x: u32) -> Option<usize> {
        let ast = &self.asts[a as usize];
        let n = ast.nodes[x as usize];
        match n.kind {
            Kind::File => Some(n.a as usize),
            Kind::Mod => Some(ast.list(n.a)[1] as usize),
            Kind::Impl | Kind::Trait => Some(ast.list(n.a)[3] as usize),
            _ => None,
        }
        .filter(|&l| l != 0)
    }

    /// The node of an item among those of `around`.
    fn node_of(&self, a: u32, around: u32, item: &Item) -> Option<u32> {
        let ast = &self.asts[a as usize];
        let list = self.items_at(a, around)?;
        let mut found = ast.list(list as u32).iter().map(|&x| self.bare(a, x));
        found.find(|&x| (item.from..item.to).contains(&(ast.nodes[x as usize].tok as usize)))
    }

    /// Whether an item starts with `#[cfg(test)]` or `#[test]`.
    fn is_for_tests(&self, t: &Tokens, item: &Item) -> bool {
        let mut k = item.from;
        while t.kind[k] == DOC {
            k += 1;
        }
        let said = |want: &[&str]| {
            want.iter().enumerate().all(|(n, w)| match t.kind[k + n] {
                IDENT => self.names.get(t.data[k + n]) == *w,
                c => w.as_bytes() == [c],
            })
        };
        said(&["#", "[", "cfg", "(", "test", ")", "]"]) || said(&["#", "[", "test", "]"])
    }

    /// Whether all attributes of an item are of those that are `KNOWN`.
    fn plain(&self, t: &Tokens, item: &Item) -> bool {
        (item.from..item.to).all(|k| !(t.kind[k] == b'#' && t.kind[k + 1] == b'[') || t.kind[k + 2] == IDENT && KNOWN.contains(&self.names.get(t.data[k + 2])))
            && !(item.from..item.to).any(|k| t.kind[k] == IDENT && self.names.get(t.data[k]) == "derive")
    }

    fn same(&self, sides: &Sides, i: usize, j: usize) -> bool {
        let (t, new) = (&self.asts[sides.a as usize].tokens, sides.new);
        let comment = |at: u32| {
            let s = &sides.text[at as usize..];
            if s.starts_with("//") { s.split('\n').next() } else { s.split_inclusive("*/").next() }
        };
        let punct = |k: u8| k >= b'!';
        t.kind[i] == new.kind[j]
            && match t.kind[i] {
                IDENT | LIFETIME => t.data[i] == new.data[j],
                NUMBER | TEXT => text_of(sides.text, t.start[i]) == text_of(sides.text, new.start[j]),
                DOC => comment(t.start[i]) == comment(new.start[j]),
                // `> >` is not `>>`.
                k if punct(k) && punct(t.kind[i + 1]) => t.joint(i) == new.joint(j),
                _ => true,
            }
    }

    /// Whether two ranges of tokens are the same.
    fn alike(&self, sides: &Sides, old: (usize, usize), new: (usize, usize)) -> bool {
        old.1 - old.0 == new.1 - new.0 && (0..old.1 - old.0).all(|k| self.same(sides, old.0 + k, new.0 + k))
    }

    /// Compares the items of a file, module, impl or trait.
    fn list_of(&self, sides: &Sides, around: u32, old: (usize, usize), new: (usize, usize), diff: &mut Diff) -> Result<(), String> {
        let (a, t) = (sides.a, &self.asts[sides.a as usize].tokens);
        let before = items::split(t, old.0, old.1);
        let after = items::split(sides.new, new.0, new.1);
        let keys = |t: &Tokens, l: &[Item]| l.iter().map(|i| i.key(t, sides.text, &self.names)).collect::<Vec<_>>();
        let (ka, kb) = (keys(t, &before), keys(sides.new, &after));
        let (mut i, mut j) = (0, 0);
        // Whether two impls have a member of the same name.
        let share = |x: &Item, y: &Item| {
            let names = |t: &Tokens, x: &Item| {
                items::split(t, x.open + 1, t.data[x.open] as usize).iter().map(|m| m.key(t, sides.text, &self.names)).collect::<Vec<_>>()
            };
            let (a, b) = (names(t, x), names(sides.new, y));
            a.is_empty() && b.is_empty() || a.iter().any(|m| b.contains(m))
        };
        while i < before.len() || j < after.len() {
            let (mut came, mut went) = (false, false);
            if i < before.len()
                && j < after.len()
                && ka[i] == kb[j]
                && ka[i].0 == kw::impl_
                && before[i].open != 0
                && after[j].open != 0
                && !share(&before[i], &after[j])
            {
                came = (j + 1..after.len()).any(|y| kb[y] == ka[i] && share(&before[i], &after[y]));
                went = !came && (i + 1..before.len()).any(|x| ka[x] == kb[j] && share(&before[x], &after[j]));
            }
            if !came && !went && i < before.len() && j < after.len() && ka[i] == kb[j] {
                self.item_of(sides, around, before[i], after[j], diff)?;
                (i, j) = (i + 1, j + 1);
                continue;
            }
            let kind = self.asts[a as usize].nodes[around as usize].kind;
            let may = |t: &Tokens, x: &Item, came: bool| {
                let words = [kw::fn_, kw::const_, kw::struct_, kw::enum_, kw::use_];
                if x.word == kw::impl_ {
                    // One of a trait changes what bounds select, which only one that comes is looked at for.
                    let of_trait = (x.from..x.open).any(|k| t.kind[k] == IDENT && t.data[k] == kw::for_ && t.kind[k + 1] != b'<');
                    // Only lifetimes may be its parameters then.
                    let generic = of_trait
                        && t.kind[x.name] == b'<'
                        && (x.name + 1..x.open).take_while(|&k| t.kind[k] != b'>').any(|k| !matches!(t.kind[k], LIFETIME | b','));
                    return matches!(kind, Kind::File | Kind::Mod) && x.open != 0 && (came || !of_trait) && !generic && self.plain(t, x);
                }
                let fits = kind != Kind::Impl || [kw::fn_, kw::const_].contains(&x.word);
                matches!(kind, Kind::File | Kind::Mod | Kind::Impl) && words.contains(&x.word) && fits && self.plain(t, x)
            };
            // Impls of a trait have no names of their own.
            if kind == Kind::Impl && self.asts[a as usize].list(self.asts[a as usize].nodes[around as usize].a)[1] != 0 {
                return Err("an impl of a trait has other items".into());
            }
            if went || !came && i < before.len() && (j == after.len() || !kb[j..].contains(&ka[i])) {
                let x = before[i];
                if !self.is_dead(a, x.from as u32) {
                    let node = self.node_of(a, around, &x).filter(|_| may(t, &x, false)).ok_or_else(|| format!("an item went: {}", ka[i].1))?;
                    // The members of an impl say for themselves who sees them.
                    let public = x.word == kw::impl_ || is_public(t, &x);
                    diff.changes.push(Change { krate: sides.krate, ast: a, around, old: Some((x, node)), new: None, public });
                }
                i += 1;
            } else if came || j < after.len() && (i == before.len() || !ka[i..].contains(&kb[j])) {
                let x = after[j];
                // A new test is not part of this program; tests are never patched.
                if self.is_for_tests(sides.new, &x) {
                    j += 1;
                    continue;
                }
                if !may(sides.new, &x, true) {
                    return Err(format!("an item came: {}", kb[j].1));
                }
                let public = x.word == kw::impl_ || is_public(sides.new, &x);
                diff.changes.push(Change { krate: sides.krate, ast: a, around, old: None, new: Some((x, sides.which)), public });
                j += 1;
            } else {
                return Err("items changed places".into());
            }
        }
        Ok(())
    }

    /// Compares an item with the one that it was.
    fn item_of(&self, sides: &Sides, around: u32, o: Item, n: Item, diff: &mut Diff) -> Result<(), String> {
        let (a, t) = (sides.a, &self.asts[sides.a as usize].tokens);
        // Nothing comes of what `cfg` removes, as long as it does.
        if self.is_dead(a, o.from as u32) && self.alike(sides, (o.from, o.name), (n.from, n.name)) {
            return Ok(());
        }
        if self.alike(sides, (o.from, o.to), (n.from, n.to)) {
            diff.pairs.extend((0..o.to - o.from).map(|k| (o.from + k, n.from + k)));
            return Ok(());
        }
        let has_body = o.open != 0 && n.open != 0 && o.word == n.word;
        let node = self.node_of(a, around, &o);
        if has_body && let Some(node) = node {
            let header = self.alike(sides, (o.from, o.open), (n.from, n.open));
            let inside = matches!(o.word, kw::mod_ | kw::impl_ | kw::trait_);
            if header && inside && self.plain(t, &Item { to: o.open, ..o }) && self.items_at(a, node).is_some() {
                diff.pairs.extend((0..=o.open - o.from).map(|k| (o.from + k, n.from + k)));
                let (to, new_to) = (t.data[o.open] as usize, sides.new.data[n.open] as usize);
                self.list_of(sides, node, (o.open + 1, to), (n.open + 1, new_to), diff)?;
                diff.pairs.push((to, new_to));
                diff.pairs.extend((1..o.to - to).zip(1..n.to - new_to).map(|(i, j)| (to + i, new_to + j)));
                return Ok(());
            }
            if !header && o.word == kw::fn_ && self.may_resign(sides, around, &o, &n) {
                diff.changes.push(Change { krate: sides.krate, ast: a, around, old: Some((o, node)), new: Some((n, sides.which)), public: is_public(t, &o) });
                return Ok(());
            }
        }
        if o.word == kw::struct_
            && n.word == kw::struct_
            && has_body
            && let Some(node) = node
            && self.may_refield(sides, around, &o, &n)
        {
            diff.changes.push(Change { krate: sides.krate, ast: a, around, old: Some((o, node)), new: Some((n, sides.which)), public: is_public(t, &o) });
            return Ok(());
        }
        if o.word == kw::enum_
            && n.word == kw::enum_
            && has_body
            && let Some(node) = node
            && self.may_refield(sides, around, &o, &n)
        {
            diff.changes.push(Change { krate: sides.krate, ast: a, around, old: Some((o, node)), new: Some((n, sides.which)), public: is_public(t, &o) });
            return Ok(());
        }
        if o.word == kw::const_
            && n.word == kw::const_
            && let Some(node) = node
            && self.may_revalue(sides, around, &o, &n)
        {
            diff.changes.push(Change { krate: sides.krate, ast: a, around, old: Some((o, node)), new: Some((n, sides.which)), public: is_public(t, &o) });
            return Ok(());
        }
        self.lockstep(sides, o, n, diff)
    }

    /// Whether nothing but what is between the braces of a struct changed.
    fn may_refield(&self, sides: &Sides, around: u32, o: &Item, n: &Item) -> bool {
        let t = &self.asts[sides.a as usize].tokens;
        matches!(self.asts[sides.a as usize].nodes[around as usize].kind, Kind::File | Kind::Mod)
            && self.alike(sides, (o.from, o.open), (n.from, n.open))
            && crate::refield::plain_fields(t, &self.names, o.open)
            && crate::refield::plain_fields(sides.new, &self.names, n.open)
    }

    /// Whether nothing but the value of a constant changed, to one that needs only to be read and typed.
    fn may_revalue(&self, sides: &Sides, around: u32, o: &Item, n: &Item) -> bool {
        let t = &self.asts[sides.a as usize].tokens;
        let around = self.asts[sides.a as usize].nodes[around as usize];
        let of_trait = around.kind == Kind::Impl && self.asts[sides.a as usize].list(around.a)[1] != 0;
        // The `=` before the value; `<const N = 1>` and `<T = U>` are in brackets of their own.
        let value = |t: &Tokens, x: &Item| {
            let mut depth = 0;
            (x.name..x.to).find(|&k| {
                match t.kind[k] {
                    b'<' => depth += 1,
                    b'>' if t.kind[k - 1] != b'-' => depth -= 1,
                    b'=' => return depth == 0,
                    _ => {}
                }
                false
            })
        };
        let (Some(p), Some(q)) = (value(t, o), value(sides.new, n)) else { return false };
        // No items, macros or closures in the values.
        let simple = |t: &Tokens, from: usize, to: usize| {
            (from..to).all(|k| match t.kind[k] {
                IDENT => !["struct", "enum", "impl", "use", "mod", "trait", "static", "fn", "type", "extern", "const"].contains(&self.names.get(t.data[k])),
                b'!' => t.kind[k + 1] == b'=',
                b'|' => false,
                _ => true,
            })
        };
        matches!(around.kind, Kind::File | Kind::Mod | Kind::Impl)
            && !of_trait
            && self.alike(sides, (o.from, p), (n.from, q))
            && self.plain(t, o)
            && simple(t, p, o.to)
            && simple(sides.new, q, n.to)
    }

    /// Whether nothing but the parameters and the result of a function changed in its header.
    fn may_resign(&self, sides: &Sides, around: u32, o: &Item, n: &Item) -> bool {
        let t = &self.asts[sides.a as usize].tokens;
        let around = self.asts[sides.a as usize].nodes[around as usize];
        let of_trait = around.kind == Kind::Impl && self.asts[sides.a as usize].list(around.a)[1] != 0;
        // Where the parameters begin.
        let params = |t: &Tokens, x: &Item| {
            let mut depth = 0;
            (x.name + 1..x.open).find(|&k| {
                match t.kind[k] {
                    b'<' => depth += 1,
                    b'>' if t.kind[k - 1] != b'-' => depth -= 1,
                    b'(' if depth == 0 => return true,
                    _ => {}
                }
                false
            })
        };
        let word = |t: &Tokens, x: &Item, w: u32| (x.from..x.open).any(|k| t.kind[k] == IDENT && t.data[k] == w);
        let (Some(p), Some(q)) = (params(t, o), params(sides.new, n)) else { return false };
        matches!(around.kind, Kind::File | Kind::Mod | Kind::Impl)
            && !of_trait
            && self.alike(sides, (o.from, p), (n.from, q))
            && self.plain(t, o)
            && [kw::where_, kw::impl_, kw::const_, kw::async_].iter().all(|&w| !word(t, o, w) && !word(sides.new, n, w))
    }

    /// Token by token, where only bodies may differ, and documentation that nothing reads.
    fn lockstep(&self, sides: &Sides, o: Item, n: Item, diff: &mut Diff) -> Result<(), String> {
        let (a, t, new) = (sides.a, &self.asts[sides.a as usize].tokens, sides.new);
        let docs = self.plain(t, &o) && self.plain(new, &n) && o.word != 0;
        let (mut i, mut j) = (o.from, n.from);
        while i < o.to || j < n.to {
            if let Some(&node) = sides.open.get(&i) {
                if new.kind[j] != b'{' {
                    return Err("a function has no body any more".into());
                }
                let (to, new_to) = (t.data[i] as usize, new.data[j] as usize);
                diff.pairs.push((i, j));
                diff.pairs.push((to, new_to));
                if self.alike(sides, (i, to), (j, new_to)) {
                    diff.pairs.extend((1..to - i).map(|k| (i + k, j + k)));
                } else {
                    self.may_change(a, node, (t, i), (new, j))?;
                    diff.bodies.push(Body { ast: a, node, krate: sides.krate, from: j, new: sides.which, old: (i, to + 1) });
                }
                (i, j) = (to + 1, new_to + 1);
            } else if i < o.to && j < n.to && self.same(sides, i, j) {
                diff.pairs.push((i, j));
                (i, j) = (i + 1, j + 1);
            } else if docs && i < o.to && t.kind[i] == DOC {
                i += 1;
            } else if docs && j < n.to && new.kind[j] == DOC {
                j += 1;
            } else {
                return Err("more than the bodies of functions changed".into());
            }
        }
        Ok(())
    }
}
