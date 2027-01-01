//! Who may write an impl, and impls that are there twice.

use std::collections::HashMap;

use ftl_syntax::Kind as K;
use ftl_types::infer::{Need, Tri};
use ftl_types::ty::*;

use super::Items;

/// Parameters of the two impls that are compared, and what each has to be.
#[derive(Default)]
pub(super) struct Same {
    bound: HashMap<(bool, Ty), (bool, Ty)>,
}

impl Items<'_, '_> {
    fn is_local(&self, d: u32) -> bool {
        self.low.c.r.defs[d as usize].krate == self.krate
    }
    fn fundamental(&self, d: u32) -> bool {
        d == self.low.c.lang.owned_box || self.low.c.r.defs[d as usize].attrs != 0 && self.low.attribute(d, "fundamental").is_some()
    }
    /// Whether a type belongs to this crate: `Some(false)` if it is a parameter on its own, which is as bad for an
    /// impl of a foreign trait, and `None` if it is foreign.
    fn owner(&mut self, t: Ty) -> Option<bool> {
        match self.low.c.t.kind(t) {
            // `Box` is fundamental: what it holds counts, unless it is the crate's own.
            Kind::Adt(d, args) if self.fundamental(d) && !self.is_local(d) => {
                let first = self.low.c.t.get(args).first().copied();
                first.and_then(|t| self.owner(t))
            }
            Kind::Adt(d, _) | Kind::Foreign(d) | Kind::Dyn(d, ..) => self.is_local(d).then_some(true),
            Kind::Ref(_, t) => self.owner(t),
            Kind::Param(..) => Some(false),
            // What is not understood is taken to be fine.
            Kind::Assoc(..) | Kind::Opaque(..) | Kind::Error | Kind::Closure(..) => Some(true),
            _ => None,
        }
    }

    /// An impl of no trait, which only the crate of its type may have.
    pub(super) fn inherent_impl(&mut self, d: u32) {
        let header = self.low.c.implementation(d);
        if header.of.is_some() || self.parts(d)[1] != 0 || matches!(&*self.low.c.r.s.crates[self.krate as usize].unit.name, "core" | "std" | "alloc") {
            return;
        }
        match self.low.c.t.kind(header.this) {
            Kind::Adt(of, _) | Kind::Dyn(of, ..) if !self.is_local(of) => {
                self.report("E0116", d, "cannot define inherent `impl` for a type outside of the crate where the type is defined");
            }
            Kind::Param(..) | Kind::Assoc(..) => self.report("E0118", d, "no nominal type found for inherent implementation"),
            _ => {}
        }
    }

    /// Whether this crate may say that these types have this trait.
    pub(super) fn coherent(&mut self, d: u32) {
        let header = self.low.c.implementation(d);
        let Some((tr, args)) = header.of else { return };
        if self.low.c.r.defs[tr as usize].kind != K::Trait {
            return;
        }
        if tr == self.low.c.lang.drop {
            let fine = matches!(self.low.c.t.kind(header.this), Kind::Adt(of, _) if self.is_local(of)) || header.this == ERROR;
            if !fine {
                self.report("E0120", d, "the `Drop` trait may only be implemented for local structs, enums, and unions");
            }
        } else if !self.is_local(tr) {
            let owners: Vec<Option<bool>> = self.low.c.t.get(args).to_vec().into_iter().map(|t| self.owner(t)).collect();
            if owners.iter().all(|o| o.is_none()) {
                self.report("E0117", d, "only traits defined in the current crate can be implemented for types defined outside of the crate");
                return;
            }
        }
        if !header.negative {
            if tr == self.low.c.lang.copy {
                self.copy_impl(d, header.this);
            }
            self.overlap(d, tr, args, header.this);
        }
    }

    fn copy_impl(&mut self, d: u32, this: Ty) {
        let Kind::Adt(of, args) = self.low.c.t.kind(this) else { return };
        let dropped = self.low.c.impls_of(self.low.c.lang.drop).into_iter().any(|i| {
            let other = self.low.c.implementation(i).this;
            matches!(self.low.c.t.kind(other), Kind::Adt(o, _) if o == of)
        });
        if dropped {
            self.report("E0184", d, "the trait `Copy` cannot be implemented for this type; the type has a destructor");
        }
        let parts = if self.low.c.r.defs[of as usize].kind == K::Enum { self.low.variants(of) } else { vec![of] };
        let old = std::mem::replace(&mut self.low.c.i.krate, self.krate);
        let copy = self.low.c.lang.copy;
        let mut bad = false;
        for part in parts {
            for f in self.low.c.fields(part).iter() {
                let t = self.low.c.instantiate(f.ty, args);
                bad |= match self.low.c.t.kind(t) {
                    Kind::Ref(mutable, _) => mutable,
                    Kind::Adt(o, _) if o == self.low.c.lang.owned_box => true,
                    Kind::Slice(_) | Kind::Dyn(..) => true,
                    // With parameters, it depends on the bounds of the impl.
                    Kind::Adt(..) if !self.low.c.t.has(t, PARAM | ALIAS | HIDDEN) => {
                        let l = self.low.c.t.list(&[t]);
                        matches!(self.low.c.holds(Need::Trait(copy, l), 0), Tri::No)
                    }
                    _ => false,
                };
            }
        }
        self.low.c.i.krate = old;
        if bad {
            self.report("E0204", d, "the trait `Copy` cannot be implemented for this type");
        }
    }

