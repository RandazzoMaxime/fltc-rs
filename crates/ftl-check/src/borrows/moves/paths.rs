//! The places whose values come and go on their own, and what is known about each at some point.

use ftl_lower::Low;
use ftl_types::ty::Kind as T;
use ftl_types::ty::Ty;

use super::super::build::part_ty;
use super::super::flow::{End, Flow, L, Op, Part, Place, Step, Value, What};

const NONE: u32 = u32::MAX;

struct Node {
    ty: Ty,
    /// The variant whose fields follow, if this is one.
    variant: Option<u32>,
    /// A union, whose fields come and go together.
    union: bool,
    kids: Vec<(Part, u32)>,
}

/// A tree of places for each variable.
pub struct Paths {
    nodes: Vec<Node>,
    roots: Vec<u32>,
    /// The words of one set.
    words: usize,
}

/// Three sets of paths: those without a value, those that were moved since they had one, and those that ever had one.
#[derive(Clone, Default)]
pub struct State {
    bits: Vec<u64>,
    words: usize,
}

const UNSET: usize = 0;
const MOVED: usize = 1;
const SET: usize = 2;

impl State {
    fn get(&self, set: usize, k: u32) -> bool {
        self.bits[set * self.words + k as usize / 64] >> (k % 64) & 1 != 0
    }
    fn put(&mut self, set: usize, k: u32, on: bool) {
        let (w, bit) = (set * self.words + k as usize / 64, 1u64 << (k % 64));
        match on {
            true => self.bits[w] |= bit,
            false => self.bits[w] &= !bit,
        }
    }
    /// Adds what is true on another way here.
    pub fn join(&mut self, other: &State) -> bool {
        let mut changed = false;
        for (a, b) in self.bits.iter_mut().zip(&other.bits) {
            changed |= *b & !*a != 0;
            *a |= b;
        }
        changed
    }
    pub fn was_moved(&self, k: u32) -> bool {
        self.get(MOVED, k)
    }
    pub fn was_set(&self, k: u32) -> bool {
        self.get(SET, k)
    }
}

impl Paths {
    /// Only what a body moves or sets has a path.
    pub fn new(low: &mut Low, f: &Flow) -> Paths {
        let mut p = Paths { nodes: vec![], roots: vec![NONE; f.locals.len()], words: 0 };
        // And temporaries that patterns take apart.
        let mut matched = vec![false; f.locals.len()];
        for b in &f.blocks {
            for (s, _) in &b.steps {
                if let Step::Touch(at) = s {
                    matched[at.local as usize] = true;
                }
            }
        }
        for (l, local) in f.locals.iter().enumerate() {
            if matches!(local.what, What::Var(..) | What::Param) || local.what == What::Temp && matched[l] {
                p.roots[l] = p.node(local.ty);
            }
        }
        let mut add = |low: &mut Low, at: &Place| p.add(low, at);
        let moved = |o: &Op, low: &mut Low, add: &mut dyn FnMut(&mut Low, &Place)| {
            if let Op::Move(at) = o {
                add(low, at);
            }
        };
        for b in &f.blocks {
            for (s, _) in &b.steps {
                let Step::Assign(to, v) = s else { continue };
                add(low, to);
                match v {
                    Value::Use(o) | Value::Cast(o, _) => moved(o, low, &mut add),
                    Value::Made(_, l) => l.iter().for_each(|x| moved(&x.1, low, &mut add)),
                    Value::Computed(l) => l.iter().for_each(|x| moved(x, low, &mut add)),
                    Value::Ref(..) | Value::Raw(..) | Value::Look(_) => {}
                }
            }
            match &b.end {
                Some((End::Call { args, to, .. }, _)) => {
                    add(low, to);
                    args.iter().for_each(|o| moved(o, low, &mut add));
                }
                Some((End::Branch(Some(o), _), _)) => moved(o, low, &mut add),
                _ => {}
            }
        }
        p.words = p.nodes.len().div_ceil(64).max(1);
        p
    }

    fn node(&mut self, ty: Ty) -> u32 {
        self.nodes.push(Node { ty, variant: None, union: false, kids: vec![] });
        self.nodes.len() as u32 - 1
    }

