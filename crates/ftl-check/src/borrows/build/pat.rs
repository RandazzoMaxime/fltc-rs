//! Patterns: what they look at, and what they bind.

use ftl_syntax::Kind as K;
use ftl_types::tree::{By, P, Pid};
use ftl_types::ty::*;

use super::super::flow::{Borrow, End, L, Op, Part, Place, Step, Value, What};
use super::{Builder, whole};

impl Builder<'_, '_> {
    /// The local of a variable, which exists from here on.
    pub(super) fn variable(&mut self, v: u32, t: Ty, p: Pid) -> (L, bool) {
        let at = self.tree.pat_spans[p as usize];
        let mutable = self.is_mut(p);
        let l = self.local(t, What::Var(v, mutable), at);
        self.vars.insert(v, l);
        self.push(Step::Live(l));
        (l, self.facts.may_drop(self.low, t))
    }

    /// The names that a pattern binds, each once, with the pattern that binds it.
    fn names(&self, p: Pid, out: &mut Vec<(u32, Pid)>) {
        match &self.tree.pats[p as usize].p {
            P::Wild | P::Value(_) | P::Range(..) => {}
            P::Bind(v, _, sub) => {
                out.push((*v, p));
                sub.iter().for_each(|&x| self.names(x, out));
            }
            P::Adt(_, l) | P::Tuple(l) => l.iter().for_each(|&(_, x)| self.names(x, out)),
            P::Slice(a, r, b) => a.iter().chain(r).chain(b).for_each(|&x| self.names(x, out)),
            // All alternatives bind the same.
            P::Or(l) => l.first().iter().for_each(|&&x| self.names(x, out)),
            P::Deref(x) => self.names(*x, out),
        }
    }

    /// Declares the names of a pattern in a scope; `owns` if their values are destroyed there.
    pub(super) fn declare(&mut self, p: Pid, scope: usize, owns: bool) {
        let mut all = vec![];
        self.names(p, &mut all);
        for (v, q) in all {
            let t = self.tree.pats[q as usize].ty;
            let t = self.tree.locals.iter().find(|l| l.0 == v).map_or(t, |l| l.1);
            let (l, drops) = self.variable(v, t, q);
            self.scopes[scope].push((l, drops && owns));
        }
    }

    /// Puts a reference between each name of a pattern and a guard, which can read but not move or change.
    pub(super) fn hide(&mut self, p: Pid, scope: usize) {
        let mut all = vec![];
        self.names(p, &mut all);
        for (v, _) in all {
            let Some(&l) = self.vars.get(&v) else { continue };
            let of = self.f.locals[l as usize].ty;
            let t = self.reference(false, of);
            let r = self.kept(t, scope);
            self.assign(whole(r), Value::Ref(Borrow::Shared, whole(l)));
            self.guarded.insert(v, r);
        }
    }

    /// Whether some name in a pattern binds in this way.
    pub(super) fn binds(&self, p: Pid, by: By) -> bool {
        let mut all = vec![];
        self.any_names(p, &mut all);
        all.contains(&by)
    }
    fn any_names(&self, p: Pid, out: &mut Vec<By>) {
        match &self.tree.pats[p as usize].p {
            P::Wild | P::Value(_) | P::Range(..) => {}
            P::Bind(_, by, sub) => {
                out.push(*by);
                sub.iter().for_each(|&x| self.any_names(x, out));
            }
            P::Adt(_, l) | P::Tuple(l) => l.iter().for_each(|&(_, x)| self.any_names(x, out)),
            P::Slice(a, r, b) => a.iter().chain(r).chain(b).for_each(|&x| self.any_names(x, out)),
            P::Or(l) => l.iter().for_each(|&x| self.any_names(x, out)),
            P::Deref(x) => self.any_names(*x, out),
        }
    }

    /// The number of the variant that a definition is, if its enum has others.
    fn variant(&self, d: u32) -> Option<(u32, bool)> {
        let def = self.low.c.r.defs[d as usize];
        if def.kind != K::Variant {
            return None;
        }
        let all = self.low.variants(def.parent);
        all.iter().position(|&v| v == d).map(|k| (k as u32, all.len() > 1))
    }

    pub(super) fn refutable(&self, p: Pid) -> bool {
        match &self.tree.pats[p as usize].p {
            P::Wild => false,
            P::Bind(_, _, sub) => sub.is_some_and(|x| self.refutable(x)),
            P::Value(_) | P::Range(..) => true,
            P::Adt(d, l) => self.variant(*d).is_some_and(|v| v.1) || l.iter().any(|&(_, x)| self.refutable(x)),
            P::Tuple(l) => l.iter().any(|&(_, x)| self.refutable(x)),
            P::Slice(a, r, b) => {
                let array = matches!(self.low.c.t.kind(self.tree.pats[p as usize].ty), Kind::Array(..));
                !array && (r.is_none() || !a.is_empty() || !b.is_empty()) || a.iter().chain(b).any(|&x| self.refutable(x))
            }
            P::Or(l) => l.iter().all(|&x| self.refutable(x)),
            P::Deref(x) => self.refutable(*x),
        }
    }

