//! Items that are not what they have to be, such as impls that leave something out.

mod coherence;
mod consts;
mod features;
mod impls;
mod names;
mod recursive;
mod walk;
mod written;

use std::collections::HashMap;

use ftl_lower::Low;
use ftl_syntax::Kind as K;

use crate::{At, Problem};

/// The members of inherent impls by type, name and space, each with its impl.
type Inherent = HashMap<(u32, u32, u8), Vec<(u32, u32)>>;

struct Items<'a, 'b> {
    low: &'a mut Low<'b>,
    krate: u32,
    out: &'a mut Vec<Problem>,
}

pub fn krate(low: &mut Low, krate: u32, out: &mut Vec<Problem>) {
    let mut items = Items { low, krate, out };
    items.duplicates();
    let mut inherent = HashMap::new();
    for d in items.defs() {
        items.item(d, &mut inherent);
    }
}

/// Checks one item, and what is in it, that came into a crate which was checked before.
pub fn one(low: &mut Low, d: u32, out: &mut Vec<Problem>) {
    low.c.i.krate = low.c.r.defs[d as usize].krate;
    let krate = low.c.r.defs[d as usize].krate;
    let is_in = |low: &Low, mut x: u32| {
        while x != 0 && x != d {
            x = low.c.r.defs[x as usize].parent;
        }
        x == d
    };
    let all: Vec<u32> = (d..low.c.r.defs.len() as u32).filter(|&x| is_in(low, x)).collect();
    let mut items = Items { low, krate, out };
    all.into_iter().for_each(|x| items.item(x, &mut HashMap::new()));
}

impl Items<'_, '_> {
    /// The definitions of the crate.
    fn defs(&self) -> Vec<u32> {
        let from = self.low.c.r.roots[self.krate as usize];
        (from..self.low.c.r.defs.len() as u32).filter(|&d| self.low.c.r.defs[d as usize].krate == self.krate).collect()
    }

    fn item(&mut self, d: u32, inherent: &mut Inherent) {
        let kind = self.low.c.r.defs[d as usize].kind;
        if matches!(kind, K::Struct | K::Union | K::Variant) {
            self.duplicate_fields(d);
        }
        if matches!(kind, K::Struct | K::Union | K::Enum | K::Fn | K::Trait | K::TypeAlias | K::Impl) {
            self.duplicate_params(d);
        }
        if kind == K::Impl {
            self.trait_impl(d);
            self.coherent(d);
            self.inherent_impl(d);
            self.duplicate_items(d, inherent);
        }
        self.written(d);
        self.constants(d);
        self.gated(d);
        if matches!(kind, K::Struct | K::Enum) {
            self.recursive(d);
        }
    }

    /// The node of an item's generics, or 0.
    fn generics_node(&self, d: u32) -> u32 {
        match self.low.c.r.defs[d as usize].kind {
            K::Impl => self.parts(d)[0],
            K::Fn | K::Struct | K::Union | K::Enum | K::Trait | K::TypeAlias | K::Const => self.parts(d)[1],
            _ => 0,
        }
    }

    fn name(&self, d: u32) -> String {
        self.low.c.r.s.names.get(self.low.c.r.defs[d as usize].name).to_string()
    }
    /// The parts of an item's node, see `ftl_syntax::Kind`.
    fn parts(&self, d: u32) -> Vec<u32> {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        ast.list(ast.nodes[def.node as usize].a).to_vec()
    }
    fn problem(&mut self, code: &'static str, at: At, text: impl Into<String>) {
        self.out.push(Problem::new(code, at, text));
    }
    fn report(&mut self, code: &'static str, d: u32, text: impl Into<String>) {
        let def = self.low.c.r.defs[d as usize];
        self.problem(code, (def.ast, def.node), text);
    }
}
