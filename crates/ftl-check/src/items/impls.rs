//! Impls of traits that do not give what the trait asks for, or give it in another shape.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::items::In;
use ftl_types::ty::*;

use super::Items;

impl Items<'_, '_> {
    pub(super) fn trait_impl(&mut self, d: u32) {
        let header = self.low.c.implementation(d);
        let Some((tr, args)) = header.of else { return };
        if self.low.c.r.defs[tr as usize].kind != K::Trait {
            return;
        }
        let trait_name = self.name(tr);
        let list = self.parts(d);
        self.safety(d, tr, list[4], header.negative, &trait_name);
        if header.negative {
            return;
        }
        let trait_items: Vec<u32> = self.low.c.items(tr).collect();
        let mine: Vec<u32> = self.low.c.items(d).collect();
        let assoc = self.types_given(args, &trait_items, &mine);
        let mut given = vec![];
        for m in mine {
            let def = self.low.c.r.defs[m as usize];
            let name = self.name(m);
            let same = |x: &&u32| self.low.c.r.defs[**x as usize].name == def.name;
            let of = trait_items.iter().filter(same).find(|&&x| self.low.c.r.defs[x as usize].kind == def.kind).or_else(|| trait_items.iter().find(same));
            let Some(&of) = of else {
                let (code, what) = match def.kind {
                    K::Fn => ("E0407", "method"),
                    K::Const => ("E0438", "const"),
                    K::TypeAlias => ("E0437", "type"),
                    _ => continue,
                };
                self.report(code, m, format!("{what} `{name}` is not a member of trait `{trait_name}`"));
                continue;
            };
            if self.low.c.r.defs[of as usize].kind != def.kind {
                let (code, what) = match def.kind {
                    K::Const => ("E0323", "const"),
                    K::Fn => ("E0324", "method"),
                    K::TypeAlias => ("E0325", "type"),
                    _ => continue,
                };
                self.report(code, m, format!("item `{name}` is an associated {what}, which doesn't match its trait `{trait_name}`"));
                continue;
            }
            given.push(of);
            if def.kind == K::TypeAlias && self.lifetimes(m) != self.lifetimes(of) {
                self.report("E0195", m, format!("lifetime parameters or bounds on associated type `{name}` do not match the trait declaration"));
            }
            if def.kind == K::Fn {
                self.method(m, of, args, &assoc, &trait_name);
            }
        }
        self.missing(d, &trait_items, &given);
    }

    /// `<Self as Trait>::Name` for each type that the impl gives, and what it is there.
    fn types_given(&mut self, args: List, trait_items: &[u32], mine: &[u32]) -> Vec<(Ty, Ty)> {
        let mut all = vec![];
        for &m in mine {
            let def = self.low.c.r.defs[m as usize];
            let value = if def.kind == K::TypeAlias { self.parts(m)[3] } else { 0 };
            let named = |&&of: &&u32| self.low.c.r.defs[of as usize].name == def.name && self.low.c.r.defs[of as usize].kind == K::TypeAlias;
            if let Some(&of) = trait_items.iter().find(named)
                && value != 0
                && self.low.c.generics(of).identity.len() == self.low.c.t.get(args).len()
            {
                let written = self.low.c.ty(In { owner: m, body: false, written: true }, def.ast, value);
                all.push((self.low.c.t.make(Kind::Assoc(of, args)), written));
            }
        }
        all
    }

    /// Items of the trait that have no default and that the impl does not give.
    fn missing(&mut self, d: u32, trait_items: &[u32], given: &[u32]) {
        // With specialization, another impl may give them.
        if ["specialization", "min_specialization"].iter().any(|f| self.low.c.has_feature(self.krate, f)) {
            return;
        }
        // A macro that gave nothing may have been meant to give them.
        let list = self.parts(d);
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let unknown = ast.list(list[3]).iter().any(|&x| {
            self.low.c.r.strip(def.ast, x).is_some_and(|x| ast.nodes[x as usize].kind == K::MacroCall && !self.low.c.r.s.inside.contains_key(&(def.ast, x)))
        });
        if unknown {
            return;
        }
        let mut missing = vec![];
        for &x in trait_items {
            let kind = self.low.c.r.defs[x as usize].kind;
            let parts = self.parts(x);
            let default = match kind {
                K::Fn => parts[4] != 0,
                K::Const | K::TypeAlias => parts[3] != 0,
                _ => true,
            };
            if !default && !given.contains(&x) {
                missing.push(format!("`{}`", self.name(x)));
            }
        }
        if !missing.is_empty() {
            self.report("E0046", d, format!("not all trait items implemented, missing: {}", missing.join(", ")));
        }
    }

