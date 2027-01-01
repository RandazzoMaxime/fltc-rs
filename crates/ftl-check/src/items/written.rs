//! Generic parameters, lifetimes and `_` in the signatures of items.

use ftl_resolve::To;
use ftl_syntax::Kind as K;

use super::Items;
use super::walk::Written;
use crate::At;

/// A declared generic parameter.
struct Declared {
    node: u32,
    kind: K,
    name: u32,
    id: Option<u32>,
}

impl Items<'_, '_> {
    fn declared(&self, d: u32) -> Vec<Declared> {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let g = self.generics_node(d);
        if g == 0 {
            return vec![];
        }
        let all = ast.list(ast.nodes[g as usize].a).iter().filter_map(|&p| self.low.c.r.strip(def.ast, p));
        all.map(|node| {
            let n = ast.nodes[node as usize];
            let id = match self.low.c.r.at(def.ast, node).to() {
                To::Param(id) => Some(id),
                _ => None,
            };
            Declared { node, kind: n.kind, name: self.lifetime_name(ast.tokens.data[n.tok as usize]), id }
        })
        .collect()
    }

    /// Checks what an item says about types, outside of bodies.
    pub(super) fn written(&mut self, d: u32) {
        let def = self.low.c.r.defs[d as usize];
        let a = def.ast;
        let mut w = Written::default();
        // The places where a lifetime cannot be left out.
        let mut kept = Written::default();
        self.bounds_of(a, self.generics_node(d), &mut w);
        match def.kind {
            K::Fn => return self.signature(d, w),
            K::Struct | K::Union | K::Variant => self.field_types(d, &mut kept),
            K::Enum => {
                let mut fields = Written::default();
                for v in self.low.variants(d) {
                    self.field_types(v, &mut fields);
                }
                self.unused(d, &fields);
            }
            K::TypeAlias => {
                let value = self.parts(d)[3];
                self.ty(a, value, false, &mut kept);
            }
            K::Const => self.ty(a, self.parts(d)[2], true, &mut w),
            K::Static => self.ty(a, self.parts(d)[1], true, &mut w),
            K::Trait => {
                let supers = self.parts(d)[2];
                let ast = self.low.c.r.ast(a);
                ast.list(supers).iter().for_each(|&y| self.ty(a, y, true, &mut w));
            }
            K::Impl => {
                let parts = self.parts(d);
                self.ty(a, parts[1], true, &mut w);
                self.ty(a, parts[2], true, &mut w);
                self.unconstrained(d);
            }
            _ => return,
        }
        if matches!(def.kind, K::Struct | K::Union) {
            self.unused(d, &kept);
        }
        for l in kept.lifetimes.iter().filter(|l| l.name.is_none()) {
            self.problem("E0106", l.at, "missing lifetime specifier");
        }
        for &(at, elides) in &kept.paths {
            if !elides && self.left_out(at) > 0 {
                self.problem("E0106", at, "missing lifetime specifier");
            }
        }
        w.lifetimes.append(&mut kept.lifetimes);
        w.infers.append(&mut kept.infers);
        w.bound.append(&mut kept.bound);
        self.check(d, &w);
    }

    fn field_types(&mut self, d: u32, w: &mut Written) {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let body = if def.kind == K::Variant { ast.nodes[def.node as usize].a } else { self.parts(d)[2] };
        if body == 0 {
            return;
        }
        for &f in ast.list(ast.nodes[body as usize].a) {
            if let Some(f) = self.low.c.r.strip(def.ast, f) {
                let ty = ast.nodes[f as usize].b;
                self.ty(def.ast, ty, false, w);
            }
        }
    }

    /// How many lifetimes a path leaves out.
    fn left_out(&self, (a, x): At) -> usize {
        let ast = self.low.c.r.ast(a);
        let r = self.low.c.r.at(a, x);
        let To::Def(d) = r.to() else { return 0 };
        if r.rest() > 0 || !matches!(self.low.c.r.defs[d as usize].kind, K::Struct | K::Enum | K::Union | K::TypeAlias | K::Trait) {
            return 0;
        }
        let Some(&last) = ast.list(ast.nodes[x as usize].a).last() else { return 0 };
        let given = ast.list(ast.nodes[last as usize].a).iter().any(|&y| ast.nodes[y as usize].kind == K::Lifetime);
        if given { 0 } else { self.declared(d).iter().filter(|p| p.kind == K::LifetimeParam).count() }
    }

