//! What a rule has at hand.

use ftl_expand::BY_TOKEN;
use ftl_lower::Low;
use ftl_syntax::{Ast, Kind as K};
use ftl_types::tree::{Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::levels::{self, Level, Set};
use crate::{Lint, Settings, syntax};

/// Where something was written: tree and node; `NOWHERE` for a note without a place.
pub type At = (u32, u32);
pub const NOWHERE: At = (u32::MAX, u32::MAX);

/// Something that `finish` needs to know: what a definition has to say.
pub struct Fact {
    pub def: u32,
    pub text: String,
}

#[derive(Debug)]
pub struct Finding {
    /// The lint, or `FACT`.
    pub code: &'static str,
    pub level: Level,
    pub at: At,
    pub text: String,
    /// Notes and help: what has no place starts with `note: ` or `help: `.
    pub notes: Vec<(At, String)>,
}

pub const FACT: &str = "fact";

pub struct Cx<'c, 'a> {
    pub low: &'c mut Low<'a>,
    /// The definition that is looked at, or the root of the crate in `finish`.
    pub d: u32,
    pub settings: &'c Settings,
    out: &'c mut Vec<Finding>,
}

impl<'c, 'a> Cx<'c, 'a> {
    pub fn new(low: &'c mut Low<'a>, d: u32, settings: &'c Settings, out: &'c mut Vec<Finding>) -> Self {
        Cx { low, d, settings, out }
    }

    pub fn krate(&self) -> u32 {
        self.low.c.r.defs[self.d as usize].krate
    }
    pub fn ast(&self, a: u32) -> &'a Ast {
        self.low.c.r.ast(a)
    }
    pub fn def(&self, d: u32) -> ftl_resolve::Def {
        self.low.c.r.defs[d as usize]
    }
    /// The parts of the node of a definition.
    pub fn parts(&self, d: u32) -> &'a [u32] {
        let def = self.def(d);
        let ast = self.ast(def.ast);
        ast.list(ast.nodes[def.node as usize].a)
    }
    pub fn name(&self, d: u32) -> &'a str {
        self.low.c.r.s.names.get(self.def(d).name)
    }
    /// What a definition is in; for one in a function, that function.
    pub fn parent(&self, d: u32) -> u32 {
        let p = self.def(d).parent;
        if p != 0 && self.def(p).kind == K::Block {
            return self.low.c.r.body_of.get(&p).copied().unwrap_or(0);
        }
        p
    }
    pub fn text(&self, a: u32, tok: u32) -> &'a str {
        let t = &self.ast(a).tokens;
        self.low.c.r.s.names.get(t.data[tok as usize])
    }
    /// Whether the version of Rust that is asked for has what is new in this one: by the nearest
    /// `#[clippy::msrv = ".."]` around the definition or at the top of the crate, or else by `rust-version`
    /// and `clippy.toml`.
    pub fn msrv_is(&self, major: u32, minor: u32) -> bool {
        match self.msrv_attribute() {
            Some(v) => v >= (major, minor),
            None => self.settings.msrv_is(major, minor),
        }
    }
    fn msrv_attribute(&self) -> Option<(u32, u32)> {
        let written = |a: u32, list: u32| -> Option<(u32, u32)> {
            let ast = self.ast(a);
            ast.list(list).iter().find_map(|&k| {
                // `clippy`, `:`, `:`, `msrv`, `=`, the version.
                let tok = ast.nodes[k as usize].tok;
                let is = |n: u32, word: &str| self.text_or(a, tok + n) == word;
                let at = (0..3).find(|&n| is(n, "clippy"))?;
                if !is(at + 3, "msrv") {
                    return None;
                }
                let text = syntax::snippet(self.low.c.r.s, a, k);
                let mut parts = text.split('"').nth(1)?.split('.').map(|p| p.parse::<u32>().ok());
                Some((parts.next()??, parts.next().flatten().unwrap_or(0)))
            })
        };
        let krate = self.krate();
        let mut d = self.d;
        while d != 0 && self.def(d).krate == krate {
            let def = self.def(d);
            if def.node != 0 {
                for list in levels::around(self.low, def.ast, def.node) {
                    if let Some(v) = written(def.ast, list) {
                        return Some(v);
                    }
                }
            }
            d = self.parent(d);
        }
        let root = self.low.c.r.s.crates[krate as usize].root;
        let n = self.ast(root).nodes[self.ast(root).root as usize];
        if n.kind == K::With { written(root, n.a) } else { None }
    }

    /// Whether a macro wrote a node, and it is not one that was given to the call as it is, as in `println!`.
    pub fn macro_written(&self, (a, x): At) -> bool {
        if !self.from_macro(a) {
            return false;
        }
        let s = self.low.c.r.s;
        let ast = self.ast(a);
        let start = ast.tokens.start[ast.nodes[(x & !BY_TOKEN) as usize].tok as usize];
        let Some(&(mut b, mut y)) = s.outside.get(&a) else { return true };
        while self.from_macro(b) {
            let Some(&outer) = s.outside.get(&b) else { return true };
            (b, y) = outer;
        }
        let call = self.ast(b);
        let open = call.nodes[(y & !BY_TOKEN) as usize].b as usize;
        let t = &call.tokens;
        !(matches!(t.kind.get(open), Some(b'(' | b'[' | b'{')) && (t.start[open]..t.start[t.data[open] as usize]).contains(&start))
    }

    /// Whether a macro wrote the tree, which most lints of clippy pass over.
    pub fn from_macro(&self, a: u32) -> bool {
        self.low.c.r.s.from_macro(a)
    }

    /// Whether a node is as the user wrote it: not in a macro, or in the arguments of one.
    pub fn by_user(&self, at: At) -> bool {
        if !self.from_macro(at.0) {
            return true;
        }
        let ast = self.ast(at.0);
        ast.tokens.from.get(ast.nodes[at.1 as usize].tok as usize).is_none_or(|&mark| mark == 0)
    }

    /// Whether the tree is what a `#[derive]` wrote, which lints leave alone.
    pub fn derived(&self, a: u32) -> bool {
        self.low.c.r.s.made_by.get(a as usize) == Some(&ftl_expand::DERIVED)
    }

    pub fn fact(&mut self, text: String) {
        self.out.push(Finding { code: FACT, level: Level::Allow, at: NOWHERE, text, notes: vec![] });
    }

    /// The level of a lint at a place in the current definition (or in `d`), and the attribute that set it.
    fn level(&self, d: u32, lint: &Lint, at: At) -> (Level, Option<(At, Set)>, bool) {
        let mut level = lint.level;
        let mut from = None;
        let mut flagged = false;
        let mut warnings = false;
        for (l, name) in &self.settings.flags {
            if name == "warnings" {
                warnings = *l >= Level::Deny;
            } else if levels::covers(name, lint) && level != Level::Forbid {
                (level, flagged) = (*l, true);
            }
        }
        let krate = self.def(d).krate;
        let mut lists: Vec<(u32, u32)> = vec![];
        // From the crate to the definition.
        let mut chain = vec![];
        let mut x = d;
        while x != 0 && self.def(x).krate == krate {
            chain.push(x);
            x = self.parent(x);
        }
        let root = self.low.c.r.s.crates[krate as usize].root;
        let of_file = |a: u32| -> Vec<(u32, u32)> {
            let n = self.ast(a).nodes[self.ast(a).root as usize];
            if n.kind == K::With { vec![(a, n.a)] } else { vec![] }
        };
        lists.extend(of_file(root));
        for &x in chain.iter().rev() {
            let def = self.def(x);
            if def.node == 0 {
                continue;
            }
            lists.extend(levels::around(self.low, def.ast, def.node).into_iter().map(|l| (def.ast, l)));
            if def.kind == K::Mod
                && let Some(&file) = self.low.c.r.s.inside.get(&(def.ast, def.node))
            {
                lists.extend(of_file(file));
            }
        }
        // Statements and expressions between the definition and the place.
        let def = self.def(d);
        if at.0 == def.ast && def.node != 0 && at.1 != def.node {
            lists.extend(self.path_to(def.ast, def.node, at.1).into_iter().map(|l| (def.ast, l)));
        }
        for (a, list) in lists {
            for (tok, set) in levels::attributes(self.low, krate, a, list) {
                if levels::covers(&set.name, lint) && level != Level::Forbid {
                    level = set.level;
                    from = Some(((a, tok), set));
                }
            }
        }
        if self.settings.rustc_only && lint.group != crate::Group::Rustc {
            (level, from) = (Level::Allow, None);
        }
        if level == Level::Warn && warnings {
            level = Level::Deny;
        }
        (level, from, flagged)
    }

    /// The attribute lists of the `With` nodes on the way from `from` to `to`.
    fn path_to(&self, a: u32, from: u32, to: u32) -> Vec<u32> {
        let ast = self.ast(a);
        let mut parents = std::collections::HashMap::new();
        syntax::walk(ast, from, &mut |x| {
            syntax::children(ast, x, &mut |y| _ = parents.insert(y, x));
            true
        });
        let mut out = vec![];
        let mut x = to;
        while let Some(&p) = parents.get(&x) {
            if p == from {
                break;
            }
            if ast.nodes[p as usize].kind == K::With {
                out.push(ast.nodes[p as usize].a);
            }
            x = p;
        }
        out.reverse();
        out
    }

    /// Whether a lint would say something here; for work that is not worth doing otherwise.
    pub fn wants(&self, lint: &Lint, at: At) -> bool {
        let (level, from, _) = self.level(self.d, lint, at);
        level != Level::Allow || from.is_some_and(|f| f.1.expect)
    }

    /// Whether an attribute turns a lint off at a place that counts for another: an `expect` is fulfilled by that.
    pub fn suppresses(&mut self, lint: &Lint, at: At) -> bool {
        let (level, from, _) = self.level(self.d, lint, at);
        if let Some((place, set)) = from
            && set.expect
        {
            self.fact(format!("fulfilled {} {}", place.0, place.1));
            return true;
        }
        level == Level::Allow
    }

    pub fn emit(&mut self, lint: &'static Lint, at: At, text: impl Into<String>, notes: Vec<(At, String)>) {
        self.emit_in(self.d, lint, at, text, notes);
    }

    /// For a place that is shown elsewhere than the attributes around it are looked for.
    pub fn emit_shown(&mut self, lint: &'static Lint, level_at: At, shown: At, text: impl Into<String>, notes: Vec<(At, String)>) {
        let before = self.out.len();
        self.emit_in(self.d, lint, level_at, text, notes);
        if let Some(f) = self.out[before..].iter_mut().find(|f| f.code == lint.name) {
            f.at = shown;
        }
    }

    /// Whether the current definition is in an impl of this trait.
    pub fn in_impl_of(&mut self, name: &str, krate: &str) -> bool {
        let mut d = self.d;
        while d != 0 && self.def(d).krate == self.krate() {
            if self.def(d).kind == K::Impl {
                let of = self.low.c.implementation(d).of;
                if of.is_some_and(|(t, _)| self.name(t) == name && self.crate_of(t) == krate) {
                    return true;
                }
            }
            d = self.parent(d);
        }
        false
    }

    /// The same for a place in another definition.
    pub fn emit_in(&mut self, d: u32, lint: &'static Lint, at: At, text: impl Into<String>, notes: Vec<(At, String)>) {
        self.found(d, lint, at, at, text.into(), notes);
    }

    /// Shown at a token; the attributes around `node` set the level.
    pub fn emit_at(&mut self, lint: &'static Lint, node: At, tok: u32, text: impl Into<String>, notes: Vec<(At, String)>) {
        self.emit_of(self.d, lint, node, tok, text, notes);
    }

    /// The same for a place in another definition.
    pub fn emit_of(&mut self, d: u32, lint: &'static Lint, node: At, tok: u32, text: impl Into<String>, notes: Vec<(At, String)>) {
        let at = (u32::MAX, self.low.c.r.s.token_at(node.0, tok));
        self.found(d, lint, node, at, text.into(), notes);
    }

    fn found(&mut self, d: u32, lint: &'static Lint, node: At, at: At, text: String, mut notes: Vec<(At, String)>) {
        let (level, from, flagged) = self.level(d, lint, node);
        if let Some((place, set)) = &from
            && set.expect
        {
            self.fact(format!("fulfilled {} {}", place.0, place.1));
            return;
        }
        if level == Level::Allow {
            return;
        }
        if lint.group != crate::Group::Rustc {
            let short = lint.name.trim_start_matches("clippy::");
            notes.push((NOWHERE, format!("help: for further information visit https://rust-lang.github.io/rust-clippy/master/index.html#{short}")));
        }
        match from {
            Some((place, set)) => {
                let at = (u32::MAX, self.low.c.r.s.token_at(place.0, place.1));
                notes.push((at, "note: the lint level is defined here".into()));
                if set.name != lint.name {
                    notes.push((NOWHERE, format!("note: `#[{}({})]` implied by `#[{}({})]`", level.name(), lint.name, level.name(), set.name)));
                }
            }
            None if flagged => {}
            None => notes.push((NOWHERE, format!("note: `#[{}({})]` on by default", level.name(), lint.name))),
        }
        self.out.push(Finding { code: lint.name, level, at, text, notes });
    }

    // Types.

    pub fn kind(&self, t: Ty) -> Kind {
        self.low.c.t.kind(t)
    }
    /// The type without references.
    pub fn peel(&self, mut t: Ty) -> Ty {
        while let Kind::Ref(_, u) = self.kind(t) {
            t = u;
        }
        t
    }
    /// The name of a struct, enum or union, and of its crate.
    pub fn adt(&self, t: Ty) -> Option<(&'a str, &'a str)> {
        let Kind::Adt(d, _) = self.kind(t) else { return None };
        Some((self.name(d), self.crate_of(d)))
    }
    pub fn crate_of(&self, d: u32) -> &'a str {
        &self.low.c.r.s.crates[self.def(d).krate as usize].unit.name
    }
    /// For a method of an impl without a trait: the type it is on; for one of a trait or its impl: the trait.
    pub fn method_of(&mut self, d: u32) -> Option<MethodOf<'a>> {
        let parent = self.def(d).parent;
        match self.def(parent).kind {
            K::Trait => Some(MethodOf::Trait(self.name(parent), self.crate_of(parent))),
            K::Impl => {
                let i = self.low.c.implementation(parent);
                if let Some((tr, _)) = i.of {
                    return Some(MethodOf::Trait(self.name(tr), self.crate_of(tr)));
                }
                Some(MethodOf::Type(i.this))
            }
            _ => None,
        }
    }
    /// The function that an expression calls, if it names one.
    pub fn called(&self, tree: &Tree, f: Id) -> Option<u32> {
        match self.kind(tree.exprs[f as usize].ty) {
            Kind::FnDef(d, _) => Some(d),
            _ => None,
        }
    }
    /// Whether the definition is a `#[test]` or in a `#[cfg(test)]` module.
    pub fn in_test(&self) -> bool {
        let krate = self.krate();
        if !self.low.c.r.s.crates[krate as usize].unit.test {
            return false;
        }
        let mut x = self.d;
        while x != 0 && self.def(x).krate == krate {
            let def = self.def(x);
            if def.node != 0 {
                for list in levels::around(self.low, def.ast, def.node) {
                    let a = self.ast(def.ast);
                    let text = |k: u32| (a.nodes[k as usize].tok + 1, a.nodes[k as usize].tok + 3);
                    if a.list(list).iter().any(|&k| {
                        let (one, more) = text(k);
                        self.text_or(def.ast, one) == "test" || self.text_or(def.ast, one) == "cfg" && self.text_or(def.ast, more) == "test"
                    }) {
                        return true;
                    }
                }
            }
            x = self.parent(x);
        }
        false
    }
    /// Whether a node of the current definition is in a test.
    pub fn in_test_at(&self, a: u32, x: u32) -> bool {
        if self.in_test() {
            return true;
        }
        if !self.low.c.r.s.crates[self.krate() as usize].unit.test {
            return false;
        }
        levels::around(self.low, a, x).into_iter().any(|list| {
            let ast = self.ast(a);
            ast.list(list).iter().any(|&k| self.text_or(a, ast.nodes[k as usize].tok + 1) == "cfg" && self.text_or(a, ast.nodes[k as usize].tok + 3) == "test")
        })
    }

    /// The word of a token, or nothing if it is none.
    pub fn text_or(&self, a: u32, tok: u32) -> &'a str {
        let t = &self.ast(a).tokens;
        match t.kind.get(tok as usize) {
            Some(&ftl_syntax::lex::IDENT) => self.text(a, tok),
            _ => "",
        }
    }
}

