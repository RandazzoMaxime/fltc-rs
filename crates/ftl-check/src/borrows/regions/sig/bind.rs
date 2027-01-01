//! One type as written next to the same type of `ftl-types`: which region goes where.

use super::super::{Rv, STATIC, Typed, generics_node, lifetime_names};
use super::{Elided, Reader};
use ftl_resolve::To;
use ftl_syntax::Kind as K;
use ftl_types::ty::{Kind, List, Ty};

impl Reader<'_, '_> {
    /// The region of a lifetime token, or of one that is left out if that is 0.
    pub(super) fn life(&mut self, a: u32, tok: u32) -> Rv {
        let name = (tok != 0).then(|| self.c.r.ast(a).tokens.data[tok as usize]);
        let r = match name.map(|n| (n, self.c.r.s.names.get(n))) {
            Some((_, "'static")) => STATIC,
            Some((n, text)) if text != "'_" => match self.env.lives.iter().rev().find(|l| l.0 == n) {
                Some(l) => l.1,
                // One of a `for<..>`.
                None => return self.cons.fresh(),
            },
            _ => match self.elided {
                Elided::Fresh => {
                    let r = self.cons.fresh();
                    self.env.universal.push(r);
                    r
                }
                Elided::Is(r) => r,
                Elided::Free => return self.cons.fresh(),
            },
        };
        if matches!(self.elided, Elided::Fresh) {
            self.env.inputs.push(r);
        }
        r
    }

    pub(super) fn param(&mut self, k: usize, ty: Ty) -> Vec<Rv> {
        if let Some(Some(t)) = self.env.params.get(k)
            && t.ty == ty
        {
            return t.regs.clone();
        }
        let t = self.regions.fresh(self.c, self.cons, ty);
        if self.env.params.len() <= k {
            self.env.params.resize(k + 1, None);
        }
        if self.env.params[k].is_none() {
            self.env.params[k] = Some(t.clone());
        }
        t.regs
    }

    /// What `Self` is, written as `gen_ty`.
    pub(super) fn self_type(&mut self, gen_ty: Ty, ty: Ty) -> Vec<Rv> {
        if let Kind::Param(k, _) = self.c.t.kind(gen_ty) {
            return self.param(k as usize, ty);
        }
        if let Some(t) = &self.env.self_type
            && t.ty == ty
        {
            return t.regs.clone();
        }
        // The type that the impl around is for. One of its lifetimes that is left out is one for all of the signature.
        let around = self.c.around(self.owner);
        let def = self.c.r.defs[around as usize];
        let regs = if self.env.self_type.is_none() && around != 0 && def.kind == K::Impl {
            let ast = self.c.r.ast(def.ast);
            let this = ast.list(ast.nodes[def.node as usize].a)[2];
            let elided = std::mem::replace(&mut self.elided, Elided::Free);
            let regs = self.bind(def.ast, this, gen_ty, ty);
            self.elided = elided;
            regs
        } else {
            self.unknown(gen_ty, ty)
        };
        self.env.self_type = Some(Typed { ty, regs: regs.clone() });
        regs
    }

