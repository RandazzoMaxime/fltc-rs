//! Takes a change that leaves all definitions as they are into a session that has the program as it was.
//!
//! A file is compared item by item and token by token with what its tree was read from. What may differ:
//! - what is between the braces of functions;
//! - items that nothing else names, which came or went;
//! - signatures of functions that are only ever called, whose callers are made again.
//!
//! New tokens are added to the end of the tree and nothing in it moves. Whatever else differs, and
//! whatever is in doubt, is an error, and the session is then of no use any more.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ftl_syntax::lex::{DOC, EOF, IDENT, TEXT, Tokens, kw, lex};
use ftl_syntax::{Event, Kind, What, parse_block, parse_item};

use crate::diff::{Body, Change, KNOWN};
use crate::items::Item;
use crate::mentions::{Mentions, Scan};
use crate::{Place, Session};

/// What a patch did.
#[derive(Default)]
pub struct Patched {
    /// The functions with another body, by tree and node.
    pub bodies: Vec<(u32, u32)>,
    /// The files in which something is in another line or column now.
    pub moved: Vec<Moved>,
    /// The trees that have more nodes now, with how many they had.
    pub grown: Vec<(u32, usize)>,
    /// New items: their tree and node with attributes, and that of the module, file or impl that they are in.
    pub added: Vec<((u32, u32), (u32, u32))>,
    /// Functions with another signature, and those that name one of them, a constant with another value
    /// or a method that came.
    pub signed: Vec<(u32, u32)>,
    /// Constants with another value.
    pub valued: Vec<(u32, u32)>,
    pub callers: Vec<(u32, u32)>,
    /// Names that `use` brings or no longer brings, with the module or file that it is in.
    pub uses: Vec<((u32, u32), u32)>,
    /// The crates in which an item came, went, or has another signature.
    pub touched: Vec<usize>,
    /// Structs with other fields, and the functions that are typed again because of that.
    pub reshaped: Vec<crate::refield::Reshaped>,
    pub retyped: Vec<(u32, u32)>,
    /// Trees that were only read to compare.
    pub skip: Vec<u32>,
}

impl Patched {
    /// Notes that a tree gets more nodes, before it does.
    pub(crate) fn grow(&mut self, s: &Session, scan: &mut Scan, a: u32) {
        if !self.grown.iter().any(|g| g.0 == a) {
            self.grown.push((a, s.asts[a as usize].nodes.len()));
            scan.new_from.insert(a, s.asts[a as usize].tokens.len());
        }
    }
}

pub struct Moved {
    /// As `Session::place_of` gives it.
    pub file: String,
    pub krate: usize,
    /// Where each line and column that moved is now.
    pub places: HashMap<(u32, u32), (u32, u32)>,
}

/// A body that differs: the node of its function, its brackets in the new tokens, and the new file.
/// Line and column of each place of a text, as `Session::line_column` counts them.
struct Lines<'a>(&'a str, Vec<u32>);

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let after = text.bytes().enumerate().filter(|b| b.1 == b'\n').map(|b| b.0 as u32 + 1);
        Lines(text, std::iter::once(0).chain(after).collect())
    }
    fn of(&self, at: u32) -> (u32, u32) {
        let line = self.1.partition_point(|&s| s <= at);
        let from = self.1[line - 1] as usize;
        (line as u32, self.0.get(from..at as usize).map_or(0, |s| s.chars().count()) as u32 + 1)
    }
}

