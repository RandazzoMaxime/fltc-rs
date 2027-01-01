//! What is written in the types of a signature.

use ftl_resolve::To;
use ftl_syntax::Kind as K;

use super::Items;
use crate::At;

pub(super) struct Lifetime {
    pub at: At,
    /// `None` where it is left out, also as `'_`.
    pub name: Option<u32>,
}

/// Everything that types, bounds and lengths say.
#[derive(Default)]
pub(super) struct Written {
    /// Those that are bound by the place where they are: `for<..>`.
    pub bound: Vec<u32>,
    pub lifetimes: Vec<Lifetime>,
    /// Paths of types and constants, and whether they are in a function pointer or `Fn(..)`, where lifetimes
    /// can be left out.
    pub paths: Vec<(At, bool)>,
    /// The generic parameters that are named.
    pub params: Vec<u32>,
    pub infers: Vec<At>,
    pub impl_traits: bool,
    /// An associated type is said to be something, as in `Iterator<Item = T>`.
    pub equalities: bool,
    /// Something that could not be looked into.
    pub unknown: bool,
    /// Parameters in projections, which do not decide what they are.
    pub projected: Vec<u32>,
}

impl Items<'_, '_> {
    pub(super) fn ty(&mut self, a: u32, x: u32, elides: bool, w: &mut Written) {
        if x == 0 {
            return;
        }
        let ast = self.low.c.r.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Path => self.path(a, x, elides, w),
            K::Ref | K::RefMut => {
                if n.b != 0 {
                    let l = self.lifetime(a, x, n.b);
                    if l.name.is_some() || !elides {
                        w.lifetimes.push(l);
                    }
                } else if !elides {
                    w.lifetimes.push(Lifetime { at: (a, x), name: None });
                }
                self.ty(a, n.a, elides, w);
            }
            K::PtrConst | K::PtrMut | K::Slice | K::Paren => self.ty(a, n.a, elides, w),
            K::Array => {
                self.ty(a, n.a, elides, w);
                self.length(a, n.b, w);
            }
            K::TupleType | K::Dyn | K::ImplTrait => {
                w.impl_traits |= n.kind == K::ImplTrait;
                ast.list(n.a).iter().for_each(|&y| self.ty(a, y, elides, w));
            }
            K::FnPtr => {
                for &p in ast.list(n.a) {
                    if let Some(p) = self.low.c.r.strip(a, p)
                        && ast.nodes[p as usize].kind == K::Param
                    {
                        self.ty(a, ast.nodes[p as usize].b, true, w);
                    }
                }
                self.ty(a, n.b, true, w);
            }
            K::ForAll => {
                for &p in ast.list(n.a) {
                    if let Some(p) = self.low.c.r.strip(a, p) {
                        w.bound.push(self.lifetime_name(ast.tokens.data[ast.nodes[p as usize].tok as usize]));
                    }
                }
                self.ty(a, n.b, elides, w);
            }
            K::With => {
                if let Some(y) = self.low.c.r.strip(a, x) {
                    self.ty(a, y, elides, w);
                }
            }
            K::Bound => self.ty(a, n.a, elides, w),
            K::Lifetime => {
                let l = self.lifetime(a, x, n.tok);
                if l.name.is_some() || !elides {
                    w.lifetimes.push(l);
                }
            }
            K::MacroCall => match self.low.c.r.s.inside.get(&(a, x)) {
                Some(&b) => self.ty(b, self.low.c.r.ast(b).root, elides, w),
                None => w.unknown = true,
            },
            K::Infer => w.infers.push((a, x)),
            K::Never | K::Capture => {}
            K::Literal | K::Neg | K::Block => self.length(a, x, w),
            _ => w.unknown = true,
        }
    }

    /// A name of a lifetime, the same whether it is written as `'r#a` or `'a`.
    pub(super) fn lifetime_name(&self, name: u32) -> u32 {
        let text = self.low.c.r.s.names.get(name);
        let plain = text.strip_prefix("'r#").and_then(|t| self.low.c.r.s.names.find(format!("'{t}").as_bytes()));
        plain.unwrap_or(name)
    }
    fn lifetime(&self, a: u32, x: u32, tok: u32) -> Lifetime {
        let name = self.low.c.r.ast(a).tokens.data[tok as usize];
        let name = (self.low.c.r.s.names.get(name) != "'_").then(|| self.lifetime_name(name));
        Lifetime { at: (a, x), name }
    }

    fn path(&mut self, a: u32, x: u32, elides: bool, w: &mut Written) {
        let ast = self.low.c.r.ast(a);
        let n = ast.nodes[x as usize];
        let r = self.low.c.r.at(a, x);
        if let To::Param(id) = r.to() {
            w.params.push(id);
            if r.rest() > 0 {
                w.projected.push(id);
            }
        }
        if n.b != 0 {
            let q = ast.nodes[n.b as usize];
            let from = w.params.len();
            self.ty(a, q.a, elides, w);
            self.ty(a, q.b, elides, w);
            w.projected.extend_from_slice(&w.params[from..]);
        }
        w.paths.push(((a, x), elides));
        for &s in ast.list(n.a) {
            let s = ast.nodes[s as usize];
            // `Fn(A) -> B`
            let sugar = ast.tokens.kind.get(s.tok as usize + 1) == Some(&b'(');
            for &arg in ast.list(s.a) {
                let m = ast.nodes[arg as usize];
                if m.kind == K::Assoc {
                    w.equalities = true;
                    let pair = ast.list(m.a);
                    self.ty(a, pair[1], elides || sugar, w);
                    ast.list(m.b).iter().for_each(|&y| self.ty(a, y, elides, w));
                } else {
                    self.ty(a, arg, elides || sugar, w);
                }
            }
            w.equalities |= s.b != 0;
            self.ty(a, s.b, true, w);
        }
    }

    /// The length of an array, or another constant among types.
    fn length(&mut self, a: u32, x: u32, w: &mut Written) {
        let ast = self.low.c.r.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Path => {
                if let To::Param(id) = self.low.c.r.at(a, x).to() {
                    w.params.push(id);
                }
            }
            K::Literal => {}
            K::Paren | K::Neg => self.length(a, n.a, w),
            K::Mul | K::Div | K::Add | K::Sub => {
                self.length(a, n.a, w);
                self.length(a, n.b, w);
            }
            _ => w.unknown = true,
        }
    }

    /// The bounds of generics and `where`, and the defaults and types of parameters.
    pub(super) fn bounds_of(&mut self, a: u32, g: u32, w: &mut Written) {
        if g == 0 {
            return;
        }
        let ast = self.low.c.r.ast(a);
        let n = ast.nodes[g as usize];
        for &p in ast.list(n.a) {
            let Some(p) = self.low.c.r.strip(a, p) else { continue };
            let m = ast.nodes[p as usize];
            match m.kind {
                K::ConstParam => {
                    self.ty(a, m.a, false, w);
                }
                _ => ast.list(m.a).iter().for_each(|&y| self.ty(a, y, true, w)),
            }
        }
        for &p in ast.list(n.b) {
            let Some(p) = self.low.c.r.strip(a, p) else { continue };
            let m = ast.nodes[p as usize];
            self.ty(a, m.a, true, w);
            ast.list(m.b).iter().for_each(|&y| self.ty(a, y, true, w));
        }
    }
}