pub enum MethodOf<'a> {
    Type(Ty),
    Trait(&'a str, &'a str),
}

/// What the expressions of a body are in: the one that each is directly in.
pub fn parents(tree: &Tree) -> Vec<Id> {
    use ftl_types::tree::{E, Stmt};
    let mut up = vec![Id::MAX; tree.exprs.len()];
    for (k, x) in tree.exprs.iter().enumerate() {
        let k = k as Id;
        let mut one = |y: Id| up[y as usize] = k;
        match &x.e {
            E::Adt(_, fields, base) => {
                fields.iter().for_each(|f| one(f.1));
                base.iter().for_each(|&y| one(y));
            }
            E::Tuple(l) | E::Array(l) => l.iter().for_each(|&y| one(y)),
            E::Call(f, args) | E::CallTrait(_, f, args) => std::iter::once(f).chain(args.iter()).for_each(|&y| one(y)),
            E::Block(stmts, end) => {
                for s in stmts {
                    match s {
                        Stmt::Let(_, v, other) => v.iter().chain(other).for_each(|&y| one(y)),
                        Stmt::Super(_, v) => v.iter().for_each(|&y| one(y)),
                        Stmt::Expr(y) => one(*y),
                    }
                }
                end.iter().for_each(|&y| one(y));
            }
            E::Match(y, arms) => {
                one(*y);
                arms.iter().for_each(|a| a.1.iter().chain([&a.2]).for_each(|&y| one(y)));
            }
            E::Index(a, b) | E::OverIndex(a, b) | E::Bin(_, a, b) | E::And(a, b) | E::Or(a, b) | E::Assign(a, b) | E::AssignOp(_, a, b) | E::While(_, a, b) => {
                one(*a);
                one(*b);
            }
            E::If(a, b, c) => {
                one(*a);
                one(*b);
                c.iter().for_each(|&y| one(y));
            }
            E::For(_, _, a, _, b) => {
                one(*a);
                one(*b);
            }
            E::Await(y)
            | E::Repeat(y)
            | E::Field(y, _)
            | E::Deref(y)
            | E::OverDeref(y)
            | E::Ref(_, y)
            | E::Raw(_, y)
            | E::Neg(y)
            | E::Not(y)
            | E::Let(_, y)
            | E::Cast(y)
            | E::Coerce(y)
            | E::Never(y)
            | E::Ahead(y)
            | E::Loop(_, y)
            | E::Labeled(_, y)
            | E::Try(y, ..) => one(*y),
            E::Break(_, y) | E::Return(y) | E::Panic(y) => y.iter().for_each(|&y| one(y)),
            _ => {}
        }
    }
    up
}

