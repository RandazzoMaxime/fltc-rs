//! Uses of what was moved or never set (E0381, E0382), a second value for what is not `mut` (E0384), moves out of
//! what does not give its parts away (E0507, E0508, E0509), and changes of what may not change (E0594, E0596).
//!
//! The first is a dataflow over paths of places: a local and the fields below it that are moved or set on their own,
//! with three bits each. The others only need the types along a place.

mod names;
mod paths;
mod rules;

use std::collections::HashSet;

use ftl_lower::Low;
use ftl_types::ty::Kind as T;

use super::flow::{Borrow, Callee, End, Flow, L, Op, Place, Step, Value, What};
use crate::{At, Problem};
use paths::{Paths, State};

pub fn check(low: &mut Low, f: &Flow, out: &mut Vec<Problem>) {
    let paths = Paths::new(low, f);
    let mut c = Checker { low, f, paths, out, told: HashSet::new(), report: false, borrowed_by_closure: HashSet::new(), moved_at: vec![], matched: vec![] };
    c.moved_at = vec![None; c.paths.len()];
    c.find_captures();
    c.run();
}

struct Checker<'x, 'a> {
    low: &'x mut Low<'a>,
    f: &'x Flow,
    paths: Paths,
    out: &'x mut Vec<Problem>,
    /// Places that have had an error.
    told: HashSet<(At, L)>,
    /// Whether this is the round after the states are known, which tells what is wrong.
    report: bool,
    /// Temporaries with a borrow that goes into a closure: its body tells what is wrong with it.
    borrowed_by_closure: HashSet<L>,
    /// Where each path was moved, for the note.
    moved_at: Vec<Option<At>>,
    /// What patterns look at, and where that was written: what is wrong with a binding is told there, as by rustc.
    matched: Vec<(&'x Place, At)>,
}

impl<'x> Checker<'x, '_> {
    fn find_captures(&mut self) {
        for b in &self.f.blocks {
            for (s, _) in &b.steps {
                if let Step::Assign(_, Value::Made(t, fields)) = s
                    && matches!(self.low.c.t.kind(*t), T::Closure(..))
                {
                    self.borrowed_by_closure.extend(fields.iter().filter_map(|x| match &x.1 {
                        Op::Move(p) if p.path.is_empty() => Some(p.local),
                        _ => None,
                    }));
                }
            }
        }
    }

    /// Finds the state at the start of each block, then goes over them once more to tell.
    fn run(&mut self) {
        let n = self.f.blocks.len();
        let mut at_start: Vec<Option<State>> = vec![None; n];
        at_start[0] = Some(self.paths.entry(self.f));
        let mut queued = vec![false; n];
        let mut todo = std::collections::VecDeque::from([0usize]);
        queued[0] = true;
        let mut state = State::default();
        while let Some(b) = todo.pop_front() {
            queued[b] = false;
            state.clone_from(at_start[b].as_ref().unwrap());
            for (to, set) in self.block(b, &mut state) {
                let mut after = state.clone();
                if let Some(p) = set {
                    self.paths.set(&mut after, p);
                }
                let changed = match &mut at_start[to as usize] {
                    Some(old) => old.join(&after),
                    none => {
                        *none = Some(after);
                        true
                    }
                };
                if changed && !queued[to as usize] {
                    queued[to as usize] = true;
                    todo.push_back(to as usize);
                }
            }
        }
        self.report = true;
        // What is not reached says nothing.
        for (b, start) in at_start.iter().enumerate() {
            if let Some(start) = start {
                state.clone_from(start);
                self.block(b, &mut state);
            }
        }
    }

    /// Where the pattern was written that looks at a place, if there is one.
    fn looked_at(&self, from: &Place) -> Option<At> {
        let looked = self.matched.iter().rev().find(|(p, _)| p.local == from.local && from.path.starts_with(&p.path));
        looked.map(|x| x.1)
    }

    /// Where to tell that a name cannot take its value from a place.
    fn taken_at(&self, to: &Place, v: &Value, at: At) -> At {
        let Value::Use(Op::Move(from)) = v else { return at };
        let local = &self.f.locals[to.local as usize];
        if local.at != at || !matches!(local.what, What::Var(..)) {
            return at;
        }
        self.looked_at(from).unwrap_or(at)
    }

    /// The steps of a block. Gives the blocks after it, and what is set on the way there.
    fn block(&mut self, b: usize, state: &mut State) -> Vec<(u32, Option<&'x Place>)> {
        let f: &'x Flow = self.f;
        let block = &f.blocks[b];
        for (step, at) in &block.steps {
            match step {
                Step::Assign(to, v) => {
                    self.value(v, to, *at, state);
                    self.assign(to, *at, state);
                }
                Step::Live(l) => self.paths.live(state, *l),
                Step::Dead(l) => self.paths.dead(state, *l),
                // As rustc, `let _ = x` and `match x { _ => .. }` need no value.
                Step::Touch(p) => {
                    if self.report {
                        self.matched.push((p, *at));
                    }
                }
            }
        }
        let Some((end, at)) = &block.end else { return vec![] };
        match end {
            End::Goto(b) | End::Suspend(b) => vec![(*b, None)],
            End::Branch(on, to) => {
                on.iter().for_each(|o| self.op(o, *at, state));
                to.iter().map(|&b| (b, None)).collect()
            }
            End::Call { callee, args, to, next } => {
                if let Callee::Value(o) = callee {
                    self.op(o, *at, state);
                }
                args.iter().for_each(|o| self.op(o, *at, state));
                if to.path.is_empty() && next.is_none() {
                    return vec![];
                }
                if self.report && !to.path.is_empty() {
                    self.changed(to, *at);
                }
                next.iter().map(|&b| (b, Some(to))).collect()
            }
            End::Drop(_, b) => vec![(*b, None)],
            End::Return | End::Unreachable => vec![],
        }
    }

