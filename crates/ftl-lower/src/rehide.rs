//! Functions that hide a closure behind `impl Trait` and are typed again: the closures keep their numbers,
//! so that the hidden type is the same, which callers that stayed have code for. All code that is made
//! for such a closure has to be made again.

use std::collections::{BTreeSet, HashMap, HashSet};

use ftl_types::tree::Future;
use ftl_types::ty::*;

use crate::Low;
use crate::capture::How;

/// What the code that stays may rely on.
#[derive(PartialEq)]
struct Shape {
    params: Vec<Ty>,
    ret: Ty,
    is_move: bool,
    captures: Vec<(How, Ty)>,
    once: bool,
    changes: bool,
}

/// What the functions hid before.
pub struct Hidden {
    types: Vec<(u32, Ty)>,
    closures: Vec<(u32, Shape)>,
}

impl Low<'_> {
    fn shape(&mut self, n: u32) -> Shape {
        let captured = self.captures_of(n);
        let captures = captured.list.iter().map(|c| (c.how, self.kept_type(c))).collect();
        let c = &self.c.closures[n as usize];
        let (params, ret, is_move) = (c.params, c.ret, c.is_move);
        Shape { params: self.c.t.get(params).to_vec(), ret, is_move, captures, once: captured.once, changes: captured.changes }
    }

    fn closures_in(&mut self, t: Ty, out: &mut Vec<u32>, seen: &mut HashSet<Ty>) {
        if !seen.insert(t) {
            return;
        }
        let mut parts = vec![];
        self.c.t.map_parts(t, &mut |_, x| {
            parts.push(x);
            x
        });
        if let Kind::Closure(n, args) = self.c.t.kind(t) {
            out.push(n);
            parts.extend(self.c.t.get(args).to_vec());
        }
        parts.into_iter().for_each(|p| self.closures_in(p, out, seen));
    }

    /// The closures of the old type and, at the same places, of the new one.
    fn pair(&mut self, old: Ty, new: Ty, out: &mut HashMap<u32, u32>, seen: &mut HashSet<(Ty, Ty)>) {
        if old == new || !seen.insert((old, new)) {
            return;
        }
        let mut parts = |t: Ty| {
            let mut all = vec![];
            self.c.t.map_parts(t, &mut |_, x| {
                all.push(x);
                x
            });
            if let Kind::Closure(_, args) = self.c.t.kind(t) {
                all.extend(self.c.t.get(args).to_vec());
            }
            all
        };
        let (a, b) = (parts(old), parts(new));
        if let (Kind::Closure(n, _), Kind::Closure(m, _)) = (self.c.t.kind(old), self.c.t.kind(new)) {
            out.insert(m, n);
        }
        a.into_iter().zip(b).for_each(|(a, b)| self.pair(a, b, out, seen));
    }

    /// Before the trees of `functions` are forgotten: notes what they hide.
    pub fn before_retype(&mut self, functions: &HashSet<u32>) -> Hidden {
        let types = self.c.hidden_by(functions);
        let mut out = Hidden { types, closures: vec![] };
        let mut found = vec![];
        let mut seen = HashSet::new();
        for &(_, t) in &out.types.clone() {
            self.closures_in(t, &mut found, &mut seen);
        }
        found.sort_unstable();
        found.dedup();
        for n in found {
            let c = &self.c.closures[n as usize];
            let (d, future) = (c.tree, c.future);
            // What a closure captures is only known with the old body.
            if future != Future::No || !functions.contains(&d) || !self.captured.contains_key(&n) && !self.c.trees.contains_key(&d) {
                continue;
            }
            let shape = self.shape(n);
            out.closures.push((n, shape));
        }
        out
    }

    /// Types the functions anew, after their trees were forgotten, so that what they hide is what it was,
    /// and gives the closures that keep their numbers. All that is made for those has to be made again.
    pub fn retype(&mut self, was: Hidden) -> Result<HashSet<u32>, String> {
        let owner = |s: &Self, n: u32| s.c.closures[n as usize].tree;
        let owners: BTreeSet<u32> = was.closures.iter().map(|c| owner(self, c.0)).collect();
        if !owners.is_empty() {
            // Once with new numbers, to see which closure takes the place of which.
            let first = self.c.closures.len() as u32;
            for &(n, _) in &was.types {
                let d = self.c.opaque[n as usize].2;
                self.c.trees.remove(&d);
            }
            let mut becomes = HashMap::new();
            let mut seen = HashSet::new();
            for &(n, old) in &was.types {
                let d = self.c.opaque[n as usize].2;
                self.c.tree(d);
                if let Some(&new) = self.c.revealed.get(&n) {
                    self.pair(old, new, &mut becomes, &mut seen);
                }
            }
            for &d in &owners {
                let made = (first..self.c.closures.len() as u32).filter(|&n| {
                    let c = &self.c.closures[n as usize];
                    c.tree == d && c.future == Future::No
                });
                let mut numbers: Vec<Option<u32>> = made.map(|n| becomes.get(&n).copied()).collect();
                numbers.reverse();
                self.c.reuse.insert(d, numbers);
            }
        }
        for &(n, _) in &was.closures {
            self.captured.remove(&n);
            self.c.captured.remove(&n);
        }
        let out = self.c.hides_the_same(&was.types);
        let mut left = false;
        for d in &owners {
            left |= self.c.reuse.remove(d).is_some_and(|l| !l.is_empty());
        }
        out?;
        if left {
            return Err("a function makes other closures when it is typed again".into());
        }
        let mut kept = HashSet::new();
        for (n, shape) in was.closures {
            if self.shape(n) != shape {
                return Err("a closure that an `impl Trait` stands for has other parameters or captures".into());
            }
            kept.insert(n);
        }
        Ok(kept)
    }
}