impl Cx<'_, '_> {
    /// Whether a lint is turned off at a definition.
    pub fn allows(&self, d: u32, lint: &Lint) -> bool {
        let def = self.def(d);
        self.level(d, lint, (def.ast, def.node)).0 == Level::Allow
    }
    /// The definitions of the current crate.
    pub fn defs(&self) -> impl Iterator<Item = u32> + use<> {
        thread_local!(static LAST: std::cell::RefCell<(u32, usize, std::rc::Rc<Vec<u32>>)> = Default::default());
        let krate = self.krate();
        let count = self.low.c.r.defs.len();
        let all = LAST.with(|last| {
            let mut last = last.borrow_mut();
            if (last.0, last.1) != (krate, count) {
                let from = self.low.c.r.roots[krate as usize];
                // Not what `cfg` removed, or what a change took away.
                let is_there = |d: &u32| {
                    let def = self.def(*d);
                    def.krate == krate && (def.node == 0 || !self.low.c.r.s.is_dead(def.ast, self.ast(def.ast).nodes[def.node as usize].tok))
                };
                *last = (krate, count, std::rc::Rc::new((from..count as u32).filter(is_there).collect()));
            }
            last.2.clone()
        });
        (0..all.len()).map(move |k| all[k])
    }
}

/// The attribute lists around the node of a definition.
pub fn around(cx: &Cx, ast: u32, node: u32) -> Vec<u32> {
    if node == 0 { vec![] } else { levels::around(cx.low, ast, node) }
}