    fn signature(&mut self, d: u32, mut w: Written) {
        let def = self.low.c.r.defs[d as usize];
        let a = def.ast;
        let ast = self.low.c.r.ast(a);
        let parts = self.parts(d);
        let mut inputs = Written::default();
        let (mut borrows_self, mut takes_self) = (false, false);
        for &p in ast.list(parts[2]) {
            let Some(p) = self.low.c.r.strip(a, p) else { continue };
            let n = ast.nodes[p as usize];
            if n.kind == K::SelfParam {
                takes_self = true;
                borrows_self |= n.a & 1 != 0 || n.b != 0 && matches!(ast.nodes[n.b as usize].kind, K::Ref | K::RefMut);
                if n.a & 4 != 0 || n.b != 0 {
                    // Its lifetime, if it names one, is not kept.
                    inputs.unknown = true;
                }
            } else if n.kind == K::Param {
                self.ty(a, n.b, false, &mut inputs);
            }
        }
        let mut ret = Written::default();
        self.ty(a, parts[3], false, &mut ret);

        // Without `&self`, what the result borrows from has to be the only lifetime of the parameters.
        let elided = ret.lifetimes.iter().find(|l| l.name.is_none()).map(|l| l.at);
        let elided = elided.or_else(|| ret.paths.iter().find(|p| !p.1 && self.left_out(p.0) > 0).map(|p| p.0));
        if let Some(at) = elided
            && !borrows_self
            && !inputs.unknown
            && !inputs.impl_traits
        {
            let mut named: Vec<u32> = inputs.lifetimes.iter().filter_map(|l| l.name).collect();
            named.sort_unstable();
            named.dedup();
            let paths: usize = inputs.paths.iter().filter(|p| !p.1).map(|p| self.left_out(p.0)).sum();
            let count = named.len() + inputs.lifetimes.iter().filter(|l| l.name.is_none()).count() + paths;
            // `Self` may have lifetimes of its own.
            let mentions_self = takes_self || inputs.paths.iter().any(|&((a, x), _)| matches!(self.low.c.r.at(a, x).to(), To::SelfType(_)));
            if count > 1 || count == 0 && !mentions_self {
                self.problem("E0106", at, "missing lifetime specifier");
            }
        }
        for part in [&mut inputs, &mut ret] {
            w.lifetimes.append(&mut part.lifetimes);
            w.infers.append(&mut part.infers);
            w.bound.append(&mut part.bound);
        }
        self.check(d, &w);
    }

    /// Lifetimes that nothing declares, and `_`.
    fn check(&mut self, d: u32, w: &Written) {
        for &((a, x), _) in &w.paths {
            if let To::Def(of) = self.low.c.r.at(a, x).to() {
                self.unstable((a, x), of);
            }
        }
        let around = self.low.c.around(d);
        let mut names: Vec<u32> = self.declared(d).iter().filter(|p| p.kind == K::LifetimeParam).map(|p| p.name).collect();
        if around != 0 {
            names.extend(self.declared(around).iter().filter(|p| p.kind == K::LifetimeParam).map(|p| p.name));
        }
        names.extend_from_slice(&w.bound);
        // Names outside of ASCII are written in more than one way.
        let odd = |n: u32| !self.low.c.r.s.names.get(n).is_ascii();
        let def = self.low.c.r.defs[d as usize];
        for p in self.declared(d) {
            if p.kind == K::LifetimeParam && matches!(self.low.c.r.s.names.get(p.name), "'_" | "'static") {
                self.problem("E0262", (def.ast, p.node), "invalid lifetime parameter name");
            }
        }
        for l in &w.lifetimes {
            if let Some(name) = l.name
                && !names.contains(&name)
                && !odd(name)
                && self.low.c.r.s.names.get(name) != "'static"
            {
                let text = format!("use of undeclared lifetime name `{}`", self.low.c.r.s.names.get(name));
                self.problem("E0261", l.at, text);
            }
        }
        for &at in &w.infers {
            self.problem("E0121", at, "the placeholder `_` is not allowed within types on item signatures");
        }
        self.defaults(d);
    }

