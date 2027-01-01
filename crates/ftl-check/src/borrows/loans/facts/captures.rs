//! Closures and constants: what is borrowed in truth, and for how long.

use super::super::super::flow::{Borrow, Callee, End, Flow, L, Op, Part, Place, Step, Value, What};
use super::{Loan, Reader};
use ftl_types::ty::{Kind, Ty, Types};
use std::collections::HashMap;

impl Reader<'_, '_> {
    /// The borrows that a closure is made of.
    pub(super) fn mark(&mut self, closure: u32, ops: &[(u32, Op)]) {
        for (field, o) in ops {
            if let Op::Move(p) = o
                && p.path.is_empty()
            {
                let owned_box = self.low.c.lang.owned_box;
                // What a closure takes of a `Box` or of a shared reference in a field may be more than what
                // rustc takes: nothing is told then.
                let coarse: Vec<bool> = (0..self.out.loans.len())
                    .map(|k| {
                        let of = self.out.loans[k].place.clone();
                        match self.place(&of).map(|t| self.low.c.t.kind(t.ty)) {
                            Some(Kind::Adt(d, _)) => d == owned_box,
                            Some(Kind::Ref(false, _)) => !of.path.is_empty(),
                            _ => false,
                        }
                    })
                    .collect();
                let body = self.all.iter().find(|f| f.closure == Some(closure));
                let parts = body.map(|f| uses_of(&self.low.c.t, self.all, f, *field, 0));
                for (k, mut l) in std::mem::take(&mut self.out.loans).into_iter().enumerate() {
                    if l.holder != p.local {
                        self.out.loans.push(l);
                        continue;
                    }
                    if coarse[k] {
                        // Nor is it known what is borrowed where the closure is made, unless it assigns to all of it.
                        if !body.is_some_and(|f| assigns(f, *field)) {
                            self.out.narrowed.entry(l.from).or_default();
                        }
                        continue;
                    }
                    l.captured = true;
                    // Through a reference, rustc captures the fields that are used, one by one.
                    match &parts {
                        // It only reads it all.
                        Some(Uses::Reads) if l.place.path.last() == Some(&Part::Deref) => {
                            self.out.narrowed.entry(l.from).or_default().push((l.place.clone(), Borrow::Shared));
                            self.out.loans.push(Loan { kind: Borrow::Shared, ..l });
                        }
                        Some(Uses::Fields(parts)) if l.place.path.last() == Some(&Part::Deref) => {
                            for (path, changed) in parts {
                                let mut place = l.place.clone();
                                place.path.extend(path);
                                let kind = if *changed { l.kind } else { Borrow::Shared };
                                self.out.narrowed.entry(l.from).or_default().push((place.clone(), kind));
                                // What is used through a shared reference further down, rustc captures there: it
                                // does not stand in the way of anything here.
                                let shared = (l.place.path.len()..=place.path.len()).any(|k| {
                                    let at = Place { local: place.local, path: place.path[..k].to_vec() };
                                    matches!(self.place(&at).map(|t| self.low.c.t.kind(t.ty)), Some(Kind::Ref(false, _)))
                                });
                                if !shared {
                                    self.out.loans.push(Loan { place, kind, ..l.clone() });
                                }
                            }
                        }
                        _ => self.out.loans.push(l),
                    }
                }
            }
        }
    }

    pub(super) fn is_empty_array(&mut self, t: Ty) -> bool {
        matches!(self.low.c.t.kind(t), Kind::Array(_, n) if matches!(self.low.c.t.kind(n), Kind::Const(0)))
    }

    /// `&5`, `&[1, 2]` and the like borrow what is there for ever.
    pub(super) fn promoted(&mut self) {
        let f = self.f;
        let mut fixed = vec![false; f.locals.len()];
        let mut writes = vec![0u32; f.locals.len()];
        let mut ruled_out = vec![false; f.locals.len()];
        for block in &f.blocks {
            for (step, _) in &block.steps {
                let Step::Assign(to, v) = step else { continue };
                let l = to.local as usize;
                writes[l] += 1;
                let constant = |o: &Op| match o {
                    Op::Constant(_) => true,
                    Op::Copy(p) | Op::Move(p) => p.path.is_empty() && fixed[p.local as usize],
                };
                let is = to.path.is_empty()
                    && f.locals[l].what == What::Temp
                    && match v {
                        Value::Use(o) | Value::Cast(o, _) => constant(o),
                        Value::Made(_, ops) => ops.iter().all(|x| constant(&x.1)),
                        Value::Computed(ops) => ops.iter().all(constant),
                        Value::Ref(_, p) => !p.path.contains(&Part::Deref) && fixed[p.local as usize],
                        _ => false,
                    };
                fixed[l] = is;
                ruled_out[l] |= !is;
                if let Value::Ref(Borrow::Mut { .. } | Borrow::Unique, p) = v
                    && !self.is_empty_array(f.locals[p.local as usize].ty)
                {
                    ruled_out[p.local as usize] = true;
                }
            }
            if let Some((End::Call { callee, args, to, .. }, _)) = &block.end {
                let l = to.local as usize;
                // `&usize::max_value()`: some functions count as constants.
                let promotable = matches!(callee, Callee::Known(t) if matches!(self.low.c.t.kind(*t), Kind::FnDef(d, _) if self.low.c.is_promotable(d)));
                let constant = args.iter().all(|a| match a {
                    Op::Constant(_) => true,
                    Op::Copy(p) | Op::Move(p) => p.path.is_empty() && fixed[p.local as usize],
                });
                if promotable && constant && to.path.is_empty() && f.locals[l].what == What::Temp {
                    writes[l] += 1;
                    fixed[l] = true;
                } else {
                    ruled_out[l] = true;
                }
            }
        }
        let empty: Vec<bool> = f.locals.iter().map(|x| self.is_empty_array(x.ty)).collect();
        self.out.loans.retain(|l| {
            let p = &l.place;
            let k = p.local as usize;
            // `&[]` and `&mut []` are there for ever, too.
            let kind = l.kind == Borrow::Shared || empty[k] && p.path.is_empty();
            !(kind && !p.path.contains(&Part::Deref) && fixed[k] && !ruled_out[k] && writes[k] == 1)
        });
    }
}