    /// Whether an impl has bounds on types without parameters, which may keep it apart from others.
    pub(super) fn restricted(&mut self, d: u32) -> bool {
        let bounds = self.low.c.bounds(d);
        let first = bounds.traits.iter().map(|b| b.1).chain(bounds.equal.iter().map(|b| b.1));
        first.into_iter().any(|l| self.low.c.t.get(l).first().is_some_and(|&t| !self.low.c.t.has(t, PARAM)))
    }

    /// Another impl of the trait for some of the same types.
    fn overlap(&mut self, d: u32, tr: u32, args: List, this: Ty) {
        if ["specialization", "min_specialization", "marker_trait_attr"].iter().any(|f| self.low.c.has_feature(self.krate, f)) {
            return;
        }
        if self.restricted(d) {
            return;
        }
        for other in self.low.c.impls_for(tr, this) {
            // Two of this crate are told once, at the later one.
            if other == d || other > d && self.is_local(other) {
                continue;
            }
            let header = self.low.c.implementation(other);
            let Some((_, theirs)) = header.of else { continue };
            let reserved = self.low.c.r.defs[other as usize].attrs != 0 && self.low.attribute(other, "rustc_reservation_impl").is_some();
            if header.negative || reserved || self.restricted(other) {
                continue;
            }
            let (a, b) = (self.low.c.t.get(args).to_vec(), self.low.c.t.get(theirs).to_vec());
            let mut same = Same::default();
            if a.len() == b.len() && a.iter().zip(&b).all(|(&x, &y)| self.unify(&mut same, (false, x), (true, y), [d, other], 0)) {
                let name = self.name(tr);
                self.report("E0119", d, format!("conflicting implementations of trait `{name}`"));
                return;
            }
        }
    }

    /// Whether two types can be the same, for some types in place of parameters. `false` where that is not sure.
    pub(super) fn unify(&mut self, same: &mut Same, a: (bool, Ty), b: (bool, Ty), impls: [u32; 2], depth: u32) -> bool {
        if depth > 20 {
            return false;
        }
        let (a, b) = (self.followed(same, a), self.followed(same, b));
        // What could not be read is not equal to anything.
        if a.1 == ERROR || b.1 == ERROR {
            return false;
        }
        let (ka, kb) = (self.low.c.t.kind(a.1), self.low.c.t.kind(b.1));
        if a == b {
            return true;
        }
        for (p, to) in [(a, b), (b, a)] {
            if matches!(self.low.c.t.kind(p.1), Kind::Param(..)) {
                let other_is_param = matches!(self.low.c.t.kind(to.1), Kind::Param(..));
                // A parameter with bounds stands for only some types, and which ones is not looked into.
                if !other_is_param && (!self.takes(impls[p.0 as usize], p.1, to.1) || self.occurs(same, p, to, 0)) {
                    continue;
                }
                same.bound.insert(p, to);
                return true;
            }
        }
        let pairs: Vec<(Ty, Ty)> = match (ka, kb) {
            (Kind::Adt(x, l), Kind::Adt(y, m)) if x == y => self.low.c.t.get(l).iter().copied().zip(self.low.c.t.get(m).iter().copied()).collect(),
            (Kind::Tuple(l), Kind::Tuple(m)) if l.1 == m.1 => self.low.c.t.get(l).iter().copied().zip(self.low.c.t.get(m).iter().copied()).collect(),
            (Kind::Ref(x, t), Kind::Ref(y, u)) | (Kind::Ptr(x, t), Kind::Ptr(y, u)) if x == y => vec![(t, u)],
            (Kind::Slice(t), Kind::Slice(u)) => vec![(t, u)],
            (Kind::Array(t, n), Kind::Array(u, m)) => vec![(t, u), (n, m)],
            _ => return false,
        };
        pairs.into_iter().all(|(x, y)| self.unify(same, (a.0, x), (b.0, y), impls, depth + 1))
    }
    fn followed(&self, same: &Same, mut t: (bool, Ty)) -> (bool, Ty) {
        for _ in 0..20 {
            match same.bound.get(&t) {
                Some(&next) if next != t => t = next,
                _ => break,
            }
        }
        t
    }
    /// Whether any type, of those that have a size if need be, can stand for a parameter of an impl.
    fn takes(&mut self, of: u32, param: Ty, t: Ty) -> bool {
        let bounds = self.low.c.bounds(of);
        let sized = self.low.c.lang.sized;
        let free = bounds.traits.iter().all(|b| b.0 == sized || self.low.c.t.get(b.1).first() != Some(&param))
            && bounds.equal.iter().all(|b| self.low.c.t.get(b.1).first() != Some(&param));
        if !free || matches!(self.low.c.t.kind(t), Kind::Assoc(..) | Kind::Opaque(..) | Kind::Error) {
            return false;
        }
        if !self.low.c.is_sized(param) {
            return true;
        }
        // `str`, `Path` and the like cannot stand for a parameter that has a size.
        let l = self.low.c.t.list(&[t]);
        matches!(self.low.c.holds(Need::Trait(sized, l), 0), Tri::Yes)
    }
    fn occurs(&mut self, same: &Same, p: (bool, Ty), t: (bool, Ty), depth: u32) -> bool {
        let t = self.followed(same, t);
        if t == p || depth > 20 {
            return true;
        }
        let parts = match self.low.c.t.kind(t.1) {
            Kind::Adt(_, l) | Kind::Tuple(l) => self.low.c.t.get(l).to_vec(),
            Kind::Ref(_, u) | Kind::Ptr(_, u) | Kind::Slice(u) | Kind::Array(u, _) => vec![u],
            _ => vec![],
        };
        parts.into_iter().any(|u| self.occurs(same, p, (t.0, u), depth + 1))
    }
}