    fn look(&mut self, p: &Place) {
        let l = self.temp(USIZE);
        self.assign(whole(l), Value::Look(p.clone()));
    }

    /// The parts of a value that a pattern is matched against.
    fn parts(&mut self, p: Pid, value: &Place) -> Vec<(Pid, Place)> {
        let tree = self.tree.clone();
        match &tree.pats[p as usize].p {
            P::Adt(d, l) => {
                let base = match self.variant(*d) {
                    Some((v, _)) => value.clone().then(Part::Variant(v)),
                    None => value.clone(),
                };
                l.iter().map(|&(k, x)| (x, base.clone().then(Part::Field(k)))).collect()
            }
            P::Tuple(l) => l.iter().map(|&(k, x)| (x, value.clone().then(Part::Field(k)))).collect(),
            P::Slice(a, r, b) => {
                let (before, after) = (a.len() as u32, b.len() as u32);
                let mut out: Vec<(Pid, Place)> = a.iter().enumerate().map(|(k, &x)| (x, value.clone().then(Part::Element(k as u32, false)))).collect();
                out.extend(r.map(|x| (x, value.clone().then(Part::Rest(before, after)))));
                // In an array, the elements at the end have numbers from the start, too.
                let len = match self.low.c.t.kind(tree.pats[p as usize].ty) {
                    Kind::Array(_, n) => match self.low.c.t.kind(n) {
                        Kind::Const(n) => Some(n as u32),
                        _ => None,
                    },
                    _ => None,
                };
                out.extend(b.iter().enumerate().map(|(k, &x)| {
                    let back = after - k as u32;
                    let part = len.filter(|&n| n >= back).map_or(Part::Element(back, true), |n| Part::Element(n - back, false));
                    (x, value.clone().then(part))
                }));
                out
            }
            P::Deref(x) => vec![(*x, value.clone().then(Part::Deref))],
            P::Or(l) => l.iter().map(|&x| (x, value.clone())).collect(),
            P::Bind(_, _, sub) => sub.iter().map(|&x| (x, value.clone())).collect(),
            P::Wild | P::Value(_) | P::Range(..) => vec![],
        }
    }

    /// Reads what is needed to tell whether a value matches.
    pub(super) fn probe(&mut self, p: Pid, value: &Place) {
        let tree = self.tree.clone();
        let looks = match &tree.pats[p as usize].p {
            P::Value(_) | P::Range(..) => true,
            P::Adt(d, _) => self.variant(*d).is_some_and(|v| v.1),
            P::Slice(..) => !matches!(self.low.c.t.kind(tree.pats[p as usize].ty), Kind::Array(..)),
            _ => false,
        };
        if looks {
            self.at = tree.pat_spans[p as usize];
            self.look(value);
        }
        for (x, part) in self.parts(p, value) {
            self.probe(x, &part);
        }
    }

    /// The same, and goes to `fail` if it may not match.
    pub(super) fn test(&mut self, p: Pid, value: &Place, fail: Option<u32>) {
        self.probe(p, value);
        if let Some(fail) = fail
            && self.refutable(p)
        {
            let yes = self.new_block();
            self.end(End::Branch(None, vec![yes, fail]));
            self.cur = yes;
        }
    }

    /// Gives the names of a pattern their values. A guard only gets to see them.
    pub(super) fn assign_pat(&mut self, p: Pid, value: &Place, guard: bool) {
        let tree = self.tree.clone();
        let pat = &tree.pats[p as usize];
        if let P::Or(l) = &pat.p {
            if !self.binds(p, By::Value) && !self.binds(p, By::Ref) && !self.binds(p, By::RefMut) {
                return;
            }
            let join = self.new_block();
            let blocks: Vec<u32> = l.iter().map(|_| self.new_block()).collect();
            self.end(End::Branch(None, blocks.clone()));
            for (&x, b) in l.iter().zip(blocks) {
                self.cur = b;
                self.assign_pat(x, value, guard);
                self.goto(join);
            }
            self.cur = join;
            return;
        }
        for (x, part) in self.parts(p, value) {
            self.assign_pat(x, &part, guard);
        }
        let P::Bind(v, by, _) = pat.p else { return };
        let Some(&l) = self.vars.get(&v) else { return self.fail("a name that was not declared") };
        self.at = tree.pat_spans[p as usize];
        let t = self.f.locals[l as usize].ty;
        let value = value.clone();
        let v = match by {
            By::Value if guard => Value::Use(Op::Copy(value)),
            By::Value => Value::Use(self.consume(value, t)),
            By::RefMut if !guard => Value::Ref(super::expr::MUT, value),
            _ => Value::Ref(Borrow::Shared, value),
        };
        self.assign(whole(l), v);
    }
}