    /// The regions of `ty`, which is written as the node `x` and whose type before substitution is `gen_ty`.
    pub(super) fn bind(&mut self, a: u32, x: u32, gen_ty: Ty, ty: Ty) -> Vec<Rv> {
        if x == 0 || self.depth > 30 {
            return self.unknown(gen_ty, ty);
        }
        self.depth += 1;
        let regs = self.bind_at(a, x, gen_ty, ty);
        self.depth -= 1;
        let n = self.regions.count(self.c, ty);
        if regs.len() == n { regs } else { self.cons.vars(n) }
    }
    pub(super) fn bind_at(&mut self, a: u32, x: u32, gen_ty: Ty, ty: Ty) -> Vec<Rv> {
        if let Kind::Param(k, _) = self.c.t.kind(gen_ty) {
            return self.param(k as usize, ty);
        }
        let ast = self.c.r.ast(a);
        let n = ast.nodes[x as usize];
        match (n.kind, self.c.t.kind(gen_ty), self.c.t.kind(ty)) {
            (K::Paren, ..) => self.bind(a, n.a, gen_ty, ty),
            (K::With | K::ForAll, ..) => self.bind(a, n.b, gen_ty, ty),
            (K::Ref | K::RefMut, Kind::Ref(_, g), Kind::Ref(_, t)) => {
                let r = self.life(a, n.b);
                let object = std::mem::replace(&mut self.object, r);
                let mut regs = vec![r];
                regs.extend(self.bind(a, n.a, g, t));
                self.object = object;
                regs
            }
            (K::Slice | K::Array, Kind::Slice(g) | Kind::Array(g, _), Kind::Slice(t) | Kind::Array(t, _))
            | (K::PtrConst | K::PtrMut, Kind::Ptr(_, g), Kind::Ptr(_, t)) => self.bind(a, n.a, g, t),
            (K::TupleType, Kind::Tuple(g), Kind::Tuple(t)) if g.1 == t.1 => {
                let nodes = ast.list(n.a).to_vec();
                let mut regs = vec![];
                for (k, &y) in nodes.iter().enumerate().take(g.1 as usize) {
                    let (g, t) = (self.c.t.at(g, k), self.c.t.at(t, k));
                    regs.extend(self.bind(a, y, g, t));
                }
                regs
            }
            (K::Dyn, Kind::Dyn(tr, ..), Kind::Dyn(..)) => {
                let said = ast.list(n.a).iter().map(|&y| ast.nodes[y as usize]).find(|b| b.kind == K::Lifetime);
                let object = match said {
                    Some(b) => self.life(a, b.tok),
                    None if self.is_static(tr, 0) => STATIC,
                    None => self.object,
                };
                let mut regs = self.unknown(gen_ty, ty);
                if let Some(r) = regs.first_mut() {
                    *r = object;
                }
                regs
            }
            (K::ImplTrait, _, Kind::Opaque(..)) => {
                let regs = self.unknown(gen_ty, ty);
                if let Some(&r) = regs.first() {
                    self.captures(a, x, r);
                }
                regs
            }
            (K::Path, ..) => self.path(a, x, gen_ty, ty),
            _ => self.unknown(gen_ty, ty),
        }
    }

    /// Which lifetimes the `impl Trait` at `x` holds, as `region`.
    pub(super) fn captures(&mut self, a: u32, x: u32, region: Rv) {
        let ast = self.c.r.ast(a);
        let bounds = ast.list(ast.nodes[x as usize].a).to_vec();
        let edition = self.c.r.s.crates[self.c.r.defs[self.owner as usize].krate as usize].unit.edition;
        let mut held: Vec<Rv> = vec![];
        let mut said = false;
        // What is `'static` holds nothing, whatever it mentions.
        let forever = bounds.iter().map(|&b| ast.nodes[b as usize]).filter(|b| b.kind == K::Lifetime);
        if forever.map(|b| self.c.r.s.names.get(ast.tokens.data[b.tok as usize])).any(|n| n == "'static") {
            return;
        }
        for &b in &bounds {
            let b = ast.nodes[b as usize];
            match b.kind {
                K::Lifetime => held.push(self.named(a, b.tok)),
                K::Capture => {
                    said = true;
                    for &l in ast.list(b.a) {
                        let tok = ast.nodes[l as usize].tok;
                        if ast.tokens.kind[tok as usize] == ftl_syntax::lex::LIFETIME {
                            held.push(self.named(a, tok));
                        }
                    }
                }
                _ => {}
            }
        }
        let t = &ast.tokens;
        let from = ast.nodes[x as usize].tok as usize;
        let end = bounds.last().map_or(from, |&b| ast.nodes[b as usize].tok as usize);
        let last = (end..t.len()).take(60).find(|&k| matches!(t.kind[k], b'{' | b';')).unwrap_or(end);
        // Before 2024, what a bound mentions, as far as that can be told simply: with any of it, all of them.
        // Functions of traits always hold all.
        let mentions = (from..last).any(|k| matches!(t.kind[k], b'&' | ftl_syntax::lex::LIFETIME));
        let in_trait = self.c.around(self.owner) != 0 && {
            let around = self.c.r.defs[self.c.around(self.owner) as usize];
            let n = self.c.r.ast(around.ast).nodes[around.node as usize];
            around.kind == K::Trait || self.c.r.ast(around.ast).list(n.a)[1] != 0
        };
        if !said && (edition >= 2024 || mentions || in_trait) {
            held.extend(&self.env.universal);
        }
        self.env.captures.extend(held.into_iter().map(|r| (r, region)));
    }
    pub(super) fn named(&mut self, a: u32, tok: u32) -> Rv {
        let free = match self.elided {
            Elided::Fresh => Elided::Free,
            x => x,
        };
        let elided = std::mem::replace(&mut self.elided, free);
        let r = self.life(a, tok);
        self.elided = elided;
        r
    }

