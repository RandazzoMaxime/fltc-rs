//! What has to be known about types: whether they are `Copy` or have a destructor, and what their parts are.

use std::collections::HashMap;

use ftl_lower::Low;
use ftl_types::ty::*;

use super::super::flow::{Kind as Kind_, Part, Upvar};

/// Answers for the body being looked at, whose bounds are set.
#[derive(Default)]
pub struct Facts {
    copy: HashMap<Ty, bool>,
    drop: HashMap<Ty, bool>,
    /// Of the closures that were made so far.
    pub upvars: HashMap<u32, Vec<Upvar>>,
    /// Closures that are passed where the bounds say how they are called.
    pub expected: HashMap<u32, Kind_>,
}

impl Facts {
    pub fn is_copy(&mut self, low: &mut Low, t: Ty) -> bool {
        match low.c.t.kind(t) {
            Kind::Prim(_) | Kind::Never | Kind::Ref(false, _) | Kind::Ptr(..) | Kind::FnDef(..) | Kind::FnPtr(..) | Kind::Error | Kind::Pat(..) => true,
            Kind::Var(_) => true,
            Kind::Ref(true, _) => false,
            _ => *self.copy.entry(t).or_insert_with(|| {
                let copy = low.c.lang.copy;
                low.holds(copy, t)
            }),
        }
    }

    /// `!` and enums without variants: a call that gives one does not return.
    pub fn uninhabited(&mut self, low: &mut Low, t: Ty) -> bool {
        match low.c.t.kind(t) {
            Kind::Never => true,
            Kind::Adt(d, _) => low.c.r.defs[d as usize].kind == ftl_syntax::Kind::Enum && low.variants(d).is_empty(),
            _ => false,
        }
    }

    /// Whether something may run when a value of this type goes away.
    pub fn may_drop(&mut self, low: &mut Low, t: Ty) -> bool {
        match low.c.t.kind(t) {
            Kind::Prim(_) | Kind::Never | Kind::Ref(..) | Kind::Ptr(..) | Kind::FnDef(..) | Kind::FnPtr(..) | Kind::Foreign(_) => return false,
            _ => {}
        }
        if let Some(&x) = self.drop.get(&t) {
            return x;
        }
        // A type that contains itself has a `Box` or a `Vec` in between, which have destructors.
        self.drop.insert(t, false);
        let out = !self.is_copy(low, t)
            && match low.c.t.kind(t) {
                Kind::Tuple(l) => low.c.t.get(l).to_vec().into_iter().any(|t| self.may_drop(low, t)),
                Kind::Array(t, _) | Kind::Slice(t) => self.may_drop(low, t),
                Kind::Adt(d, _) if d == low.c.lang.manually_drop || d == low.c.lang.phantom_data => false,
                Kind::Adt(d, args) => {
                    let kind = low.c.r.defs[d as usize].kind;
                    low.drop_impl(d).is_some()
                        || match kind {
                            ftl_syntax::Kind::Union => false,
                            ftl_syntax::Kind::Enum => low.variants(d).into_iter().any(|v| low.field_types(v, args).into_iter().any(|t| self.may_drop(low, t))),
                            _ => low.field_types(d, args).into_iter().any(|t| self.may_drop(low, t)),
                        }
                }
                _ => true,
            };
        self.drop.insert(t, out);
        out
    }
}

/// How a function says that its `k`-th argument is called: by the bounds of its type parameter.
pub fn expected(low: &mut Low, d: u32, k: usize) -> Option<Kind_> {
    let sig = low.c.sig(d);
    let param = *sig.params.get(k)?;
    if !matches!(low.c.t.kind(param), Kind::Param(..)) {
        return None;
    }
    let bounds = low.c.bounds(d);
    let lang = &low.c.lang;
    let (f, f_mut, f_once) = (lang.call, lang.call_mut, lang.fn_once);
    let of = |tr: u32| bounds.traits.iter().any(|b| b.0 == tr && low.c.t.get(b.1).first() == Some(&param));
    match () {
        _ if of(f) => Some(Kind_::Fn),
        _ if of(f_mut) => Some(Kind_::FnMut),
        _ if of(f_once) => Some(Kind_::FnOnce),
        _ => None,
    }
}

/// The type of a part of a value of type `t`; `variant` is the one before a field of an enum.
pub fn part_ty(low: &mut Low, t: Ty, variant: Option<u32>, part: Part) -> Ty {
    match (part, low.c.t.kind(t)) {
        (Part::Deref, _) => low.pointee(t),
        (Part::Field(k), Kind::Adt(d, args)) => {
            let d = variant.and_then(|v| low.variants(d).get(v as usize).copied()).unwrap_or(d);
            low.field_types(d, args).get(k as usize).copied().unwrap_or(ERROR)
        }
        (Part::Field(k), Kind::Tuple(l)) => low.c.t.get(l).get(k as usize).copied().unwrap_or(ERROR),
        // As captured: `low.captures` has `&T` for a `&mut T` that the body only copies.
        (Part::Field(k), Kind::Closure(n, args)) => {
            let ty = low.captures_of(n).list.get(k as usize).map_or(ERROR, |c| c.ty);
            low.mono(ty, args)
        }
        (Part::Variant(_), _) => t,
        (Part::Index | Part::Element(..), Kind::Array(u, _) | Kind::Slice(u)) => u,
        (Part::Rest(..), Kind::Array(u, _) | Kind::Slice(u)) => low.c.t.make(Kind::Slice(u)),
        _ => ERROR,
    }
}
