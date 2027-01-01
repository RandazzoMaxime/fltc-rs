//! What the code of a definition names, which the lints of unused code go by.
//!
//! These are facts, not lints: `names` (all that is mentioned), `starts` (what paths start with, and macros),
//! `through` (the ends of paths from `crate`, `self` and `super`), `refs` (the definitions of the crate that paths
//! stand for) and `loose` (the names that only types can tell the meaning of, outside of the body).

use std::collections::BTreeSet;

use ftl_syntax::lex::{IDENT, TEXT};
use ftl_syntax::ast::Id;
use ftl_syntax::lex::kw;
use ftl_syntax::{Ast, Kind as K};

use crate::{Cx, Pass, Rule, syntax};

pub static RULES: &[Rule] = &[Rule { lints: &[], pass: Pass::Item(names) }];

#[derive(Default)]
struct Names {
    names: BTreeSet<u32>,
    starts: BTreeSet<u32>,
    through: BTreeSet<u32>,
    refs: BTreeSet<u32>,
    loose: BTreeSet<u32>,
    /// The body of the function, whose types tell what its paths stand for.
    body: Id,
    in_body: bool,
}

/// Whether a node is an item that has a definition of its own.
pub fn is_item(k: K) -> bool {
    matches!(k, K::Fn | K::Struct | K::Union | K::Enum | K::Trait | K::Impl | K::TypeAlias | K::Const | K::Static | K::Mod)
}

impl Names {
    fn tokens(&mut self, cx: &Cx, a: u32, from: usize, to: usize) {
        let t = &cx.ast(a).tokens;
        for k in from..to.min(t.kind.len()) {
            match t.kind[k] {
                IDENT => {
                    self.names.insert(t.data[k]);
                    self.starts.insert(t.data[k]);
                }
                TEXT => self.in_text(cx, t.start[k], t.start.get(k + 1).copied()),
                _ => {}
            }
        }
    }

    /// `"{name}"` in a format string, and paths in the strings of attributes.
    fn in_text(&mut self, cx: &Cx, at: u32, next: Option<u32>) {
        let s = cx.low.c.r.s;
        // Up to the next token, so that raw strings are read whole.
        let end = next.map_or(s.text.len(), |n| n as usize).max(at as usize);
        let Some(text) = s.text.get(at as usize..end) else { return };
        for word in text.split(|c: char| c != '_' && !c.is_alphanumeric()) {
            if let Some(n) = s.names.find(word.as_bytes()) {
                self.names.insert(n);
                self.starts.insert(n);
                // In a body, what a format string takes is an expression of its own.
                if !self.in_body {
                    self.loose.insert(n);
                }
            }
        }
    }

    /// What a path or a name in a pattern stands for, as far as it is known without types.
    fn resolved(&mut self, cx: &Cx, a: u32, x: Id, segments: &[u32]) {
        let res = cx.low.c.r.at(a, x);
        let rest = res.rest();
        match res.to() {
            ftl_resolve::To::Def(d) if cx.def(d).krate == cx.krate() => _ = self.refs.insert(d),
            _ => {}
        }
        let ast = cx.ast(a);
        if !self.in_body {
            let open = if res.to() == ftl_resolve::To::None { segments.len() } else { rest.min(segments.len()) };
            self.loose.extend(segments[segments.len() - open..].iter().map(|&s| ast.tokens.data[ast.nodes[s as usize].tok as usize]));
        }
    }

