//! Makes some functions of an earlier build again, after a change of nothing but bodies.
//!
//! What has to be made again are the functions with those bodies, all that have code of theirs in them,
//! and all that say where something is that is in another line now. They keep their symbols: what is
//! new refers to the new code, and the linked program gets a jump to it at the start of the old one
//! (`ftl_x64::jumps`).

use std::collections::{HashMap, HashSet};

use ftl_ir::{Def, Sym};
use ftl_types::ty::*;

use crate::{Item, Low};

#[derive(Default)]
pub struct Again {
    /// With what callers may rely on: whether no panic left it, and which parameters it only lent.
    /// The last is whether it may do something else than before.
    pub redone: Vec<(Sym, bool, u32, bool)>,
}

impl Low<'_> {
    /// The definition that the code of a symbol is from, if it is from one.
    fn owner(&self, i: &Item) -> u32 {
        let d = match *i {
            Item::Fn(d, _) | Item::Tracked(d, _) | Item::ForC(d, _) | Item::ByPointer(d, _) | Item::Virtual(d, _) => d,
            Item::Constructor(d, _) | Item::Const(d, _) | Item::Promoted(d, ..) | Item::Static(d) => d,
            Item::Anon(n, _) => self.c.anon[n as usize].0,
            Item::Closure(t) | Item::ClosurePtr(t) | Item::Poll(t) | Item::Call(_, t) => match self.c.t.kind(t) {
                Kind::Closure(n, _) => self.c.closures[n as usize].owner,
                _ => 0,
            },
            _ => 0,
        };
        if d & ftl_types::tree::ANON != 0 { self.c.anon[(d ^ ftl_types::tree::ANON) as usize].0 } else { d }
    }
    /// Whether a type has a closure of one of these bodies in it.
    fn has_closure_of(&mut self, t: Ty, changed: &HashSet<u32>, kept: &HashSet<u32>, seen: &mut HashMap<Ty, bool>) -> bool {
        if let Some(&x) = seen.get(&t) {
            return x;
        }
        seen.insert(t, false);
        let mut parts = vec![];
        self.c.t.map_parts(t, &mut |_, x| {
            parts.push(x);
            x
        });
        let mut out = false;
        if let Kind::Closure(n, args) = self.c.t.kind(t) {
            out = changed.contains(&self.c.closures[n as usize].owner) && !kept.contains(&n);
            parts.extend(self.c.t.get(args).to_vec());
        }
        out = out || parts.into_iter().any(|p| self.has_closure_of(p, changed, kept, seen));
        seen.insert(t, out);
        out
    }
    /// Whether a type has one of these closures in it.
    fn has_one_of(&mut self, t: Ty, kept: &HashSet<u32>, seen: &mut HashMap<Ty, bool>) -> bool {
        if let Some(&x) = seen.get(&t) {
            return x;
        }
        seen.insert(t, false);
        let mut parts = vec![];
        self.c.t.map_parts(t, &mut |_, x| {
            parts.push(x);
            x
        });
        let mut out = false;
        if let Kind::Closure(n, args) = self.c.t.kind(t) {
            out = kept.contains(&n);
            parts.extend(self.c.t.get(args).to_vec());
        }
        out = out || parts.into_iter().any(|p| self.has_one_of(p, kept, seen));
        seen.insert(t, out);
        out
    }
    /// The types that the code of a symbol is made for.
    fn types_of(&self, i: &Item) -> Vec<Ty> {
        let (mut all, list): (Vec<Ty>, List) = match *i {
            Item::Closure(t) | Item::ClosurePtr(t) | Item::Poll(t) | Item::Drop(t) | Item::Clone(t) | Item::Call(_, t) => (vec![t], EMPTY),
            Item::Table(t, u) => (vec![t, u], EMPTY),
            Item::Fn(_, l) | Item::Tracked(_, l) | Item::ForC(_, l) | Item::ByPointer(_, l) | Item::Virtual(_, l) | Item::Constructor(_, l) => (vec![], l),
            Item::Const(_, l) | Item::Anon(_, l) | Item::Promoted(_, _, l) => (vec![], l),
            _ => (vec![], EMPTY),
        };
        all.extend_from_slice(self.c.t.get(list));
        all
    }
    /// Whether a type has the type of one of these functions in it.
    fn has_function_of(&mut self, t: Ty, signed: &HashSet<u32>, seen: &mut HashMap<Ty, bool>) -> bool {
        if let Some(&x) = seen.get(&t) {
            return x;
        }
        seen.insert(t, false);
        let mut parts = vec![];
        self.c.t.map_parts(t, &mut |_, x| {
            parts.push(x);
            x
        });
        let mut out = false;
        match self.c.t.kind(t) {
            Kind::FnDef(d, args) => {
                out = signed.contains(&d);
                parts.extend(self.c.t.get(args).to_vec());
            }
            Kind::Closure(_, args) => parts.extend(self.c.t.get(args).to_vec()),
            _ => {}
        }
        out = out || parts.into_iter().any(|p| self.has_function_of(p, signed, seen));
        seen.insert(t, out);
        out
    }
    /// Whether only the old code of these bodies can ask for a symbol, which then stays as it is.
    fn is_dead_code(&mut self, k: usize, changed: &HashSet<u32>, kept: &HashSet<u32>, seen: &mut HashMap<Ty, bool>) -> bool {
        let i = self.items[k].clone();
        if !matches!(i, Item::Closure(_) | Item::ClosurePtr(_) | Item::Poll(_) | Item::Drop(_) | Item::Clone(_) | Item::Call(..) | Item::Table(..))
            && !matches!(i, Item::Fn(..) | Item::Tracked(..) | Item::ForC(..) | Item::ByPointer(..) | Item::Virtual(..))
            && !matches!(i, Item::Constructor(..) | Item::Const(..) | Item::Anon(..) | Item::Promoted(..))
        {
            return false;
        }
        // Of a crate that another one took the place of.
        let d = self.owner(&i);
        if d != 0 && self.is_gone(self.c.r.defs[d as usize].krate) {
            return true;
        }
        let is_kept = match i {
            Item::Closure(t) | Item::ClosurePtr(t) | Item::Call(_, t) => matches!(self.c.t.kind(t), Kind::Closure(n, _) if kept.contains(&n)),
            _ => false,
        };
        if !is_kept
            && matches!(i, Item::Closure(_) | Item::ClosurePtr(_) | Item::Poll(_) | Item::Call(..) | Item::Anon(..) | Item::Promoted(..))
            && changed.contains(&self.owner(&i))
        {
            return true;
        }
        self.types_of(&i).into_iter().any(|t| self.has_closure_of(t, changed, kept, seen))
    }
    /// Before `program`, after the trees of an image have other bodies for the functions in `changed`. In
    /// `moved` are, by file, the lines and columns that are others now.
    /// `signed` are those whose callers have to be among them, as their signatures changed.
    /// `valued` are constants with another value, whose names all of `changed` write.
    pub fn redo(
        &mut self,
        mut changed: HashSet<u32>,
        signed: &HashSet<u32>,
        valued: &HashSet<u32>,
        reshaped: &HashSet<u32>,
        moved: &[ftl_expand::patch::Moved],
    ) -> Result<(), String> {
        // Those that say in which line they are are as changed as those with another body.
        let positional: Vec<u32> = self.c.positional.borrow().iter().copied().collect();
        for d in positional {
            if moved.iter().any(|m| m.krate == self.c.r.defs[d as usize].krate as usize) {
                let def = self.c.r.defs[d as usize];
                if def.kind != ftl_syntax::Kind::Fn {
                    return Err("`line!()` outside of functions, and lines moved".into());
                }
                self.c.r.s.only_its_code_as_called(def.ast, def.node, true)?;
                changed.insert(d);
            }
        }
        let hidden = self.before_retype(&changed);
        for &d in &changed {
            self.small.remove(&d);
            self.c.trees.remove(&d);
        }
        let n = self.items.len();
        // What was made of the old values is found no more.
        let mut stale = HashSet::new();
        if !valued.is_empty() {
            for k in 0..n {
                if matches!(self.items[k], Item::Const(..) | Item::Anon(..) | Item::Promoted(..)) && valued.contains(&self.owner(&self.items[k])) {
                    stale.insert(Sym(k as u32));
                }
            }
        }
        let mut places: HashSet<u32> = HashSet::new();
        // Without lines that moved none is another one, and there are very many items.
        for (k, item) in self.items.iter().enumerate().take(if moved.is_empty() { 0 } else { n }) {
            let Item::Foreign(name) = item else { continue };
            let Some(at) = name.strip_prefix("location ") else { continue };
            let mut parts = at.rsplitn(3, ':');
            let (Some(column), Some(line), Some(file)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let (Ok(line), Ok(column)) = (line.parse(), column.parse()) else { continue };
            if moved.iter().any(|m| m.file == file && m.places.contains_key(&(line, column))) {
                places.insert(k as u32);
            }
        }
        // What was made for a closure that keeps its number is made again in its place.
        let kept = self.retype(hidden)?;
        let mut has_kept = HashMap::new();
        let mut of_kept = vec![false; if kept.is_empty() { 0 } else { n }];
        for (k, of) in of_kept.iter_mut().enumerate() {
            if self.m.syms[k].def.is_function() && self.stayed.has(Sym(k as u32)) {
                *of = self.types_of(&self.items[k]).into_iter().any(|t| self.has_one_of(t, &kept, &mut has_kept));
            }
        }
        let mut seen = HashMap::new();
        let mut again = vec![false; n];
        let mut of_changed = vec![false; n];
        // Asked of each item, so as bits and not as a set.
        let mut is_changed = vec![false; self.c.r.defs.len()];
        changed.iter().for_each(|&d| is_changed[d as usize] = true);
        let mut writes = vec![false; n];
        for (&k, used) in &self.stayed.writes {
            if used.iter().any(|&d| is_changed.get(d as usize) == Some(&true)) && (k as usize) < n {
                writes[k as usize] = true;
            }
        }
        // What was made for the fields that a struct had.
        let has_reshaped = |of: &[u32]| of.iter().any(|d| reshaped.contains(d));
        if !reshaped.is_empty() {
            for (&k, of) in &self.stayed.shapes {
                if (k as usize) < n && has_reshaped(of) {
                    writes[k as usize] = true;
                }
            }
            let gone: HashSet<Ty> = self.shapes_of.iter().filter(|e| has_reshaped(e.1)).map(|e| *e.0).collect();
            // Also what is made for such a type: a constant of it may be in its code as a number.
            for k in 0..n {
                if self.types_of(&self.items[k]).iter().any(|t| gone.contains(t)) {
                    if self.m.syms[k].def.is_function() {
                        writes[k] = true;
                    } else if matches!(self.items[k], Item::Const(..) | Item::Anon(..) | Item::Promoted(..)) {
                        stale.insert(Sym(k as u32));
                    }
                }
            }
            for t in gone {
                if self.future_of(t).is_some() {
                    return Err("a future has a struct with other fields in it".into());
                }
                self.layouts.remove(&t);
                self.shapes_of.remove(&t);
            }
        }
        for (k, _) in of_kept.iter().enumerate().filter(|k| *k.1) {
            writes[k] = true;
        }
        for k in 0..n {
            let s = Sym(k as u32);
            let d = self.owner(&self.items[k]);
            of_changed[k] = d != 0 && is_changed[d as usize];
            let own = of_changed[k] && matches!(self.items[k], Item::Fn(..) | Item::Tracked(..) | Item::ForC(..) | Item::ByPointer(..));
            if !(own || writes[k] || !places.is_empty()) || !self.stayed.has(s) {
                continue;
            }
            let says = !places.is_empty() && self.stayed.refs(s).iter().any(|r| places.contains(&r.0));
            if !(says || writes[k] || own) || self.is_dead_code(k, &changed, &kept, &mut seen) {
                continue;
            }
            if self.m.syms[k].def.is_function() {
                again[k] = true;
            } else if says {
                return Err("a constant says where it is, and lines moved".into());
            } else if writes[k] {
                let item = self.items[k].clone();
                return Err(format!("data was made for fields that a struct had: {}", self.name(&item)));
            }
        }
        // And all that the optimizer put one of these into.
        loop {
            let more: Vec<u32> = self
                .stayed
                .takes
                .iter()
                .filter(|(k, from)| !again[**k as usize] && from.iter().any(|&t| again[t as usize] || of_changed[t as usize]))
                .map(|(&k, _)| k)
                .collect();
            let before = again.iter().filter(|a| **a).count();
            for k in more {
                again[k as usize] = !self.is_dead_code(k as usize, &changed, &kept, &mut seen);
            }
            if again.iter().filter(|a| **a).count() == before {
                break;
            }
        }
        // No code that stays may call what takes other arguments now, or be made for its type.
        if !signed.is_empty() {
            self.monos.clear();
            let resigned: HashSet<Sym> = (0..n)
                .filter(|&k| matches!(self.items[k], Item::Fn(d, _) | Item::Tracked(d, _) | Item::ForC(d, _) | Item::ByPointer(d, _) if signed.contains(&d)))
                .map(|k| Sym(k as u32))
                .collect();
            let mut has = HashMap::new();
            for k in 0..n {
                let s = Sym(k as u32);
                if again[k] || resigned.contains(&s) || !self.stayed.has(s) {
                    continue;
                }
                let calls = self.stayed.refs(s).iter().any(|r| resigned.contains(r));
                let types = self.types_of(&self.items[k]);
                if (calls || types.into_iter().any(|t| self.has_function_of(t, signed, &mut has))) && !self.is_dead_code(k, &changed, &kept, &mut seen) {
                    return Err("code that stays is made for a function with another signature".into());
                }
            }
        }
        for &s in &stale {
            self.items[s.idx()] = Item::Foreign(format!("gone {}", s.0));
        }
        if !stale.is_empty()
            && (0..n).any(|k| {
                !again[k]
                    && self.stayed.has(Sym(k as u32))
                    && self.stayed.refs(Sym(k as u32)).iter().any(|r| stale.contains(r))
                    && !self.is_dead_code(k, &changed, &kept, &mut seen)
            })
        {
            return Err("code that stays has a constant with its old value".into());
        }
        // What only says another line now does what it did, whatever the optimizer finds out about it this
        // time, unless it has or calls something that does not.
        let made: Vec<usize> = (0..n).filter(|&k| again[k]).collect();
        let mut other = vec![false; n];
        made.iter().for_each(|&k| other[k] = writes[k] || of_changed[k]);
        loop {
            let has_other = |k: usize| {
                let took = self.stayed.takes.get(&(k as u32));
                self.stayed.refs(Sym(k as u32)).iter().any(|r| other.get(r.idx()) == Some(&true))
                    || took.is_some_and(|t| t.iter().any(|&t| other[t as usize] || of_changed[t as usize]))
            };
            let more: Vec<usize> = made.iter().copied().filter(|&k| !other[k] && self.stayed.has(Sym(k as u32)) && has_other(k)).collect();
            if more.is_empty() {
                break;
            }
            more.into_iter().for_each(|k| other[k] = true);
        }
        self.again.redone.clear();
        for k in 0..n {
            // Where its body found a constant before, another one may be now.
            if let Item::Promoted(d, ..) = self.items[k]
                && changed.contains(&d)
            {
                self.items[k] = Item::Foreign(format!("gone {k}"));
            }
            if !again[k] {
                continue;
            }
            let s = Sym(k as u32);
            if !self.stayed.has(s) {
                return Err("a function to make again is not ready".into());
            }
            let calm = self.stayed.sizes[k].is_some_and(ftl_opt::is_calm);
            let lends = match &self.m.syms[k].def {
                Def::Packed(p) => p.lends,
                Def::Func(f) => f.lends,
                _ => return Err("a function to make again stands for another one".into()),
            };
            self.again.redone.push((s, calm, lends, other[k]));
            self.stayed.leave(s);
            self.stayed.takes.remove(&s.0);
            self.stayed.writes.remove(&s.0);
            self.stayed.shapes.remove(&s.0);
            // Constants are not evaluated with what it was.
            self.stayed.raw.remove(&s.0);
            std::mem::forget(std::mem::replace(&mut self.m.syms[k].def, Def::None));
            if let Some(c) = self.parts.code.get_mut(k) {
                std::mem::forget(c.take());
            }
            self.parts.redirect(s.0);
        }
        Ok(())
    }
    /// Notes what `redo` has to know of new functions.
    pub(crate) fn taint(&mut self, new: &[usize], tainted: &mut Vec<bool>) {
        tainted.resize(self.items.len(), false);
        for &k in new {
            let d = self.owner(&self.items[k]);
            tainted[k] |= d != 0 && self.changeable.get(self.c.r.defs[d as usize].krate as usize) == Some(&true);
        }
        for (k, used) in std::mem::take(&mut self.lowered) {
            tainted[k as usize] = true;
            self.stayed.writes.insert(k, used);
        }
        for (k, of) in std::mem::take(&mut self.shaped_by) {
            // Also what only has such a type: who took it in has to be known.
            tainted[k as usize] = true;
            self.stayed.shapes.insert(k, of);
        }
    }
    /// The callers that stayed as they are rely on what the functions that were made again did before.
    pub(crate) fn check_redone(&mut self, sizes: &[Option<u32>]) -> Result<(), String> {
        let mut weaker = HashSet::new();
        for &(s, calm, lends, _) in self.again.redone.iter().filter(|r| r.3) {
            let is_calm = sizes[s.idx()].is_some_and(ftl_opt::is_calm);
            let lent = match &self.m.syms[s.idx()].def {
                Def::Packed(p) => p.lends,
                Def::Func(f) => f.lends,
                _ => return Err("a function that was made again stands for another one".into()),
            };
            if calm && !is_calm || lends & !lent != 0 {
                weaker.insert(s);
            }
        }
        if !weaker.is_empty()
            && (0..self.stayed.spans.len()).any(|k| self.stayed.has(Sym(k as u32)) && self.stayed.refs(Sym(k as u32)).iter().any(|r| weaker.contains(r)))
        {
            return Err("a function may panic or keep what it is given now, which callers do not expect".into());
        }
        Ok(())
    }
}
