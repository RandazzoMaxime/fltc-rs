//! Names that are given twice.

use std::collections::HashMap;

use ftl_resolve::{TYPE, VALUE};
use ftl_syntax::Kind as K;
use ftl_syntax::lex::kw;

use super::{Inherent, Items};

impl Items<'_, '_> {
    /// The namespaces that an item takes a place in.
    fn spaces(&self, d: u32) -> u8 {
        match self.low.c.r.defs[d as usize].kind {
            K::Fn | K::Const | K::Static => VALUE,
            K::TypeAlias | K::Union | K::Mod | K::Enum | K::Trait => TYPE,
            K::Struct if self.low.c.body_kind(d) == K::Fields => TYPE,
            K::Struct => TYPE | VALUE,
            _ => 0,
        }
    }

    /// The token of a name, and which macro's it is.
    fn written_name(&self, d: u32) -> (u32, u32) {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        (def.name, ast.tokens.from(ast.nodes[def.node as usize].tok))
    }

    /// Items of one module, block or trait, and variants of one enum.
    pub(super) fn duplicates(&mut self) {
        let mut seen: HashMap<(u32, u32, (u32, u32), u8), u32> = HashMap::new();
        for d in self.defs() {
            let def = self.low.c.r.defs[d as usize];
            let around = self.low.c.r.defs[def.parent as usize].kind;
            // Those of impls are looked at with their impls; `const _` has no name.
            if around == K::Impl || def.name == kw::underscore_ {
                continue;
            }
            let spaces = if def.kind == K::Variant { VALUE } else { self.spaces(d) };
            let mut twice = false;
            for space in [TYPE, VALUE] {
                if spaces & space != 0 {
                    twice |= seen.insert((def.parent, def.within, self.written_name(d), space), d).is_some();
                }
            }
            if twice {
                let name = self.name(d);
                self.report("E0428", d, format!("the name `{name}` is defined multiple times"));
            }
        }
    }

    /// Items of one impl, and of two impls of one type.
    pub(super) fn duplicate_items(&mut self, d: u32, others: &mut Inherent) {
        let header = self.low.c.implementation(d);
        let mut seen: HashMap<((u32, u32), u8), u32> = HashMap::new();
        for m in self.low.c.items(d).collect::<Vec<u32>>() {
            let space = self.spaces(m);
            let written = self.written_name(m);
            let name = self.name(m);
            if seen.insert((written, space), m).is_some() {
                let code = if header.of.is_none() { "E0592" } else { "E0201" };
                self.report(code, m, format!("duplicate definitions with name `{name}`"));
                continue;
            }
            if header.of.is_some() {
                continue;
            }
            let Some(key) = ftl_types::items::key(self.low.c.t.kind(header.this)) else { continue };
            let list = others.entry((key, written.0, space)).or_default();
            // Told once, at the first of the two, as rustc does.
            let first = list.iter().position(|&(i, _)| self.same_type(i, d));
            match first {
                Some(k) => {
                    let (_, earlier) = list.remove(k);
                    self.report("E0592", earlier, format!("duplicate definitions with name `{name}`"));
                }
                None => list.push((d, m)),
            }
        }
    }

    /// Whether two impls are written for some same type, and nothing in their bounds could keep them apart.
    fn same_type(&mut self, one: u32, other: u32) -> bool {
        let (a, b) = (self.low.c.implementation(one).this, self.low.c.implementation(other).this);
        a == b || !self.restricted(one) && !self.restricted(other) && self.unify(&mut Default::default(), (false, a), (true, b), [one, other], 0)
    }
    pub(super) fn duplicate_fields(&mut self, d: u32) {
        if self.low.c.body_kind(d) != K::Fields {
            return;
        }
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let body = if def.kind == K::Variant { ast.nodes[def.node as usize].a } else { self.parts(d)[2] };
        let mut seen = vec![];
        for &f in ast.list(ast.nodes[body as usize].a) {
            let Some(f) = self.low.c.r.strip(def.ast, f) else { continue };
            let tok = ast.nodes[f as usize].tok;
            let written = (ast.tokens.data[tok as usize], ast.tokens.from(tok));
            if seen.contains(&written) {
                let name = self.low.c.r.s.names.get(written.0).to_string();
                self.problem("E0124", (def.ast, f), format!("field `{name}` is already declared"));
            }
            seen.push(written);
        }
    }

    /// Generic parameters that are declared twice, here or around here.
    pub(super) fn duplicate_params(&mut self, d: u32) {
        let around = self.low.c.around(d);
        let mut seen = if around != 0 { self.params_of(around) } else { vec![] };
        let outer = seen.len();
        for p in self.params_of(d) {
            // Derives declare parameters of their own, with names like `__H`.
            let made = self.low.c.r.s.names.get(p.0).starts_with("__");
            if !made && seen.iter().enumerate().any(|(k, s)| s.0 == p.0 && (k < outer || s.1 == p.1)) {
                let name = self.low.c.r.s.names.get(p.0).to_string();
                self.problem("E0403", p.2, format!("the name `{name}` is already used for a generic parameter"));
            }
            seen.push(p);
        }
    }
    /// The name of each parameter, which macro wrote it, and where.
    fn params_of(&self, d: u32) -> Vec<(u32, u32, crate::At)> {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let g = self.generics_node(d);
        if g == 0 {
            return vec![];
        }
        let all = ast.list(ast.nodes[g as usize].a).iter().filter_map(|&p| self.low.c.r.strip(def.ast, p));
        all.map(|p| {
            let tok = ast.nodes[p as usize].tok;
            (ast.tokens.data[tok as usize], ast.tokens.from(tok), (def.ast, p))
        })
        .collect()
    }
}