    fn add(&mut self, low: &mut Low, at: &Place) {
        let mut k = self.roots[at.local as usize];
        if k == NONE {
            return;
        }
        for &part in &at.path {
            if let Some(&(_, next)) = self.nodes[k as usize].kids.iter().find(|x| x.0 == part) {
                k = next;
                continue;
            }
            let (ty, variant) = (self.nodes[k as usize].ty, self.nodes[k as usize].variant);
            // What is behind a reference, some element, and a field of a union are not on their own.
            let own = match (part, low.c.t.kind(ty)) {
                (Part::Deref, _) => low.is_box(ty),
                (Part::Index, _) => false,
                (Part::Element(..) | Part::Rest(..), t) => matches!(t, T::Array(..)),
                (Part::Field(_), T::Adt(d, _)) if low.c.r.defs[d as usize].kind == ftl_syntax::Kind::Union => {
                    self.nodes[k as usize].union = true;
                    false
                }
                _ => true,
            };
            if !own {
                return;
            }
            let next_ty = part_ty(low, ty, variant, part);
            let next = self.node(next_ty);
            if let Part::Variant(v) = part {
                self.nodes[next as usize].variant = Some(v);
            }
            self.nodes[k as usize].kids.push((part, next));
            k = next;
        }
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn root(&self, l: L) -> Option<u32> {
        Some(self.roots[l as usize]).filter(|&k| k != NONE)
    }

    /// The longest path that is a start of the first `len` parts of a place, and whether that is all of them.
    pub fn nearest(&self, p: &Place, len: usize) -> Option<(u32, bool)> {
        let mut k = self.root(p.local)?;
        for part in &p.path[..len] {
            match self.nodes[k as usize].kids.iter().find(|x| x.0 == *part) {
                Some(x) => k = x.1,
                None => return Some((k, false)),
            }
        }
        Some((k, true))
    }

    pub fn is_union(&self, k: u32) -> bool {
        self.nodes[k as usize].union
    }

    /// The path that a move or an assignment of a place changes.
    pub fn whole(&self, p: &Place) -> Option<u32> {
        let (k, all) = self.nearest(p, p.path.len())?;
        (all || self.nodes[k as usize].union).then_some(k)
    }

    /// The same for a closure that borrows a place. Behind a `Box` rustc takes only the parts that the closure uses,
    /// which `captures_of` does not tell.
    pub fn missing_in_closure(&self, state: &State, k: u32, all: bool) -> Option<u32> {
        if state.get(UNSET, k) {
            return Some(k);
        }
        let kids = self.nodes[k as usize].kids.iter().filter(|x| all && x.0 != Part::Deref);
        kids.into_iter().find_map(|x| self.missing_in_closure(state, x.1, true))
    }

    /// `k`, or if `all` of it is needed a path below it, without a value.
    pub fn missing(&self, state: &State, k: u32, all: bool) -> Option<u32> {
        if state.get(UNSET, k) {
            return Some(k);
        }
        if !all {
            return None;
        }
        self.nodes[k as usize].kids.iter().find_map(|x| self.missing(state, x.1, true))
    }

    fn each(&self, state: &mut State, k: u32, to: [Option<bool>; 3]) {
        for (set, on) in to.into_iter().enumerate() {
            if let Some(on) = on {
                state.put(set, k, on);
            }
        }
        for x in &self.nodes[k as usize].kids {
            self.each(state, x.1, to);
        }
    }

    pub fn set(&self, state: &mut State, p: &Place) {
        if let Some(k) = self.whole(p) {
            self.each(state, k, [Some(false), Some(false), Some(true)]);
        }
    }
    pub fn take(&self, state: &mut State, k: u32) {
        self.each(state, k, [Some(true), Some(true), None]);
    }
    pub fn live(&self, state: &mut State, l: L) {
        if let Some(k) = self.root(l) {
            self.each(state, k, [Some(true), Some(false), Some(false)]);
        }
    }
    pub fn dead(&self, state: &mut State, l: L) {
        if let Some(k) = self.root(l) {
            self.each(state, k, [Some(true), Some(false), None]);
        }
    }

    /// At the start, only the parameters have values.
    pub fn entry(&self, f: &Flow) -> State {
        let mut state = State { bits: vec![0; 3 * self.words], words: self.words };
        for l in 0..f.locals.len() as L {
            if let Some(k) = self.root(l) {
                let param = l >= 1 && l <= f.params;
                self.each(&mut state, k, [Some(!param), Some(false), Some(param)]);
            }
        }
        state
    }
}