    pub(super) fn path(&mut self, a: u32, x: u32, gen_ty: Ty, ty: Ty) -> Vec<Rv> {
        let ast = self.c.r.ast(a);
        let n = ast.nodes[x as usize];
        let segs = ast.list(n.a);
        let res = self.c.r.at(a, x);
        let Some(&last) = segs.last() else { return self.unknown(gen_ty, ty) };
        let seg = ast.nodes[last as usize];
        let all = if seg.a == 0 { &[][..] } else { ast.list(seg.a) };
        let lives: Vec<u32> = all.iter().map(|&y| ast.nodes[y as usize]).filter(|y| y.kind == K::Lifetime).map(|y| y.tok).collect();
        match res.to() {
            To::SelfType(_) if res.rest() == 0 => self.self_type(gen_ty, ty),
            // `Self::Name` in an impl.
            To::SelfType(d) if res.rest() == 1 && self.c.r.defs[d as usize].kind == K::Impl => {
                let name = ast.tokens.data[seg.tok as usize];
                match self.c.item(d, name, false) {
                    Some(item) => self.associated(item, ty),
                    None => self.unknown(gen_ty, ty),
                }
            }
            To::Def(d) if res.rest() == 0 => {
                let def = self.c.r.defs[d as usize];
                match (def.kind, self.c.t.kind(gen_ty), self.c.t.kind(ty)) {
                    (K::Struct | K::Enum | K::Union, Kind::Adt(gd, _), Kind::Adt(td, _)) if gd == d && td == d => {
                        let count = lifetime_names(self.c, d).len();
                        let mut regs: Vec<Rv> = (0..count).map(|k| self.life(a, lives.get(k).copied().unwrap_or(0))).collect();
                        let written = self.type_args(a, x);
                        let gen_parts = self.regions.shape(self.c, gen_ty).parts;
                        let parts = self.regions.shape(self.c, ty).parts;
                        // `Ref<'a, dyn Trait>` holds one that lives for `'a`.
                        let other = if count == 0 && !self.in_body { STATIC } else { self.cons.fresh() };
                        let object = std::mem::replace(&mut self.object, other);
                        for (k, (g, t)) in gen_parts.iter().zip(&parts).enumerate() {
                            let node = written.get(k).copied().unwrap_or(0);
                            regs.extend(self.bind(a, node, g.0, t.0));
                        }
                        self.object = object;
                        regs
                    }
                    (K::TypeAlias, ..) if self.c.around(d) == 0 => {
                        let g = generics_node(self.c, d);
                        let other = self.c.r.ast(def.ast);
                        let body = other.list(other.nodes[def.node as usize].a)[3];
                        let names = lifetime_names(self.c, d);
                        // With type parameters, the type is not the written one.
                        if g != 0 && other.list(other.nodes[g as usize].a).len() > names.len() || body == 0 {
                            return self.unknown(gen_ty, ty);
                        }
                        let regs: Vec<Rv> = (0..names.len()).map(|k| self.life(a, lives.get(k).copied().unwrap_or(0))).collect();
                        let from = self.env.lives.len();
                        self.env.lives.extend(names.into_iter().zip(regs));
                        let out = self.bind(def.ast, body, gen_ty, ty);
                        self.env.lives.truncate(from);
                        out
                    }
                    _ => self.unknown(gen_ty, ty),
                }
            }
            _ => self.unknown(gen_ty, ty),
        }
    }