    /// A default may only name the parameters that come before it.
    fn defaults(&mut self, d: u32) {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let all = self.declared(d);
        for (k, p) in all.iter().enumerate() {
            if !matches!(p.kind, K::TypeParam | K::ConstParam) {
                continue;
            }
            let mut w = Written::default();
            self.ty(def.ast, ast.nodes[p.node as usize].b, true, &mut w);
            if w.params.iter().any(|&id| all[k..].iter().any(|q| q.id == Some(id))) {
                self.problem("E0128", (def.ast, p.node), "generic parameter defaults cannot reference type parameters before they are declared");
            }
        }
    }

    /// Parameters of a type that no field mentions.
    fn unused(&mut self, d: u32, fields: &Written) {
        if fields.unknown || d == self.low.c.lang.phantom_data {
            return;
        }
        let def = self.low.c.r.defs[d as usize];
        // What bounds say an associated type is, needs no field. `Self` mentions all of them.
        let mut bounds = Written::default();
        self.bounds_of(def.ast, self.generics_node(d), &mut bounds);
        if fields.paths.iter().any(|&((a, x), _)| matches!(self.low.c.r.at(a, x).to(), To::SelfType(_))) {
            return;
        }
        // A field of an associated type, as `P::Item`, mentions what the bounds of `P` mention.
        let projects = !fields.projected.is_empty();
        for p in self.declared(d) {
            let equal = |id| (bounds.equalities || projects) && bounds.params.contains(&id);
            // Constants may be left unused.
            let (used, what) = match p.kind {
                K::LifetimeParam => (fields.lifetimes.iter().any(|l| l.name == Some(p.name)) || bounds.equalities || projects, "lifetime"),
                K::ConstParam => continue,
                _ => (p.id.is_none_or(|id| fields.params.contains(&id) || equal(id)), "type"),
            };
            if !used {
                let text = format!("{what} parameter `{}` is never used", self.low.c.r.s.names.get(p.name));
                self.problem("E0392", (def.ast, p.node), text);
            }
        }
    }

    /// Parameters of an impl that neither its trait nor its type decides.
    fn unconstrained(&mut self, d: u32) {
        let def = self.low.c.r.defs[d as usize];
        let a = def.ast;
        let parts = self.parts(d);
        let mut header = Written::default();
        self.ty(a, parts[1], true, &mut header);
        self.ty(a, parts[2], true, &mut header);
        // A type alias may leave parameters out.
        let alias =
            header.paths.iter().any(|&((a, x), _)| matches!(self.low.c.r.at(a, x).to(), To::Def(t) if self.low.c.r.defs[t as usize].kind == K::TypeAlias));
        if header.unknown || alias {
            return;
        }
        // What bounds say an associated type is, is decided by what has it.
        let ast = self.low.c.r.ast(a);
        let mut bounds = Written::default();
        self.bounds_of(a, parts[0], &mut bounds);
        let count = |all: &[u32], id| all.iter().filter(|&&x| x == id).count();
        let decided = |id| count(&header.params, id) > count(&header.projected, id);
        // Lifetimes only matter where an associated type needs them.
        let mut values = Written::default();
        for m in self.low.c.items(d).collect::<Vec<u32>>() {
            if self.low.c.r.defs[m as usize].kind == K::TypeAlias {
                let value = self.parts(m)[3];
                self.ty(self.low.c.r.defs[m as usize].ast, value, true, &mut values);
            }
        }
        for p in self.declared(d) {
            let (free, what) = match p.kind {
                K::LifetimeParam => {
                    let named = |w: &Written| w.lifetimes.iter().any(|l| l.name == Some(p.name));
                    (!named(&header) && !(bounds.equalities && named(&bounds)) && named(&values), "lifetime")
                }
                _ => {
                    let free = p.id.is_some_and(|id| !decided(id) && !(bounds.equalities && bounds.params.contains(&id)));
                    (free, if p.kind == K::ConstParam { "const" } else { "type" })
                }
            };
            if free {
                let name = self.low.c.r.s.names.get(ast.tokens.data[ast.nodes[p.node as usize].tok as usize]);
                let text = format!("the {what} parameter `{name}` is not constrained by the impl trait, self type, or predicates");
                self.problem("E0207", (a, p.node), text);
            }
        }
    }
}
