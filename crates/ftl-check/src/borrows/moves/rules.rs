//! What may be changed, and what may be moved out of: the types along a place tell.

use ftl_types::ty::Kind as T;

use super::super::build::part_ty;
use super::super::flow::{Kind, Part, Place, Upvar, What};
use super::Checker;
use crate::{At, Problem};

/// Why a place may not be changed.
#[derive(Clone, Copy)]
enum Why {
    NotMut,
    Shared,
    ConstPointer,
    Captured,
}

impl Checker<'_, '_> {
    /// Whether a place may be changed or borrowed mutably.
    fn unchangeable(&mut self, p: &Place) -> Option<Why> {
        let f = self.f;
        let local = &f.locals[p.local as usize];
        let (mut ok, mut why) = (!matches!(local.what, What::Var(_, false)), Why::NotMut);
        let (mut ty, mut variant) = (local.ty, None);
        // Behind a `&`, a `&mut` does not help.
        let mut shared = false;
        // A capture by reference: its variable has to be `mut`.
        let mut through: Option<Upvar> = None;
        let own = if f.kind == Kind::FnOnce { 0 } else { 1 };
        for (i, &part) in p.path.iter().enumerate() {
            match (part, self.low.c.t.kind(ty)) {
                (Part::Deref, T::Ref(false, _)) => match through.take() {
                    // `captures_of` has `&` for some captures that rustc takes by `&mut`, as of a `Pin` that is
                    // dereferenced: only the variable counts then.
                    Some(u) => (ok, why, shared) = (u.mutable, Why::Captured, false),
                    None => (ok, why, shared) = (false, Why::Shared, true),
                },
                (Part::Deref, T::Ref(true, _)) => {
                    match through.take() {
                        Some(u) => (ok, why, shared) = (u.mutable && !shared, Why::Captured, false),
                        None => ok = !shared,
                    }
                    if !ok && shared {
                        why = Why::Shared;
                    }
                }
                (Part::Deref, T::Ptr(mutable, _)) => (ok, why, shared) = (mutable, Why::ConstPointer, false),
                (Part::Field(k), _) if f.closure.is_some() && p.local == 1 && i == own => {
                    if let Some(&u) = f.upvars.get(k as usize) {
                        // A captured `&mut` that is also looked at is captured by `&` here, not as by rustc.
                        let field = part_ty(self.low, ty, variant, part);
                        if u.by_ref && matches!(self.low.c.t.kind(self.low.pointee(field)), T::Ref(true, _)) {
                            return None;
                        }
                        match u.by_ref {
                            true => through = Some(u),
                            false => (ok, why) = (u.mutable && !shared, Why::Captured),
                        }
                    }
                }
                _ => {}
            }
            ty = part_ty(self.low, ty, variant, part);
            variant = match part {
                Part::Variant(v) => Some(v),
                _ => None,
            };
        }
        (!ok).then_some(why)
    }

    fn reason(&mut self, p: &Place, why: Why) -> String {
        match why {
            Why::Shared => ", which is behind a `&` reference".into(),
            Why::ConstPointer => ", which is behind a `*const` pointer".into(),
            Why::Captured => ", which is a captured variable that may not be changed".into(),
            Why::NotMut => {
                let root = self.name(&Place { local: p.local, path: vec![] });
                match p.path.is_empty() {
                    true => ", as it is not declared as mutable".into(),
                    false => format!(", as `{root}` is not declared as mutable"),
                }
            }
        }
    }

    pub(super) fn changed(&mut self, p: &Place, at: At) {
        let Some(why) = self.unchangeable(p) else { return };
        if self.told.insert((at, p.local)) {
            let (name, why) = (self.name(p), self.reason(p, why));
            let problem = Problem::new("E0594", at, format!("cannot assign to `{name}`{why}"));
            self.out.push(problem.note(self.declared(p), "declared here"));
        }
    }

    pub(super) fn borrowed_mutably(&mut self, p: &Place, at: At) {
        let Some(why) = self.unchangeable(p) else { return };
        if self.told.insert((at, p.local)) {
            let (name, why) = (self.name(p), self.reason(p, why));
            let problem = Problem::new("E0596", at, format!("cannot borrow `{name}` as mutable{why}"));
            self.out.push(problem.note(self.declared(p), "declared here"));
        }
    }

    /// A value is taken out of a place, which not everything allows.
    pub(super) fn moved_out(&mut self, p: &Place, at: At) {
        if p.path.is_empty() {
            return;
        }
        let local = &self.f.locals[p.local as usize];
        let (mut ty, mut variant) = (local.ty, None);
        let mut found = None;
        for (i, &part) in p.path.iter().enumerate() {
            found = match (part, self.low.c.t.kind(ty)) {
                // As rustc, an element of an array or slice behind a reference is told as such.
                (Part::Deref, T::Ref(..) | T::Ptr(..))
                    if matches!(p.path.get(i + 1), Some(Part::Index | Part::Element(..) | Part::Rest(..)))
                        && matches!(self.low.c.t.kind(self.low.pointee(ty)), T::Array(..) | T::Slice(_)) =>
                {
                    Some(("E0508", i + 1, "a non-copy array or slice"))
                }
                (Part::Deref, T::Ref(m, _)) => {
                    Some(("E0507", i + 1, if m { "which is behind a mutable reference" } else { "which is behind a shared reference" }))
                }
                (Part::Deref, T::Ptr(..)) => Some(("E0507", i + 1, "which is behind a raw pointer")),
                (Part::Index, T::Array(..) | T::Slice(_)) => Some(("E0508", i, "a non-copy array or slice")),
                (Part::Element(..) | Part::Rest(..), T::Slice(_)) => Some(("E0508", i, "a non-copy slice")),
                (Part::Field(_), T::Adt(d, _)) if !self.low.is_box(ty) && self.low.drop_impl(d).is_some() => {
                    Some(("E0509", i, "which implements the `Drop` trait"))
                }
                _ => None,
            };
            if found.is_some() {
                break;
            }
            ty = part_ty(self.low, ty, variant, part);
            variant = match part {
                Part::Variant(v) => Some(v),
                _ => None,
            };
        }
        let Some((code, len, what)) = found else { return };
        if !self.told.insert((at, p.local)) {
            return;
        }
        let name = self.name(&Place { local: p.local, path: p.path[..len].to_vec() });
        self.out.push(Problem::new(code, at, format!("cannot move out of `{name}`, {what}")));
    }
}