    fn walk(&mut self, cx: &mut Cx, a: u32, x: Id, own: bool) {
        let ast: &Ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        if x == self.body && !self.in_body && own {
            self.in_body = true;
            self.walk(cx, a, x, own);
            self.in_body = false;
            return;
        }
        // What `cfg` removed names nothing.
        if n.kind == K::With && cx.low.c.r.strip(a, x).is_none() {
            return;
        }
        let name = |x: Id| ast.tokens.data[ast.nodes[x as usize].tok as usize];
        match n.kind {
            k if is_item(k) && !own => return,
            K::Path => {
                let l = ast.list(n.a);
                if let Some(&first) = l.first() {
                    let first = name(first);
                    self.starts.insert(first);
                    if [kw::crate_, kw::self_, kw::super_, kw::Self_].contains(&first) {
                        self.through.extend(l.iter().map(|&s| name(s)));
                    }
                    self.names.extend(l.iter().map(|&s| name(s)));
                    self.resolved(cx, a, x, l);
                }
            }
            K::Segment => {
                self.names.insert(ast.tokens.data[n.tok as usize]);
            }
            // A constant in a pattern looks like a name that is bound.
            K::Bind => {
                self.names.insert(ast.tokens.data[n.tok as usize]);
                self.starts.insert(ast.tokens.data[n.tok as usize]);
                self.resolved(cx, a, x, &[]);
            }
            K::FieldOf => _ = self.names.insert(ast.tokens.data[n.tok as usize]),
            K::Literal if ast.tokens.kind[n.tok as usize] == TEXT => self.in_text(cx, ast.tokens.start[n.tok as usize], ast.tokens.start.get(n.tok as usize + 1).copied()),
            K::Attr if ast.tokens.kind[n.tok as usize] == b'[' => self.tokens(cx, a, n.tok as usize, ast.tokens.data[n.tok as usize] as usize),
            K::MacroCall => {
                let tokens = &ast.tokens;
                let (from, open) = (tokens.kind.get(n.tok as usize), n.b as usize);
                let _ = from;
                // What it was given counts even if the macro leaves it out.
                if matches!(tokens.kind.get(open), Some(b'(' | b'[' | b'{')) {
                    self.tokens(cx, a, open, tokens.data[open] as usize);
                }
            }
            K::Use => return self.uses(cx, a, x),
            _ => {}
        }
        if let Some(&inside) = cx.low.c.r.s.inside.get(&(a, x))
            && n.kind != K::Mod
        {
            let root = cx.ast(inside).root;
            self.walk(cx, inside, root, true);
        }
        let mut below = vec![];
        syntax::children(ast, x, &mut |y| below.push(y));
        below.into_iter().for_each(|y| self.walk(cx, a, y, false));
    }

    /// What a `use` itself says about other names.
    fn uses(&mut self, cx: &mut Cx, a: u32, x: Id) {
        let ast = cx.ast(a);
        let l = ast.list(ast.nodes[x as usize].a);
        let mut left = vec![(l[1], Vec::<u32>::new(), 0usize)];
        while let Some((t, mut path, from)) = left.pop() {
            let _ = from;
            let n = ast.nodes[t as usize];
            if n.a != 0 {
                path.extend(ast.list(ast.nodes[n.a as usize].a).iter().map(|&s| ast.tokens.data[ast.nodes[s as usize].tok as usize]));
            }
            match ast.tokens.kind[n.tok as usize] {
                b'{' => left.extend(ast.list(n.b).iter().map(|&y| (y, path.clone(), 0))),
                _ => {
                    let relative = path.first().is_some_and(|p| [kw::crate_, kw::self_, kw::super_].contains(p));
                    if relative {
                        self.through.extend(path.iter().copied());
                    }
                    if let Some(&first) = path.first() {
                        // A later `use` may go on from a name that an earlier one brought.
                        if path.len() > 1 {
                            self.starts.insert(first);
                        }
                        self.names.extend(path.iter().copied());
                    }
                }
            }
        }
    }
}

fn names(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let ast = cx.ast(def.ast);
    let mut all = Names::default();
    if def.node == 0 || def.kind == K::File {
        // The crate root, whose items have definitions.
        let root = ast.nodes[ast.root as usize];
        let file = if root.kind == K::With { root.b } else { ast.root };
        syntax::children(ast, file, &mut |_| {});
        let mut items = vec![];
        syntax::children(ast, file, &mut |y| items.push(y));
        items.into_iter().for_each(|y| all.walk(cx, def.ast, y, false));
    } else if def.kind == K::Mod {
        let mut items = vec![];
        syntax::children(ast, def.node, &mut |y| items.push(y));
        if let Some(&file) = cx.low.c.r.s.inside.get(&(def.ast, def.node)) {
            let inner = cx.ast(file);
            let root = inner.nodes[inner.root as usize];
            let mut in_file = vec![];
            syntax::children(inner, if root.kind == K::With { root.b } else { inner.root }, &mut |y| in_file.push(y));
            in_file.into_iter().for_each(|y| all.walk(cx, file, y, false));
        }
        items.into_iter().for_each(|y| all.walk(cx, def.ast, y, false));
    } else if def.kind == K::Impl || def.kind == K::Trait {
        // Without the members, which are looked at by themselves.
        let mut parts = vec![];
        syntax::children(ast, def.node, &mut |y| parts.push(y));
        parts.into_iter().for_each(|y| all.walk(cx, def.ast, y, false));
    } else {
        if def.kind == K::Fn {
            all.body = cx.parts(cx.d)[4];
        }
        all.walk(cx, def.ast, def.node, true);
    }
    // The attributes on it.
    for list in crate::around(cx, def.ast, def.node) {
        for &attr in ast.list(list) {
            all.walk(cx, def.ast, attr, false);
        }
    }
    for (what, set) in [("names", all.names), ("starts", all.starts), ("through", all.through), ("refs", all.refs), ("loose", all.loose)] {
        if !set.is_empty() {
            let numbers: String = set.iter().map(|n| format!(" {n}")).collect();
            cx.fact(format!("{what}{numbers}"));
        }
    }
}