    fn value(&mut self, v: &Value, to: &Place, at: At, state: &mut State) {
        match v {
            Value::Use(o @ Op::Move(_)) => {
                let taken = self.taken_at(to, v, at);
                self.moved(o, at, taken, state);
            }
            Value::Use(o) | Value::Cast(o, _) => self.op(o, at, state),
            Value::Made(_, l) => l.iter().for_each(|x| self.op(&x.1, at, state)),
            Value::Computed(l) => l.iter().for_each(|x| self.op(x, at, state)),
            Value::Ref(b, p) => {
                let mutable = matches!(b, Borrow::Mut { .. } | Borrow::Unique);
                if *b != Borrow::Fake {
                    let how = if self.borrowed_by_closure.contains(&to.local) { "borrow in closure" } else { "borrow" };
                    self.read(p, at, state, how);
                }
                if self.report && mutable && !self.borrowed_by_closure.contains(&to.local) {
                    self.borrowed_mutably(p, at);
                }
            }
            Value::Raw(mutable, p) => {
                self.read(p, at, state, "borrow");
                if self.report && *mutable {
                    self.borrowed_mutably(p, at);
                }
            }
            Value::Look(p) => {
                let at = self.looked_at(p).unwrap_or(at);
                self.read(p, at, state, "use");
            }
        }
    }

    fn op(&mut self, o: &Op, at: At, state: &mut State) {
        match o {
            Op::Copy(p) => self.read(p, at, state, "use"),
            Op::Move(_) => self.moved(o, at, at, state),
            Op::Constant(_) => {}
        }
    }

    fn moved(&mut self, o: &Op, at: At, out_at: At, state: &mut State) {
        let Op::Move(p) = o else { return };
        self.read(p, at, state, "use");
        if self.report {
            self.moved_out(p, out_at);
        }
        if let Some(k) = self.paths.whole(p) {
            self.paths.take(state, k);
            self.moved_at[k as usize] = Some(at);
        }
    }

    /// Something needs the value of a place.
    fn read(&mut self, p: &Place, at: At, state: &State, how: &str) {
        if !self.report {
            return;
        }
        let Some((k, all)) = self.paths.nearest(p, p.path.len()) else { return };
        let bad = match how {
            "borrow in closure" => self.paths.missing_in_closure(state, k, all),
            _ => self.paths.missing(state, k, all),
        };
        if let Some(bad) = bad {
            self.not_there(p, bad, at, state, how);
        }
    }

    fn assign(&mut self, to: &Place, at: At, state: &mut State) {
        if self.report {
            let local = &self.f.locals[to.local as usize];
            if to.path.is_empty() {
                if let What::Var(_, false) = local.what
                    && let Some(k) = self.paths.root(to.local)
                    && state.was_set(k)
                    && self.told.insert((at, to.local))
                {
                    let name = self.name(to);
                    let p = Problem::new("E0384", at, format!("cannot assign twice to immutable variable `{name}`"));
                    self.out.push(p.note(local.at, "first assignment here"));
                }
            } else {
                // The parts around it have to be there.
                if let Some((k, _)) = self.paths.nearest(to, to.path.len() - 1)
                    && !self.paths.is_union(k)
                    && self.paths.missing(state, k, false).is_some()
                {
                    self.not_there(to, k, at, state, "assign to part");
                }
                self.changed(to, at);
            }
        }
        self.paths.set(state, to);
    }

    fn not_there(&mut self, p: &Place, path: u32, at: At, state: &State, how: &str) {
        let local = &self.f.locals[p.local as usize];
        let captured = self.f.closure.is_some() && p.local == 1;
        if !matches!(local.what, What::Var(..) | What::Temp) && !captured || !self.told.insert((at, p.local)) {
            return;
        }
        let name = self.name(p);
        let problem = if state.was_moved(path) {
            let text = match how {
                "borrow" | "borrow in closure" => format!("borrow of moved value: `{name}`"),
                "assign to part" => format!("assign to part of moved value: `{name}`"),
                _ => format!("use of moved value: `{name}`"),
            };
            let p = Problem::new("E0382", at, text);
            match self.moved_at[path as usize] {
                Some(moved) => p.note(moved, "value moved here"),
                None => p,
            }
        } else {
            Problem::new("E0381", at, format!("used binding `{name}` is possibly-uninitialized"))
        };
        self.out.push(problem.note(local.at, "declared here"));
    }
}