/// Whether a closure gives all of what its field `k` refers to a new value.
fn assigns(f: &Flow, k: u32) -> bool {
    f.blocks.iter().flat_map(|b| &b.steps).any(|(step, _)| {
        let Step::Assign(to, _) = step else { return false };
        let from = usize::from(to.path.first() == Some(&Part::Deref));
        to.local == 1 && to.path.get(from..) == Some(&[Part::Field(k), Part::Deref][..])
    })
}

/// What a closure does with what its field refers to.
enum Uses {
    /// It only reads it, as a whole.
    Reads,
    /// It uses these fields of it, and changes some of them or not.
    Fields(Vec<(Vec<Part>, bool)>),
    Anything,
}

/// What a closure does with what its field `k` refers to.
fn uses_of(types: &Types, all: &[Flow], f: &Flow, k: u32, depth: u32) -> Uses {
    // The temporaries that closures inside of it capture, with the closure and the field.
    let mut inner: HashMap<L, (u32, u32)> = HashMap::new();
    for (step, _) in f.blocks.iter().flat_map(|b| &b.steps) {
        if let Step::Assign(_, Value::Made(ty, ops)) = step
            && let Kind::Closure(n, _) = types.kind(*ty)
        {
            for (field, o) in ops {
                if let Op::Move(p) = o
                    && p.path.is_empty()
                {
                    inner.insert(p.local, (n, *field));
                }
            }
        }
    }
    let mut found: Vec<(Vec<Part>, bool)> = vec![];
    let (mut whole, mut changes) = (false, false);
    let mut see = |p: &Place, changed: bool| {
        // `(*_1).k` or `_1.k`, followed by what it refers to.
        let from = usize::from(p.path.first() == Some(&Part::Deref));
        if p.local != 1 || p.path.get(from) != Some(&Part::Field(k)) {
            return;
        }
        changes |= changed;
        if p.path.get(from + 1) != Some(&Part::Deref) {
            whole = true;
            return;
        }
        let path: Vec<Part> = p.path[from + 2..].iter().take_while(|x| matches!(x, Part::Field(_) | Part::Variant(_) | Part::Deref)).copied().collect();
        whole |= path.is_empty();
        match found.iter_mut().find(|x| x.0 == path) {
            Some(x) => x.1 |= changed,
            None => found.push((path, changed)),
        }
    };
    let op = |o: &Op, see: &mut dyn FnMut(&Place, bool)| match o {
        Op::Copy(p) => see(p, false),
        // Moving the reference itself hands it on.
        Op::Move(p) => see(p, p.path.last() != Some(&Part::Deref) && p.path.len() <= 2),
        Op::Constant(_) => {}
    };
    for block in &f.blocks {
        for (step, _) in &block.steps {
            match step {
                Step::Assign(to, v) => {
                    see(to, true);
                    match v {
                        Value::Use(o) | Value::Cast(o, _) => op(o, &mut see),
                        // A closure inside takes it: what that one does with it counts.
                        Value::Ref(kind, p) => match inner.get(&to.local).filter(|_| depth < 4 && to.path.is_empty()) {
                            Some(&(n, field)) => match all.iter().find(|x| x.closure == Some(n)).map(|x| uses_of(types, all, x, field, depth + 1)) {
                                Some(Uses::Reads) => see(p, false),
                                Some(Uses::Fields(parts)) => parts.into_iter().for_each(|(part, changed)| {
                                    let mut p = p.clone();
                                    p.path.extend(part);
                                    see(&p, changed);
                                }),
                                _ => see(p, matches!(kind, Borrow::Mut { .. } | Borrow::Unique)),
                            },
                            None => see(p, matches!(kind, Borrow::Mut { .. } | Borrow::Unique)),
                        },
                        Value::Raw(m, p) => see(p, *m),
                        Value::Look(p) => see(p, false),
                        Value::Made(_, ops) => ops.iter().for_each(|x| op(&x.1, &mut see)),
                        Value::Computed(ops) => ops.iter().for_each(|x| op(x, &mut see)),
                    }
                }
                Step::Touch(p) => see(p, false),
                Step::Live(_) | Step::Dead(_) => {}
            }
        }
        if let Some((End::Call { args, to, .. }, _)) = &block.end {
            args.iter().for_each(|o| op(o, &mut see));
            see(to, true);
        }
    }
    match () {
        _ if !whole && !found.is_empty() => Uses::Fields(found),
        _ if whole && !changes => Uses::Reads,
        _ => Uses::Anything,
    }
}
