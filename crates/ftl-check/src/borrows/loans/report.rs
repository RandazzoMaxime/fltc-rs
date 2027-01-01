//! Follows each borrow as long as it lasts, and the lifetimes of the signature.

use std::collections::{HashMap, HashSet};

use ftl_lower::Low;

use super::super::flow::{Borrow, Callee, End, Flow, Op, Part, Place, Step, Value, What};
use super::super::regions::{Rv, STATIC};
use super::facts::{Facts, Loan};
use super::live::{Live, next};
use super::source;
use crate::{At, Problem};

/// What is done to a place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Borrow,
    /// The first half of a two-phase borrow.
    Reserve,
    BorrowMut,
    Move,
    Write,
}

/// Which region has to outlive which.
struct Graph<'a> {
    out: HashMap<Rv, Vec<(Rv, At)>>,
    facts: &'a Facts,
}

impl Graph<'_> {
    /// All regions that `from` has to outlive, each with how it was found.
    fn from(&self, from: Rv) -> HashMap<Rv, (Rv, At)> {
        let mut found = HashMap::from([(from, (from, (0, 0)))]);
        let mut todo = vec![from];
        let mut k = 0;
        while let Some(&r) = todo.get(k) {
            k += 1;
            for &(s, at) in self.out.get(&r).into_iter().flatten() {
                found.entry(s).or_insert_with(|| {
                    todo.push(s);
                    (r, at)
                });
            }
        }
        found
    }
    /// Whether the signature says that `a` outlives `b`.
    fn given(&self, a: Rv, b: Rv) -> bool {
        let mut seen = HashSet::from([a]);
        let mut todo = vec![a];
        while let Some(r) = todo.pop() {
            if r == b || r == STATIC {
                return true;
            }
            todo.extend(self.facts.declared.iter().filter(|x| x.0 == r && seen.insert(x.1)).map(|x| x.1));
        }
        false
    }
}

pub fn check(low: &mut Low, f: &Flow, facts: &Facts, live: &Live, out: &mut Vec<Problem>) {
    let mut graph = Graph { out: HashMap::new(), facts };
    for &(a, b, at) in &facts.cons.list {
        graph.out.entry(a).or_default().push((b, at));
    }
    signature(f, facts, &graph, out);
    let mut told = HashSet::new();
    for loan in &facts.loans {
        if let Some(p) = follow(low, f, facts, live, &graph, loan)
            && told.insert((p.code, p.at))
        {
            out.push(p);
        }
    }
}

/// What the body does with the lifetimes of its signature that the signature does not say.
fn signature(f: &Flow, facts: &Facts, graph: &Graph, out: &mut Vec<Problem>) {
    if f.closure.is_some() {
        return;
    }
    let mut told = HashSet::new();
    for &u in facts.universal.iter().filter(|&&u| u != STATIC && !facts.opaque.contains(&u)) {
        let found = graph.from(u);
        let parameter = facts.parameters.values().any(|&p| p == u);
        for &v in &facts.universal {
            if v == u || !found.contains_key(&v) || graph.given(u, v) || facts.parameters.values().any(|&p| p == v) {
                continue;
            }
            // The last step of the way that the body took.
            let (mut r, mut at) = (v, facts.at);
            while r != u {
                let (from, step) = found[&r];
                if step != facts.at {
                    at = step;
                    break;
                }
                r = from;
            }
            if !told.insert(at) {
                continue;
            }
            out.push(if parameter {
                let code = if v == STATIC { "E0310" } else { "E0309" };
                Problem::new(code, at, "the parameter type may not live long enough")
            } else if facts.opaque.contains(&v) {
                Problem::new("E0700", at, "hidden type captures lifetime that does not appear in bounds")
            } else if v == STATIC {
                Problem::new("E0521", at, "borrowed data escapes outside of function")
            } else {
                Problem::new("", at, "lifetime may not live long enough")
            });
        }
    }
}