    fn safety(&mut self, d: u32, tr: u32, words: u32, negative: bool, name: &str) {
        let unsafe_trait = self.parts(tr)[4] & qual::UNSAFE != 0;
        let unsafe_impl = words & qual::UNSAFE != 0;
        if unsafe_trait && !unsafe_impl && !negative {
            self.report("E0200", d, format!("the trait `{name}` requires an `unsafe impl` declaration"));
        }
        // `unsafe impl<#[may_dangle] T> Drop` is for a feature that does it.
        if !unsafe_trait && unsafe_impl && tr != self.low.c.lang.drop {
            self.report("E0199", d, format!("implementing the trait `{name}` is not unsafe"));
        }
    }

    /// How many lifetimes a type in a trait or impl has.
    fn lifetimes(&self, m: u32) -> usize {
        let def = self.low.c.r.defs[m as usize];
        let ast = self.low.c.r.ast(def.ast);
        let g = self.parts(m)[1];
        if g == 0 {
            return 0;
        }
        let params = ast.list(ast.nodes[g as usize].a).iter().filter_map(|&p| self.low.c.r.strip(def.ast, p));
        params.filter(|&p| ast.nodes[p as usize].kind == K::LifetimeParam).count()
    }

    /// How many type and constant parameters a function declares, and the lifetimes in its bounds.
    fn counts(&self, m: u32) -> (usize, usize, bool) {
        let def = self.low.c.r.defs[m as usize];
        let ast = self.low.c.r.ast(def.ast);
        let parts = self.parts(m);
        let (mut types, mut early) = (0, 0);
        if parts[1] != 0 {
            let g = ast.nodes[parts[1] as usize];
            let params: Vec<u32> = ast.list(g.a).iter().filter_map(|&p| self.low.c.r.strip(def.ast, p)).collect();
            types = params.iter().filter(|&&p| matches!(ast.nodes[p as usize].kind, K::TypeParam | K::ConstParam)).count();
            // A lifetime with bounds, or in a `where` clause, belongs to the item and not to its calls.
            let bounded: Vec<u32> = ast.list(g.b).iter().filter_map(|&w| self.low.c.r.strip(def.ast, w)).map(|w| ast.nodes[w as usize].a).collect();
            early = params
                .iter()
                .filter(|&&p| {
                    let n = ast.nodes[p as usize];
                    n.kind == K::LifetimeParam
                        && (!ast.list(n.a).is_empty()
                            || bounded.iter().any(|&w| {
                                let w = ast.nodes[w as usize];
                                w.kind == K::Lifetime && ast.tokens.data[w.tok as usize] == ast.tokens.data[n.tok as usize]
                            }))
                })
                .count();
        }
        let hidden = self.hidden_types(m);
        (types, early, hidden)
    }
    fn hidden_types(&self, m: u32) -> bool {
        let def = self.low.c.r.defs[m as usize];
        let ast = self.low.c.r.ast(def.ast);
        ast.list(self.parts(m)[2]).iter().any(|&p| {
            let Some(p) = self.low.c.r.strip(def.ast, p) else { return false };
            let n = ast.nodes[p as usize];
            n.kind == K::Param && n.b != 0 && ast.nodes[n.b as usize].kind == K::ImplTrait
        })
    }
    fn parameters(&self, m: u32) -> Vec<(bool, u32)> {
        let def = self.low.c.r.defs[m as usize];
        let ast = self.low.c.r.ast(def.ast);
        let all = ast.list(self.parts(m)[2]).iter().filter_map(|&p| self.low.c.r.strip(def.ast, p));
        all.map(|p| (ast.nodes[p as usize].kind == K::SelfParam, ast.nodes[p as usize].b)).collect()
    }

