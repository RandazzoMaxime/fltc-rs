//! Types that contain themselves without a pointer in between, and have no size.

use std::collections::HashSet;

use ftl_syntax::Kind as K;
use ftl_types::ty::*;

use super::Items;

impl Items<'_, '_> {
    pub(super) fn recursive(&mut self, d: u32) {
        let args = self.low.c.identity(d);
        let mut seen = HashSet::new();
        if self.contains(d, args, d, &mut seen, 0) {
            let name = self.name(d);
            self.report("E0072", d, format!("recursive type `{name}` has infinite size"));
        }
    }

    /// Whether a value of the struct or enum `d` has one of `wanted` in it.
    fn contains(&mut self, d: u32, args: List, wanted: u32, seen: &mut HashSet<(u32, List)>, depth: u32) -> bool {
        if depth > 24 || !seen.insert((d, args)) {
            return false;
        }
        let parts = if self.low.c.r.defs[d as usize].kind == K::Enum { self.low.variants(d) } else { vec![d] };
        for part in parts {
            for f in self.low.c.fields(part).iter() {
                // What `B::Owned` is, is not looked for: it is often the parameter behind a pointer.
                if self.low.c.t.has(f.ty, ALIAS) {
                    continue;
                }
                let t = self.low.c.instantiate(f.ty, args);
                if self.holds(t, wanted, seen, depth) {
                    return true;
                }
            }
        }
        false
    }
    fn holds(&mut self, t: Ty, wanted: u32, seen: &mut HashSet<(u32, List)>, depth: u32) -> bool {
        match self.low.c.t.kind(t) {
            Kind::Adt(d, args) => d == wanted || self.contains(d, args, wanted, seen, depth + 1),
            Kind::Array(t, _) => self.holds(t, wanted, seen, depth + 1),
            Kind::Tuple(l) => self.low.c.t.get(l).to_vec().into_iter().any(|t| self.holds(t, wanted, seen, depth + 1)),
            _ => false,
        }
    }
}