/// Where the borrow `loan` still lasts, something that it does not allow.
fn follow(low: &mut Low, f: &Flow, facts: &Facts, live: &Live, graph: &Graph, loan: &Loan) -> Option<Problem> {
    let reach = graph.from(loan.region);
    let escapes = facts.external.iter().any(|r| reach.contains_key(r));
    let holds = |regs: &[Rv]| regs.iter().any(|r| reach.contains_key(r));
    let used = live.set((0..f.locals.len() as u32).filter(|&l| holds(&facts.locals[l as usize].regs)));
    let dropped = live.set((0..f.locals.len() as u32).filter(|&l| holds(&facts.dropped[l as usize])));
    let lasts = |p: usize| escapes || live.used[p].meets(&used) || live.dropped[p].meets(&dropped);
    // Where the reference gets into the result, if it does.
    let returned = facts.result.iter().filter_map(|r| {
        let (mut r, mut at) = (*r, None);
        while r != loan.region {
            let &(from, step) = reach.get(&r)?;
            at = at.or((step != facts.at).then_some(step));
            r = from;
        }
        reach.get(&r).map(|_| at.unwrap_or(loan.at))
    });
    let returned = returned.into_iter().next();

    // A two-phase borrow is as a shared one until the reference is first used.
    let two_phase = loan.kind == Borrow::Mut { two_phase: true };
    // The other two-phase borrows: what they borrow is taken for themselves when they are first used.
    let pending: Vec<&Loan> = facts.loans.iter().filter(|l| l.kind == Borrow::Mut { two_phase: true } && l.from != loan.from).collect();
    let mut todo = vec![(loan.from.0, loan.from.1 + 1, !two_phase)];
    let mut seen = HashSet::new();
    while let Some((b, from, mut active)) = todo.pop() {
        let block = &f.blocks[b as usize];
        let mut k = from as usize;
        loop {
            let p = live.base[b as usize] as usize + k;
            if !lasts(p) {
                break;
            }
            let mut bad = None;
            let mut see = |access: Access, place: &Place, at: At, active: bool| {
                if bad.is_none() && conflicts(loan, access, place, active) {
                    bad = Some((access, at));
                }
            };
            let uses = |o: &Op| matches!(o, Op::Copy(x) | Op::Move(x) if x.local == loan.holder);
            let activates = |o: &Op| match o {
                Op::Copy(x) | Op::Move(x) if x.path.is_empty() => pending.iter().find(|l| l.holder == x.local),
                _ => None,
            };
            let gone = |l: u32| l == loan.place.local && loan.behind.is_none();
            let kills = |to: &Place| to.local == loan.place.local && loan.place.path.starts_with(&to.path);
            let mut killed = false;
            let mut dead = None;
            if let Some((step, at)) = block.steps.get(k) {
                let at = *at;
                match step {
                    Step::Assign(to, v) => {
                        let read = |o: &Op, see: &mut dyn FnMut(Access, &Place, At, bool), active| match o {
                            Op::Copy(x) => see(Access::Read, x, at, active),
                            Op::Move(x) => see(Access::Move, x, at, active),
                            Op::Constant(_) => {}
                        };
                        match v {
                            Value::Use(o) | Value::Cast(o, _) => {
                                active |= uses(o);
                                read(o, &mut see, active);
                            }
                            Value::Ref(kind, x) => {
                                active |= x.local == loan.holder;
                                let reads = matches!(kind, Borrow::Shared | Borrow::Fake | Borrow::Mut { two_phase: true });
                                let access = match () {
                                    _ if facts.shared.contains(&(b, k as u32)) => Access::Borrow,
                                    _ if *kind == (Borrow::Mut { two_phase: true }) => Access::Reserve,
                                    _ if reads => Access::Borrow,
                                    _ => Access::BorrowMut,
                                };
                                match facts.narrowed.get(&(b, k as u32)) {
                                    Some(parts) => parts.iter().for_each(|(part, kind)| {
                                        let access = if *kind == Borrow::Shared { Access::Borrow } else { Access::BorrowMut };
                                        see(access, part, at, active);
                                    }),
                                    None => see(access, x, at, active),
                                }
                            }
                            Value::Raw(_, x) | Value::Look(x) => {
                                active |= x.local == loan.holder;
                                see(Access::Read, x, at, active);
                            }
                            Value::Made(_, ops) => ops.iter().for_each(|x| {
                                active |= uses(&x.1);
                                read(&x.1, &mut see, active);
                            }),
                            Value::Computed(ops) => ops.iter().for_each(|o| {
                                active |= uses(o);
                                read(o, &mut see, active);
                            }),
                        }
                        // The place is written after the value was read.
                        if lasts(p + 1) {
                            see(Access::Write, to, at, active);
                        }
                        killed = kills(to);
                    }
                    Step::Dead(l) => {
                        if gone(*l) {
                            dead = Some(at);
                        }
                        killed = *l == loan.place.local;
                    }
                    Step::Live(l) => killed = *l == loan.place.local,
                    Step::Touch(_) => {}
                }
            } else {
                match &block.end {
                    Some((End::Call { callee, args, to, next }, at)) => {
                        let at = *at;
                        let value = match callee {
                            Callee::Value(o) => Some(o),
                            Callee::Known(_) => None,
                        };
                        for o in value.into_iter().chain(args) {
                            active |= uses(o);
                            if let Some(other) = activates(o) {
                                see(Access::BorrowMut, &other.place, at, active);
                            }
                            match o {
                                Op::Copy(x) => see(Access::Read, x, at, active),
                                Op::Move(x) => see(Access::Move, x, at, active),
                                Op::Constant(_) => {}
                            }
                        }
                        if let Some(n) = next
                            && lasts(live.base[*n as usize] as usize)
                        {
                            see(Access::Write, to, at, active);
                        }
                        killed = kills(to);
                    }
                    Some((End::Branch(Some(Op::Copy(x)), _), at)) => see(Access::Read, x, *at, active),
                    Some((End::Branch(Some(Op::Move(x)), _), at)) => see(Access::Move, x, *at, active),
                    // What is left of the locals goes away.
                    Some((End::Return, at))
                        if loan.behind.is_none() && escapes && !(f.closure.is_some() && loan.place.local <= f.params && loan.place.local > 0) =>
                    {
                        dead = Some(*at);
                    }
                    _ => {}
                }
            }
            if let Some((access, at)) = bad {
                return Some(conflict(low, f, loan, access, at));
            }
            // The graph ends the temporaries of some `let` too early.
            if let Some(at) = dead
                && !(!escapes && f.locals[loan.place.local as usize].what == What::Temp && source::is_extended(low, loan.at))
            {
                return Some(too_short(low, f, loan, escapes, returned, at));
            }
            if killed {
                break;
            }
            if k < block.steps.len() {
                k += 1;
                continue;
            }
            for n in next(block) {
                if !f.blocks[n as usize].unwinds && seen.insert((n, active)) {
                    todo.push((n, 0, active));
                }
            }
            break;
        }
    }
    None
}