    /// Compares a method with the one of the trait that it stands for.
    fn method(&mut self, m: u32, of: u32, args: List, assoc: &[(Ty, Ty)], trait_name: &str) {
        let name = self.name(m);
        let (mine, theirs) = (self.parameters(m), self.parameters(of));
        let has_self = |p: &[(bool, u32)]| p.first().is_some_and(|p| p.0);
        if has_self(&mine) && !has_self(&theirs) {
            return self.report("E0185", m, format!("method `{name}` has a `self` declaration in the impl, but not in the trait"));
        }
        if !has_self(&mine) && has_self(&theirs) {
            // `this: &Self` in place of `&self` is allowed.
            let sig = self.low.c.sig(m);
            let this = self.low.c.t.get(args).first().copied();
            let takes_self = sig.params.first().is_some_and(|&t| {
                Some(t) == this || matches!(self.low.c.t.kind(t), Kind::Ref(_, u) if Some(u) == this) || matches!(self.low.c.t.kind(t), Kind::Adt(..))
            });
            if !takes_self {
                return self.report("E0186", m, format!("method `{name}` has a `self` declaration in the trait, but not in the impl"));
            }
        }
        if mine.len() != theirs.len() {
            let text = format!("method `{name}` has {} parameters but the declaration in trait `{trait_name}::{name}` has {}", mine.len(), theirs.len());
            return self.report("E0050", m, text);
        }
        if self.parts(m)[5] & qual::UNSAFE != 0 && self.parts(of)[5] & qual::UNSAFE == 0 {
            return self.report("E0053", m, format!("method `{name}` has an incompatible type for trait"));
        }
        let (types, early, hidden) = self.counts(m);
        let (their_types, their_early, their_hidden) = self.counts(of);
        if hidden || their_hidden {
            return;
        }
        if types != their_types {
            let text = format!("associated function `{name}` has {types} type parameters but its trait declaration has {their_types} type parameters");
            return self.report("E0049", m, text);
        }
        if early != their_early {
            return self.report("E0195", m, format!("lifetime parameters or bounds on method `{name}` do not match the trait declaration"));
        }
        // The signature of the trait for this impl, with the parameters of the method in place of its own.
        let own = self.low.c.identity(m);
        let parent = self.low.c.generics(m).parent;
        let mut all = self.low.c.t.get(args).to_vec();
        all.extend_from_slice(&self.low.c.t.get(own)[parent..]);
        if all.len() != self.low.c.generics(of).identity.len() {
            return;
        }
        let all = self.low.c.t.list(&all);
        let (sig, declared) = (self.low.c.sig(m), self.low.c.sig(of));
        if sig.params.len() != declared.params.len() {
            return;
        }
        let def = self.low.c.r.defs[m as usize];
        let ret = self.parts(m)[3];
        let pairs = sig.params.iter().zip(&declared.params).enumerate().map(|(k, (&a, &b))| (a, b, mine[k].1));
        for (a, b, node) in pairs.chain([(sig.ret, declared.ret, ret)]) {
            // Not normalized yet: the impl's own types are those that it says, whatever other impls there
            // may be.
            let b = self.low.c.t.subst(b, all);
            let b = replaced(&mut self.low.c.t, b, assoc);
            let (mut a, b) = (self.low.c.normalize(a), self.low.c.normalize(b));
            // As written, in case it names the impl's types as `Self::Name`.
            if a != b && node != 0 {
                let w = self.low.c.ty(In { owner: m, body: false, written: true }, def.ast, node);
                if self.low.c.t.has(w, ALIAS) {
                    let w = replaced(&mut self.low.c.t, w, assoc);
                    a = self.low.c.normalize(w);
                }
            }
            if a != b && self.is_plain(a) && self.is_plain(b) {
                let at = if node != 0 { (def.ast, node) } else { (def.ast, def.node) };
                return self.problem("E0053", at, format!("method `{name}` has an incompatible type for trait"));
            }
        }
    }

    /// Whether two such types that differ in number really differ: lifetimes, which are not all known, and
    /// what has to be found out are not in it.
    pub(super) fn is_plain(&self, t: Ty) -> bool {
        let t_ = &self.low.c.t;
        let all = |l: List| t_.get(l).iter().all(|&t| self.is_plain(t));
        match t_.kind(t) {
            Kind::Never | Kind::Prim(_) | Kind::Param(..) | Kind::Foreign(_) | Kind::Const(_) | Kind::Wide(..) => true,
            Kind::Adt(_, l) | Kind::Tuple(l) => all(l),
            Kind::Ref(_, t) | Kind::Ptr(_, t) | Kind::Slice(t) => self.is_plain(t),
            Kind::Array(t, n) => self.is_plain(t) && self.is_plain(n),
            _ => false,
        }
    }
}

fn replaced(types: &mut Types, t: Ty, with: &[(Ty, Ty)]) -> Ty {
    match with.iter().find(|w| w.0 == t) {
        Some(w) => w.1,
        None => types.map_parts(t, &mut |types, t| replaced(types, t, with)),
    }
}