impl Session {
    /// `files` are those that may differ, each with its crate. `module_of` gives the names of the
    /// modules around the definition that a node is, if it is one.
    pub fn patch(&mut self, files: &[(usize, PathBuf)], module_of: &dyn Fn(u32, u32) -> Option<Vec<u32>>) -> Result<Patched, String> {
        let mut out = Patched::default();
        // Old and new place in the text of each token that stays.
        let mut places: Vec<(u32, u32)> = vec![];
        let (mut bodies, mut changes) = (vec![], vec![]);
        // Their tokens, which are those of the new file.
        let mut new_files: Vec<Tokens> = vec![];
        for (krate, path) in files {
            let same = |p: &Path| p == path || p.canonicalize().ok().is_some_and(|p| path.canonicalize().is_ok_and(|q| p == q));
            if self.embedded.borrow().iter().any(|p| same(p)) {
                return Err(format!("{} is data", path.display()));
            }
            // Comparing paths is the slow part, so it comes last.
            let trees = self.crates[*krate].asts.clone();
            let found: Vec<usize> = (0..self.files.len())
                .filter(|&k| self.file_trees[k].0 != u32::MAX && trees.contains(&self.file_trees[k].0) && self.files[k].1 == *path)
                .collect();
            let &[k] = &found[..] else { return Err(format!("{} is not one module", path.display())) };
            let (a, len) = self.file_trees[k];
            let base = self.files[k].0;
            let mut text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            if text.contains("\r\n") {
                text = text.replace("\r\n", "\n");
            }
            let old_text = self.text[base as usize..][..len as usize].to_string();
            if text == old_text {
                continue;
            }
            let unit = &self.crates[*krate].unit;
            if self.from_files.contains(&a) || unit.edition < 2018 || unit.server.is_some() || unit.test && !self.no_harness {
                return Err(format!("{} cannot be patched", path.display()));
            }
            let new_base = self.text.len() as u32;
            self.text.push_str(&text);
            self.text.push('\n');
            let new = lex(&text, new_base, &mut self.names).map_err(|e| e.what.to_string())?;
            let which = new_files.len();
            let diff = self.compare(a, &new, *krate, which)?;
            bodies.extend(diff.bodies);
            changes.extend(diff.changes);
            let pairs = diff.pairs;
            let new_file = self.files.len();
            self.files.push((new_base, path.clone()));
            self.file_trees.push((a, text.len() as u32));
            let (old_lines, new_lines) = (Lines::new(&old_text), Lines::new(&text));
            let t = &self.asts[a as usize].tokens;
            let mut moved = HashMap::new();
            for &(i, j) in &pairs {
                let (from, to) = (t.start[i], new.start[j]);
                // Not the marks for the end.
                if from < base || from - base >= len {
                    continue;
                }
                places.push((from, to));
                let (was, is) = (old_lines.of(from - base), new_lines.of(to - new_base));
                if was != is {
                    moved.insert(was, is);
                }
            }
            if !moved.is_empty() {
                out.moved.push(Moved { file: self.shown(&self.files[new_file].1), krate: *krate, places: moved });
            }
            new_files.push(new);
        }
        let (asts, errors) = (self.asts.len(), self.errors.len());
        self.late = true;
        let mut scan = Scan { new_asts: asts as u32, ..Scan::default() };
        for b in bodies {
            let n = self.asts[b.ast as usize].nodes[b.node as usize];
            let Some(modules) = module_of(b.ast, b.node) else {
                if self.is_dead(b.ast, n.tok) {
                    continue;
                }
                return Err("a function that is not in the file as it is written changed".into());
            };
            out.grow(self, &mut scan, b.ast);
            scan.dead.push((b.ast, b.old.0, b.old.1));
            self.replace_body(&b, &new_files[b.new], &modules)?;
            out.bodies.push((b.ast, b.node));
        }
        // What has to be named nowhere, and whose callers have to be found.
        let mut names = vec![];
        // The nodes that new signatures were read into, which stand for the old ones.
        let mut stand_for = HashMap::new();
        for c in &changes {
            if !out.touched.contains(&c.krate) {
                out.touched.push(c.krate);
            }
            if let Some((o, _)) = c.old {
                scan.dead.push((c.ast, o.from, o.to));
            }
            let Some((n, which)) = c.new else {
                let (o, node) = c.old.expect("one of both");
                self.named_by(c, &o, node, &mut names)?;
                continue;
            };
            out.grow(self, &mut scan, c.ast);
            let modules = module_of(c.ast, c.around).ok_or("an item came where none can")?;
            let node = self.add_item(c, &n, &new_files[which], &modules)?;
            match c.old {
                Some((o, old)) if o.word == kw::struct_ => {
                    self.refield(c, old, node, &modules, &mut scan, &mut out)?;
                }
                Some((o, old)) if o.word == kw::enum_ => {
                    self.revariant(c, old, node, &modules, &mut scan, &mut out)?;
                }
                Some((o, old)) => {
                    if o.word == kw::const_ {
                        self.revalue(c.ast, old, node)?;
                        out.valued.push((c.ast, old));
                    } else {
                        // Its body is read anew, so what is in it would come twice.
                        self.no_items_in(c.ast, old, false)?;
                        self.no_items_in(c.ast, node, true)?;
                        self.resign(c.ast, old, node)?;
                        out.signed.push((c.ast, old));
                    }
                    stand_for.insert((c.ast, node), old);
                    let member = self.asts[c.ast as usize].nodes[c.around as usize].kind == Kind::Impl;
                    names.push((o.word, self.asts[c.ast as usize].tokens.data[o.name], c, member, true));
                }
                None => {
                    self.named_by(c, &n, node, &mut names)?;
                    let x = self.append_to(c.ast, c.around, node);
                    out.added.push(((c.ast, x), (c.ast, c.around)));
                }
            }
        }
        for (word, name, c, member, is_signed) in names {
            let what = Mentions { name, member, signed: is_signed, with_new: c.new.is_none() || is_signed };
            let found = self.mentions(&scan, &what, &self.seen_by(c))?;
            // What may mean a method that came is typed again, and finds it.
            if is_signed || member && c.new.is_some() {
                out.callers.extend(found);
            } else if !found.is_empty() {
                return Err(format!("`{}` came or went, and something names it", self.names.get(name)));
            }
            if word == kw::use_ {
                out.uses.push(((c.ast, c.around), name));
            }
        }
        for r in &out.reshaped {
            let users = self.users(&scan, r.name, &r.fields, &r.variants, &r.crates)?;
            out.retyped.extend(users);
        }
        out.retyped.sort_unstable();
        out.retyped.dedup();
        // These are typed again as they are, so nothing that is in them is in the way.
        for &(a, node) in &out.retyped {
            self.only_its_code_as_called(a, node, true).or_else(|e| self.gives_the_same(a, node, &out.reshaped).then_some(()).ok_or(e))?;
        }
        // What went is as what `cfg` removed: it stays in its tree, and nothing is to be said of it.
        for c in &changes {
            if let (Some((o, _)), None) = (c.old, c.new) {
                let dead = &mut self.dead[c.ast as usize];
                dead.retain(|d| d.0 < o.from as u32 || d.0 >= o.to as u32);
                dead.insert(dead.partition_point(|d| d.0 < o.from as u32), (o.from as u32, o.to as u32));
            }
        }
        out.callers.iter_mut().for_each(|c| c.1 = stand_for.get(c).copied().unwrap_or(c.1));
        out.callers.sort_unstable();
        out.callers.dedup();
        for &(a, node) in &out.callers {
            self.only_its_code_as_called(a, node, true)?;
        }
        if !self.later.is_empty() || self.errors.len() != errors {
            return Err("a macro cannot be expanded".into());
        }
        let is_item = |k: Kind| {
            matches!(
                k,
                Kind::Fn
                    | Kind::Struct
                    | Kind::Union
                    | Kind::Enum
                    | Kind::Trait
                    | Kind::Impl
                    | Kind::TypeAlias
                    | Kind::Const
                    | Kind::Static
                    | Kind::Mod
                    | Kind::Use
                    | Kind::ExternCrate
                    | Kind::ExternBlock
                    | Kind::MacroDef
            )
        };
        if (asts..self.asts.len()).any(|a| !out.skip.contains(&(a as u32)) && self.asts[a].nodes.iter().any(|n| is_item(n.kind))) {
            return Err("a macro in a body made an item".into());
        }
        // Also in what macros made of those tokens, so that all of it is in the lines where it is now.
        places.sort_unstable();
        if let (Some(&(low, _)), Some(&(high, _))) = (places.first(), places.last()) {
            // Only the trees of these crates: elsewhere the line of such a token is never asked for.
            let mut crates: Vec<usize> = files.iter().map(|f| f.0).collect();
            crates.sort_unstable();
            crates.dedup();
            for k in crates {
                let trees = self.crates[k].asts.clone();
                for a in &mut self.asts[trees.start as usize..trees.end as usize] {
                    for s in a.tokens.start.iter_mut().filter(|s| (low..=high).contains(*s)) {
                        if let Ok(k) = places.binary_search_by_key(s, |p| p.0) {
                            *s = places[k].1;
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// The trees that were read from a file.
    pub fn trees_of(&self, krate: usize, path: &Path) -> Vec<u32> {
        let trees = self.crates[krate].asts.clone();
        let of = (0..self.files.len()).filter(|&k| trees.contains(&self.file_trees[k].0) && self.files[k].1 == *path);
        of.map(|k| self.file_trees[k].0).collect()
    }

    /// Whether a function with a body may have `impl` in its result, or in its parameters.
    pub fn hides_a_type(&self, a: u32, node: u32) -> bool {
        let ast = &self.asts[a as usize];
        let (t, n) = (&ast.tokens, ast.nodes[node as usize]);
        let list = ast.list(n.a);
        let (ret, body) = (list[3], list[4]);
        let end = ast.nodes[body as usize].tok as usize;
        ret != 0 && body != 0 && (n.tok as usize..end).any(|k| t.kind[k] == IDENT && t.data[k] == kw::impl_)
    }

    /// Whether a function is a `const fn`.
    pub fn is_const_fn(&self, a: u32, node: u32) -> bool {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let name = ast.nodes[node as usize].tok as usize;
        let mut before = (0..name).rev().take_while(|&k| t.kind[k] == IDENT || t.kind[k] == TEXT);
        before.any(|k| t.kind[k] == IDENT && t.data[k] == kw::const_)
    }

    /// Whether nothing but the code of a function depends on what is in it, as far as its signature says.
    pub fn only_its_code(&self, a: u32, node: u32) -> Result<(), String> {
        self.only_its_code_as_called(a, node, false)
    }

    /// The same where the header stays as it was. Whether an `impl Trait` in the result still stands for the
    /// same type is only known when the body has its types (`Cx::hides_the_same`).
    pub fn only_its_code_as_called(&self, a: u32, node: u32, params_stay: bool) -> Result<(), String> {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let n = ast.nodes[node as usize];
        let name = n.tok as usize;
        let is = |k: usize, w: u32| t.kind[k] == IDENT && t.data[k] == w;
        let mut k = name - 1;
        while k > 0 && (t.kind[k - 1] == TEXT || [kw::unsafe_, kw::extern_, kw::safe_, kw::const_, kw::async_].iter().any(|&w| is(k - 1, w))) {
            k -= 1;
            if is(k, kw::const_) || is(k, kw::async_) {
                return Err("a `const fn` or `async fn` changed".into());
            }
        }
        if params_stay {
            return Ok(());
        }
        let mut params = name;
        let mut depth = 0;
        while !(t.kind[params] == b'(' && depth == 0) {
            depth += (t.kind[params] == b'<') as i32 - (t.kind[params] == b'>' && t.kind[params - 1] != b'-') as i32;
            params += 1;
        }
        // Up to the body, which may be far away if it is new.
        let mut end = t.data[params] as usize;
        while !matches!(t.kind[end], b'{' | b';' | EOF) {
            end = if matches!(t.kind[end], b'(' | b'[') { t.data[end] as usize + 1 } else { end + 1 };
        }
        if (name..end).any(|k| is(k, kw::impl_)) {
            return Err(format!("`{}` has `impl` in its signature, and changed", self.names.get(t.data[name])));
        }
        Ok(())
    }

    /// Whether nothing but the code that this function becomes depends on its body.
    pub(crate) fn may_change(&self, a: u32, node: u32, old: (&Tokens, usize), new: (&Tokens, usize)) -> Result<(), String> {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        self.only_its_code_as_called(a, node, true)?;
        for with in ast.nodes.iter().filter(|n| n.kind == Kind::With && n.b == node) {
            for &x in ast.list(with.a) {
                let k = ast.nodes[x as usize].tok as usize;
                let known = |w: &str| w == "cfg" || KNOWN.contains(&w);
                if t.kind[k] != DOC && !(t.kind[k + 1] == IDENT && known(self.names.get(t.data[k + 1]))) {
                    return Err("a function with an attribute of its own changed".into());
                }
            }
        }
        self.no_items(old, true, false)?;
        self.no_items(new, true, false)
    }

    fn no_items_in(&self, a: u32, node: u32, is_new: bool) -> Result<(), String> {
        let ast = &self.asts[a as usize];
        let body = ast.list(ast.nodes[node as usize].a)[4];
        self.no_items((&ast.tokens, ast.nodes[body as usize].tok as usize), is_new, !is_new)
    }

    /// Whether a body has no items, and, if its tokens are new ones, nothing else that is only done for
    /// whole trees.
    fn no_items(&self, (t, from): (&Tokens, usize), is_new: bool, may_use: bool) -> Result<(), String> {
        let is = |t: &Tokens, k: usize, w: u32| t.kind[k] == IDENT && t.data[k] == w;
        for k in from + 1..t.data[from] as usize {
            // What `cfg` removes is found for whole trees, not for one body.
            if is_new && t.kind[k] == b'[' && (is(t, k + 1, self.words.cfg) || is(t, k + 1, self.words.cfg_attr)) {
                return Err("a body with `#[cfg]` changed".into());
            }
            if t.kind[k] != IDENT {
                continue;
            }
            let named = t.kind[k + 1] == IDENT;
            let word = self.names.get(t.data[k]);
            let item = match word {
                // Imports that were there do not come twice.
                "use" => !may_use,
                "struct" | "enum" | "impl" | "mod" | "trait" | "static" | "extern" => true,
                "macro_rules" => t.kind[k + 1] == b'!',
                "include" | "include_str" | "include_bytes" => is_new && t.kind[k + 1] == b'!',
                "fn" | "type" | "union" => named,
                // `*const T` is a type.
                "const" => t.kind[k - 1] != b'*',
                _ => false,
            };
            if item {
                return Err(format!("a body with `{word}` changed"));
            }
        }
        Ok(())
    }

    /// Adds new tokens to the end of a tree, and gives where they begin there.
    fn append(&mut self, a: u32, new: &Tokens, from: usize, to: usize) -> usize {
        let t = &mut self.asts[a as usize].tokens;
        let at = t.len();
        for k in from..to {
            t.kind.push(new.kind[k]);
            t.start.push(new.start[k]);
            let bracket = matches!(new.kind[k], b'(' | b')' | b'[' | b']' | b'{' | b'}');
            t.data.push(if bracket { (new.data[k] as usize - from + at) as u32 } else { new.data[k] });
            if !t.from.is_empty() {
                t.from.push(0);
            }
        }
        t.end(new.start[to - 1]);
        if !t.from.is_empty() {
            t.from.resize(t.kind.len(), 0);
        }
        at
    }

    /// Adds the new body to the tree of its function, and expands the macros in it.
    pub(crate) fn replace_body(&mut self, b: &Body, new: &Tokens, modules: &[u32]) -> Result<(), String> {
        let at = self.append(b.ast, new, b.from, new.data[b.from] as usize + 1);
        let ast = &mut self.asts[b.ast as usize];
        let (block, events) = parse_block(ast, at).map_err(|e| e.what.to_string())?;
        let list = ast.nodes[b.node as usize].a as usize;
        ast.extra[list + 1 + 4] = block;
        self.expand_calls(b.krate, b.ast, events, modules)
    }

    /// Adds a new item to the tree, not yet to any module, and gives its node without attributes.
    fn add_item(&mut self, c: &Change, item: &Item, new: &Tokens, modules: &[u32]) -> Result<u32, String> {
        let at = self.append(c.ast, new, item.from, item.to);
        let ast = &mut self.asts[c.ast as usize];
        let (x, events) = parse_item(ast, at, at + item.to - item.from).map_err(|e| e.what.to_string())?;
        let node = self.bare(c.ast, x);
        let n = self.asts[c.ast as usize].nodes[node as usize];
        let ok = match n.kind {
            Kind::Fn => self.asts[c.ast as usize].list(n.a)[4] != 0,
            Kind::Const | Kind::Struct | Kind::Enum | Kind::Use => true,
            Kind::Impl => self.may_add_impl(c.ast, node),
            _ => false,
        };
        if !ok || item.word == kw::fn_ && (item.from..item.open).any(|k| new.kind[k] == IDENT && new.data[k] == kw::impl_) {
            return Err("an item of a kind that cannot be added".into());
        }
        // The attributes stay where the resolver and `attrs` find them.
        if x != node && c.old.is_none() {
            self.added_with.insert((c.ast, node), x);
        }
        self.expand_calls(c.krate, c.ast, events, modules)?;
        Ok(node)
    }

    /// Whether a `const fn` gives what it did, whatever the fields are now, so that constants from it
    /// stay: it reads none of those that changed, and asks for no size.
    fn gives_the_same(&self, a: u32, node: u32, reshaped: &[crate::refield::Reshaped]) -> bool {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let name = ast.nodes[node as usize].tok as usize;
        let before = (0..name).rev().take_while(|&k| t.kind[k] == IDENT || t.kind[k] == TEXT);
        let words: Vec<u32> = before.map(|k| t.data[k]).collect();
        let body = ast.nodes[ast.list(ast.nodes[node as usize].a)[4] as usize].tok as usize;
        let reads = (body + 1..t.data[body] as usize).any(|k| {
            let w = t.data[k];
            t.kind[k] == IDENT
                && (t.kind[k - 1] == b'.' && reshaped.iter().any(|r| r.fields.contains(&w))
                    || ["size_of", "align_of", "offset_of"].contains(&self.names.get(w)))
        });
        words.contains(&kw::const_) && !words.contains(&kw::async_) && !reads
    }

    /// Where the macros of an item in these modules are expanded.
    pub(crate) fn place_in(&mut self, krate: usize, modules: &[u32]) -> Place {
        let mut module = 0;
        for &name in modules {
            module = self.crates[krate].module(module, name);
        }
        let root = &self.crates[krate].unit.root;
        let dir = root.parent().unwrap_or(Path::new("")).to_path_buf();
        Place { krate, here: dir.clone(), dir, nested: false, depth: 0, module }
    }

    /// Whether an impl has nothing but functions with bodies, without `impl` in their signatures,
    /// constants and, for a trait, types.
    fn may_add_impl(&self, a: u32, node: u32) -> bool {
        let ast = &self.asts[a as usize];
        let t = &ast.tokens;
        let Some(list) = self.items_at(a, node) else { return true };
        let of_trait = ast.list(ast.nodes[node as usize].a)[1] != 0;
        ast.list(list as u32).iter().all(|&x| {
            let n = ast.nodes[self.bare(a, x) as usize];
            match n.kind {
                Kind::Const => true,
                Kind::TypeAlias => of_trait,
                Kind::Fn => {
                    let body = ast.list(n.a)[4] as usize;
                    body != 0 && (n.tok as usize..ast.nodes[body].tok as usize).all(|k| !(t.kind[k] == IDENT && t.data[k] == kw::impl_))
                }
                _ => false,
            }
        })
    }

    /// Gives an old constant the value of a new one.
    fn revalue(&mut self, a: u32, old: u32, new: u32) -> Result<(), String> {
        let ast = &mut self.asts[a as usize];
        let (to, from) = (ast.nodes[old as usize].a as usize, ast.nodes[new as usize].a as usize);
        if ast.extra[from + 1 + 3] == 0 || ast.extra[to + 1 + 3] == 0 {
            return Err("a constant without a value".into());
        }
        ast.extra[to + 1 + 3] = ast.extra[from + 1 + 3];
        ast.nodes[old as usize].tok = ast.nodes[new as usize].tok;
        Ok(())
    }

    /// Gives an old function the parameters, the result and the body of a new one.
    fn resign(&mut self, a: u32, old: u32, new: u32) -> Result<(), String> {
        self.only_its_code(a, new)?;
        self.only_its_code(a, old)?;
        let ast = &mut self.asts[a as usize];
        let (to, from) = (ast.nodes[old as usize].a as usize, ast.nodes[new as usize].a as usize);
        for k in 2..6 {
            ast.extra[to + 1 + k] = ast.extra[from + 1 + k];
        }
        ast.nodes[old as usize].tok = ast.nodes[new as usize].tok;
        Ok(())
    }

    /// Puts a new item after those of a module, file or impl.
    fn append_to(&mut self, a: u32, around: u32, node: u32) -> u32 {
        let x = self.added_with.remove(&(a, node)).unwrap_or(node);
        let list = self.items_at(a, around).map_or(vec![], |l| self.asts[a as usize].list(l as u32).to_vec());
        let ast = &mut self.asts[a as usize];
        let at = ast.extra.len() as u32;
        ast.extra.push(list.len() as u32 + 1);
        ast.extra.extend(list);
        ast.extra.push(x);
        let n = ast.nodes[around as usize];
        match n.kind {
            Kind::File => ast.nodes[around as usize].a = at,
            Kind::Mod => ast.extra[n.a as usize + 1 + 1] = at,
            _ => ast.extra[n.a as usize + 1 + 3] = at,
        }
        x
    }

    /// The names that an item which came or went brings.
    fn named_by<'a>(&self, c: &'a Change, item: &Item, node: u32, out: &mut Vec<(u32, u32, &'a Change, bool, bool)>) -> Result<(), String> {
        let ast = &self.asts[c.ast as usize];
        let n = ast.nodes[node as usize];
        // What an impl of a trait means for the code is found when it is in the tables.
        if n.kind == Kind::Impl && ast.list(n.a)[1] != 0 {
            return Ok(());
        }
        // An impl brings the names of its members.
        if n.kind == Kind::Impl {
            for &x in self.items_at(c.ast, node).map_or(&[][..], |l| ast.list(l as u32)) {
                let m = ast.nodes[self.bare(c.ast, x) as usize];
                out.push((item.word, ast.tokens.data[m.tok as usize], c, true, false));
            }
            return Ok(());
        }
        if n.kind != Kind::Use {
            let member = ast.nodes[c.around as usize].kind == Kind::Impl;
            out.push((item.word, ast.tokens.data[n.tok as usize], c, member, false));
            return Ok(());
        }
        let mut left = vec![(ast.list(n.a)[1], 0)];
        while let Some((x, last)) = left.pop() {
            let n = ast.nodes[x as usize];
            let mut last = last;
            if n.a != 0 {
                let p = ast.list(ast.nodes[n.a as usize].a);
                last = p.last().map_or(last, |&s| ast.tokens.data[ast.nodes[s as usize].tok as usize]);
            }
            match ast.tokens.kind[n.tok as usize] {
                b'{' => left.extend(ast.list(n.b).iter().map(|&y| (y, last))),
                b'*' => return Err("a `use` with `*` came or went".into()),
                _ => {
                    let mut name = ast.tokens.data[n.tok as usize];
                    if name == kw::self_ {
                        name = last;
                    }
                    if name == kw::underscore_ {
                        return Err("a `use` of a trait came or went".into());
                    }
                    out.push((kw::use_, name, c, false, false));
                }
            }
        }
        Ok(())
    }

    /// The crates in which code may name what came or went.
    pub(crate) fn seen_by(&self, c: &Change) -> Vec<usize> {
        let mut out = vec![c.krate];
        let mut at = 0;
        while c.public && at < out.len() {
            let of = out[at];
            let users = (0..self.crates.len()).filter(|&k| !out.contains(&k) && self.crates[k].unit.deps.iter().any(|d| d.1 == of));
            out.extend(users.collect::<Vec<_>>());
            at += 1;
        }
        out
    }

    fn expand_calls(&mut self, krate: usize, a: u32, events: Vec<Event>, modules: &[u32]) -> Result<(), String> {
        let place = self.place_in(krate, modules);
        let mut seen = HashSet::new();
        for e in events {
            if !matches!(e.what, What::Call(_)) {
                return Err("an item in a body".into());
            }
            let ast = &self.asts[a as usize];
            let path = Session::path_at(&ast.tokens, ast.nodes[e.node as usize].tok as usize);
            // Which of these is meant depends on the order of the source, which is not followed again.
            if let &[name] = &path[..]
                && seen.insert(name)
                && self.crates[krate].defined.keys().filter(|k| k.1 == name).count() > 1
            {
                return Err("a macro with a name that more than one has".into());
            }
            self.scope.clear();
            self.call(a, e, place.clone());
        }
        self.scope.clear();
        Ok(())
    }
}