/// Whether two places may be the same, or one a part of the other.
fn conflicts(loan: &Loan, access: Access, place: &Place, active: bool) -> bool {
    let b = &loan.place;
    if b.local != place.local {
        return false;
    }
    let exclusive = active && matches!(loan.kind, Borrow::Mut { .. } | Borrow::Unique);
    if !exclusive && matches!(access, Access::Read | Access::Borrow | Access::Reserve) {
        return false;
    }
    for (x, y) in b.path.iter().zip(&place.path) {
        let apart = match (x, y) {
            (Part::Field(a), Part::Field(b)) | (Part::Variant(a), Part::Variant(b)) => a != b,
            (Part::Element(a, from), Part::Element(b, other)) => from != other || a != b,
            (Part::Element(..), Part::Rest(..)) | (Part::Rest(..), Part::Element(..)) => true,
            // Two middles may well be apart, as `[_, _, a @ ..]` and `[b @ .., _, _]` are in an array of four.
            (Part::Rest(a, b), Part::Rest(c, d)) => (a, b) != (c, d),
            _ => false,
        };
        if apart {
            return false;
        }
    }
    // Writing the reference itself leaves what it points to alone.
    !(access == Access::Write && place.path.len() < b.path.len() && loan.behind.is_some_and(|k| k >= place.path.len()))
}

fn name(low: &Low, f: &Flow, p: &Place) -> Option<String> {
    let What::Var(v, _) = f.locals[p.local as usize].what else { return None };
    let (a, tok) = low.c.r.locals[v as usize];
    let mut out = low.c.r.s.names.get(low.c.r.s.asts[a as usize].tokens.data[tok as usize]).to_string();
    for part in &p.path {
        match part {
            Part::Deref => out.insert(0, '*'),
            Part::Index | Part::Element(..) => out += "[_]",
            _ => {
                out += ".*";
                break;
            }
        }
    }
    Some(out)
}

fn conflict(low: &Low, f: &Flow, loan: &Loan, access: Access, at: At) -> Problem {
    let x = name(low, f, &loan.place).map_or("value".to_string(), |x| format!("`{x}`"));
    let exclusive = matches!(loan.kind, Borrow::Mut { .. } | Borrow::Unique);
    let (code, text) = match access {
        Access::Read => ("E0503", format!("cannot use {x} because it was mutably borrowed")),
        Access::Borrow => ("E0502", format!("cannot borrow {x} as immutable because it is also borrowed as mutable")),
        Access::Reserve if exclusive => ("E0499", format!("cannot borrow {x} as mutable more than once at a time")),
        Access::Reserve => ("E0502", format!("cannot borrow {x} as mutable because it is also borrowed as immutable")),
        Access::BorrowMut if exclusive => ("E0499", format!("cannot borrow {x} as mutable more than once at a time")),
        Access::BorrowMut => ("E0502", format!("cannot borrow {x} as mutable because it is also borrowed as immutable")),
        Access::Move => ("E0505", format!("cannot move out of {x} because it is borrowed")),
        Access::Write => ("E0506", format!("cannot assign to {x} because it is borrowed")),
    };
    Problem::new(code, at, text).note(loan.at, "borrowed here")
}

fn too_short(low: &Low, f: &Flow, loan: &Loan, escapes: bool, returned: Option<At>, at: At) -> Problem {
    let var = name(low, f, &loan.place);
    let x = var.clone().map_or("temporary value".to_string(), |x| format!("`{x}`"));
    if escapes && loan.captured {
        let text = format!("closure may outlive the current function, but it borrows {x}, which is owned by the current function");
        return Problem::new("E0373", loan.at, text);
    }
    if let Some(at) = returned {
        let what = if var.is_some() { "local variable" } else { "" };
        return Problem::new("E0515", at, format!("cannot return value referencing {what} {x}")).note(loan.at, "borrowed here");
    }
    let p = if var.is_some() {
        Problem::new("E0597", loan.at, format!("{x} does not live long enough"))
    } else {
        Problem::new("E0716", loan.at, "temporary value dropped while borrowed")
    };
    p.note(at, "dropped here while still borrowed")
}