    /// The type that an impl gives for an associated type, as `ty`.
    pub(super) fn associated(&mut self, item: u32, ty: Ty) -> Vec<Rv> {
        let def = self.c.r.defs[item as usize];
        let ast = self.c.r.ast(def.ast);
        if def.kind != K::TypeAlias || !lifetime_names(self.c, item).is_empty() {
            let n = self.regions.count(self.c, ty);
            return self.cons.vars(n);
        }
        let body = ast.list(ast.nodes[def.node as usize].a)[3];
        let gen_ty = self.c.alias(item);
        self.bind(def.ast, body, gen_ty, ty)
    }

    /// `ty` where nothing is written for `gen_ty`: only its parameters are those of elsewhere.
    pub(super) fn unknown(&mut self, gen_ty: Ty, ty: Ty) -> Vec<Rv> {
        match self.c.t.kind(gen_ty) {
            Kind::Param(k, _) => return self.param(k as usize, ty),
            Kind::Assoc(item, args) if self.depth < 10 => {
                if let Some(regs) = self.projection(item, args, ty) {
                    return regs;
                }
            }
            _ => {}
        }
        let n = self.regions.count(self.c, ty);
        if n == 0 {
            return vec![];
        }
        let a = self.regions.shape(self.c, gen_ty);
        let b = self.regions.shape(self.c, ty);
        if std::mem::discriminant(&self.c.t.kind(gen_ty)) != std::mem::discriminant(&self.c.t.kind(ty)) || a.parts.len() != b.parts.len() || self.depth > 30 {
            self.regions.lost += 1;
            return self.cons.vars(n);
        }
        self.depth += 1;
        let mut regs = self.cons.vars(b.own.len());
        for (g, t) in a.parts.iter().zip(&b.parts) {
            regs.extend(self.unknown(g.0, t.0));
        }
        self.depth -= 1;
        if regs.len() == n { regs } else { self.cons.vars(n) }
    }

    /// `<T as Trait>::Name`, which is `ty` here: what the impl for `T` says.
    pub(super) fn projection(&mut self, item: u32, args: List, ty: Ty) -> Option<Vec<Rv>> {
        let tr = self.c.around(item);
        if tr == 0 || self.c.r.defs[tr as usize].kind != K::Trait || self.regions.count(self.c, ty) == 0 {
            return None;
        }
        let n = self.c.generics(tr).identity.len();
        let gen_args = self.c.t.get(args).get(..n)?.to_vec();
        let list = self.c.t.list(&self.env.args);
        let typed: Vec<Typed> = gen_args
            .iter()
            .map(|&g| {
                let a = self.c.instantiate(g, list);
                Typed { ty: a, regs: self.unknown(g, a) }
            })
            .collect();
        self.depth += 1;
        let found = self.header(tr, &typed);
        let out = found.and_then(|(i, inner)| {
            let name = self.c.r.defs[item as usize].name;
            let item = self.c.item(i, name, false)?;
            let outer = std::mem::replace(&mut self.env, inner);
            let elided = std::mem::replace(&mut self.elided, Elided::Free);
            let regs = self.associated(item, ty);
            self.env = outer;
            self.elided = elided;
            Some(regs)
        });
        self.depth -= 1;
        out
    }
}
