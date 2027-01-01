//! Patterns that leave out values, or that can fail where that is not allowed.
//!
//! A `match` leaves nothing out if `_` after its arms would never be reached. That is the question of
//! `missing`, column by column: the constructors that a column names are taken apart, and for the others only
//! the rows that do not care are left. What is not understood counts as a pattern that matches everything.

mod names;
mod show;
mod values;

use std::rc::Rc;

use ftl_lower::Low;
use ftl_syntax::Kind as K;
use ftl_types::tree::{E, P, Pid, Stmt, Tree};
use ftl_types::ty::*;

use crate::Problem;

#[derive(Clone)]
pub(crate) enum Pat {
    Wild,
    /// With the type of what it matches.
    Ctor(Ctor, Ty, Rc<[Pat]>),
    Or(Rc<[Pat]>),
}

#[derive(Clone, Copy)]
pub(crate) enum Ctor {
    /// A struct, tuple or reference.
    Single,
    Variant(u32),
    /// The first and last value of a number, character or `bool`, as `values::key` orders them.
    Int(u128, u128),
    /// The elements before and after `..`, and whether there is one.
    Slice(u32, u32, bool),
    /// A literal of a type with too many values to name them all.
    Opaque,
}

/// A value that no pattern matches.
#[derive(Clone)]
pub(crate) enum Witness {
    Wild,
    Ctor(Ctor, Ty, Vec<Witness>),
}

/// The values that are missing, each as one witness for each column. `None` if it takes too long.
type Found = Option<Vec<Vec<Witness>>>;

pub(crate) struct Check<'a, 'b> {
    pub low: &'a mut Low<'b>,
    pub tree: &'a Tree,
    pub krate: u32,
    steps: u32,
}

/// More witnesses than these are only counted.
const KEPT: usize = 40;

pub fn body(low: &mut Low, d: u32, tree: &Tree, out: &mut Vec<Problem>) {
    let krate = low.c.r.defs[d as usize].krate;
    let mut check = Check { low, tree, krate, steps: 0 };
    check.twice(out);
    for &(p, _) in &tree.params {
        check.irrefutable(p, "function argument", out);
    }
    for x in &tree.exprs {
        match &x.e {
            E::Match(of, arms) => check.matched(*of, arms, out),
            E::Block(stmts, _) => {
                for s in stmts {
                    if let Stmt::Let(p, _, None) = s {
                        check.irrefutable(*p, "local binding", out);
                    }
                }
            }
            E::For(_, p, ..) => check.irrefutable(*p, "`for` loop binding", out),
            E::Closure(n) => {
                for p in check.low.c.closures[*n as usize].pats.clone() {
                    check.irrefutable(p, "function argument", out);
                }
            }
            _ => {}
        }
    }
}

impl Check<'_, '_> {
    fn matched(&mut self, of: u32, arms: &[(Pid, Option<u32>, u32)], out: &mut Vec<Problem>) {
        let ty = self.tree.exprs[of as usize].ty;
        // Guards may fail.
        let rows: Vec<Vec<Pat>> = arms.iter().filter(|a| a.1.is_none()).map(|a| vec![self.pattern(a.0)]).collect();
        // A body that was typed before places were kept is left alone.
        let Some(&at) = self.tree.spans.get(of as usize) else { return };
        // Where there is no value, nothing can be missing.
        if rows.is_empty() && self.is_empty(ty, 0) {
            return;
        }
        if arms.is_empty() {
            let text = format!("non-exhaustive patterns: type `{}` is non-empty", self.low.c.show(ty));
            out.push(Problem::new("E0004", at, text));
            return;
        }
        self.steps = 0;
        if let Some(w) = self.missing(rows, &[ty], true)
            && !w.is_empty()
        {
            let what = self.listed(&w);
            out.push(Problem::new("E0004", at, format!("non-exhaustive patterns: {what} not covered")));
        }
    }

    fn irrefutable(&mut self, p: Pid, what: &str, out: &mut Vec<Problem>) {
        if matches!(self.tree.pats[p as usize].p, P::Wild | P::Bind(_, _, None)) {
            return;
        }
        let ty = self.tree.pats[p as usize].ty;
        let row = vec![self.pattern(p)];
        self.steps = 0;
        if let Some(w) = self.missing(vec![row], &[ty], true)
            && !w.is_empty()
        {
            let Some(&at) = self.tree.pat_spans.get(p as usize) else { return };
            let missing = self.listed(&w);
            out.push(Problem::new("E0005", at, format!("refutable pattern in {what}")).note(at, format!("{missing} not covered")));
        }
    }

    /// A pattern of the tree as one of constructors and wildcards.
    fn pattern(&mut self, p: Pid) -> Pat {
        let tree = self.tree;
        let pat = &tree.pats[p as usize];
        let ty = pat.ty;
        match &pat.p {
            P::Wild | P::Bind(_, _, None) => Pat::Wild,
            P::Bind(_, _, Some(s)) => self.pattern(*s),
            P::Value(x) => self.constant(tree, *x, ty, 0),
            P::Range(a, b, closed) => self.range(*a, *b, *closed, ty),
            P::Deref(s) if matches!(self.low.c.t.kind(ty), Kind::Ref(..)) => {
                let inner = self.pattern(*s);
                Pat::Ctor(Ctor::Single, ty, Rc::new([inner]))
            }
            P::Deref(_) => Pat::Wild,
            P::Tuple(l) => {
                let Kind::Tuple(types) = self.low.c.t.kind(ty) else { return Pat::Wild };
                let all = self.placed(l, types.1 as usize);
                Pat::Ctor(Ctor::Single, ty, all)
            }
            P::Adt(d, l) => {
                let ctor = match self.low.c.r.defs[*d as usize].kind {
                    K::Variant => Ctor::Variant(*d),
                    K::Struct => Ctor::Single,
                    _ => return Pat::Wild,
                };
                let n = self.low.c.fields(*d).len();
                let all = self.placed(l, n);
                Pat::Ctor(ctor, ty, all)
            }
            P::Slice(before, rest, after) => {
                let ctor = Ctor::Slice(before.len() as u32, after.len() as u32, rest.is_some());
                let all = before.iter().chain(after).map(|&s| self.pattern(s)).collect();
                Pat::Ctor(ctor, ty, all)
            }
            P::Or(l) => Pat::Or(l.iter().map(|&s| self.pattern(s)).collect()),
        }
    }
    /// The patterns of fields, and `_` for those that are left out.
    fn placed(&mut self, l: &[(u32, Pid)], n: usize) -> Rc<[Pat]> {
        let mut all = vec![Pat::Wild; n];
        for &(k, s) in l {
            let p = self.pattern(s);
            if let Some(at) = all.get_mut(k as usize) {
                *at = p;
            }
        }
        all.into()
    }

    /// Whether there is no value of a type, as far as is known. Only used to keep quiet.
    pub(crate) fn is_empty(&mut self, t: Ty, depth: u32) -> bool {
        if depth > 6 {
            return false;
        }
        let t = if self.low.c.t.has(t, ALIAS) { self.low.c.normalize(t) } else { t };
        match self.low.c.t.kind(t) {
            Kind::Never | Kind::Error | Kind::Assoc(..) | Kind::Opaque(..) => true,
            Kind::Adt(d, args) => match self.low.c.r.defs[d as usize].kind {
                K::Enum => self.low.variants(d).into_iter().all(|v| self.has_empty_field(v, args, depth)),
                K::Struct => self.has_empty_field(d, args, depth),
                _ => false,
            },
            Kind::Tuple(l) => self.low.c.t.get(l).to_vec().into_iter().any(|t| self.is_empty(t, depth + 1)),
            Kind::Array(u, n) => matches!(self.low.c.t.kind(n), Kind::Const(n) if n > 0) && self.is_empty(u, depth + 1),
            _ => false,
        }
    }
    fn has_empty_field(&mut self, d: u32, args: List, depth: u32) -> bool {
        self.field_types(d, args).into_iter().any(|t| self.is_empty(t, depth + 1))
    }
    fn field_types(&mut self, d: u32, args: List) -> Vec<Ty> {
        let fields = self.low.c.fields(d);
        fields.iter().map(|f| self.low.c.instantiate(f.ty, args)).collect()
    }
    /// The types of the fields of a constructor for a value of type `t`, `ERROR` where that is not known.
    fn parts(&mut self, ctor: Ctor, t: Ty, n: usize) -> Vec<Ty> {
        let mut all = match (ctor, self.low.c.t.kind(t)) {
            (Ctor::Variant(v), Kind::Adt(_, args)) => self.field_types(v, args),
            (Ctor::Single, Kind::Adt(d, args)) => self.field_types(d, args),
            (Ctor::Single, Kind::Tuple(l)) => self.low.c.t.get(l).to_vec(),
            (Ctor::Single, Kind::Ref(_, u)) => vec![u],
            (Ctor::Slice(..), Kind::Slice(u) | Kind::Array(u, _)) => vec![u; n],
            _ => vec![],
        };
        all.resize(n, ERROR);
        all
    }

    /// What no row of `rows` matches, where the columns have these types. `top` is for the first column.
    fn missing(&mut self, rows: Vec<Vec<Pat>>, types: &[Ty], top: bool) -> Found {
        self.steps += 1;
        if self.steps > 20_000 {
            return None;
        }
        let Some((&first, rest)) = types.split_first() else {
            return Some(if rows.is_empty() { vec![vec![]] } else { vec![] });
        };
        if rows.is_empty() && !top && types.iter().any(|&t| self.is_empty(t, 0)) {
            return Some(vec![]);
        }
        let mut flat = vec![];
        for row in rows {
            expand(row, &mut flat)?;
        }
        let head = flat.iter().find_map(|r| match &r[0] {
            Pat::Ctor(c, t, f) if !matches!(c, Ctor::Opaque) => Some((*c, *t, f.len())),
            _ => None,
        });
        let Some((ctor, ty, n)) = head else {
            // Nothing is named here.
            let w = self.missing(without_first(&flat), rest, false)?;
            return Some(w.into_iter().map(|w| prefixed(Witness::Wild, w)).collect());
        };
        let ty = if ty == ERROR { first } else { ty };
        match ctor {
            Ctor::Single => self.special(&flat, rest, Ctor::Single, ty, n),
            Ctor::Variant(v) => {
                let parent = self.low.c.r.defs[v as usize].parent;
                let args = match self.low.c.t.kind(ty) {
                    Kind::Adt(_, args) => args,
                    _ => EMPTY,
                };
                let mut named = vec![];
                let mut left_out = vec![];
                for v in self.low.variants(parent) {
                    let n = self.low.c.fields(v).len();
                    if flat.iter().any(|r| matches!(&r[0], Pat::Ctor(Ctor::Variant(u), ..) if *u == v)) {
                        named.push((v, n));
                    } else if !self.has_empty_field(v, args, 0) {
                        left_out.push(Witness::Ctor(Ctor::Variant(v), ty, vec![Witness::Wild; n]));
                    }
                }
                // Another crate may get more variants, and then only `_` is told.
                if self.low.c.r.defs[parent as usize].krate != self.krate && self.low.attribute(parent, "non_exhaustive").is_some() {
                    left_out = vec![Witness::Wild];
                }
                if !left_out.is_empty() {
                    return self.others(&flat, rest, left_out);
                }
                let mut found = vec![];
                for (v, n) in named {
                    found.append(&mut self.special(&flat, rest, Ctor::Variant(v), ty, n)?);
                }
                Some(found)
            }
            Ctor::Int(..) => self.numbers(&flat, rest, ty),
            Ctor::Slice(..) => self.slices(&flat, rest, ty),
            Ctor::Opaque => None,
        }
    }
    /// The rows that begin with `ctor` or `_`, with its fields as columns.
    fn special(&mut self, rows: &[Vec<Pat>], rest: &[Ty], ctor: Ctor, ty: Ty, n: usize) -> Found {
        let mut all = vec![];
        for row in rows {
            let mut new: Vec<Pat> = match (&row[0], ctor) {
                (Pat::Wild, _) => vec![Pat::Wild; n],
                (Pat::Ctor(Ctor::Single, _, f), Ctor::Single) => f.to_vec(),
                (Pat::Ctor(Ctor::Variant(u), _, f), Ctor::Variant(v)) if *u == v => f.to_vec(),
                (Pat::Ctor(Ctor::Int(a, b), ..), Ctor::Int(lo, hi)) if *a <= lo && hi <= *b => vec![],
                (Pat::Ctor(Ctor::Slice(a, b, more), _, f), Ctor::Slice(len, ..)) if slice_fits(*a, *b, *more, len) => {
                    let mut new = f[..*a as usize].to_vec();
                    new.resize(n - *b as usize, Pat::Wild);
                    new.extend_from_slice(&f[*a as usize..]);
                    new
                }
                _ => continue,
            };
            new.resize(n, Pat::Wild);
            new.extend_from_slice(&row[1..]);
            all.push(new);
        }
        let mut types = self.parts(ctor, ty, n);
        types.extend_from_slice(rest);
        let w = self.missing(all, &types, false)?;
        let w = w.into_iter().take(KEPT).map(|mut w| {
            let tail = w.split_off(n);
            prefixed(Witness::Ctor(ctor, ty, w), tail)
        });
        Some(w.collect())
    }
    /// What is missing where constructors are named by no row: only rows with `_` can match those. Like rustc,
    /// nothing is then told about the others.
    fn others(&mut self, rows: &[Vec<Pat>], rest: &[Ty], left_out: Vec<Witness>) -> Found {
        let wild: Vec<Vec<Pat>> = rows.iter().filter(|r| matches!(r[0], Pat::Wild)).map(|r| r[1..].to_vec()).collect();
        let w = self.missing(wild, rest, false)?;
        let all = left_out.iter().flat_map(|head| w.iter().map(|w| prefixed(head.clone(), w.clone())));
        Some(all.take(KEPT * 4).collect())
    }
    fn numbers(&mut self, rows: &[Vec<Pat>], rest: &[Ty], ty: Ty) -> Found {
        let Some(domain) = values::domain(&self.low.c, ty) else { return Some(vec![]) };
        let heads: Vec<(u128, u128)> = rows.iter().filter_map(|r| if let Pat::Ctor(Ctor::Int(a, b), ..) = r[0] { Some((a, b)) } else { None }).collect();
        let mut named = vec![];
        let mut left_out: Vec<(u128, u128)> = vec![];
        for (from, to) in domain {
            // Where a range begins, and after one ends.
            let mut cuts = vec![from];
            for &(a, b) in &heads {
                cuts.extend((a > from && a <= to).then_some(a));
                cuts.extend((b >= from && b < to).then(|| b + 1));
            }
            cuts.sort_unstable();
            cuts.dedup();
            for (k, &lo) in cuts.iter().enumerate() {
                let hi = cuts.get(k + 1).map_or(to, |next| next - 1);
                if heads.iter().any(|&(a, b)| a <= lo && hi <= b) {
                    named.push((lo, hi));
                } else if let Some(last) = left_out.last_mut()
                    && last.1.checked_add(1) == Some(lo)
                {
                    last.1 = hi;
                } else {
                    left_out.push((lo, hi));
                }
            }
        }
        if !left_out.is_empty() {
            let left_out = left_out.into_iter().map(|(a, b)| Witness::Ctor(Ctor::Int(a, b), ty, vec![])).collect();
            return self.others(rows, rest, left_out);
        }
        let mut found = vec![];
        for (lo, hi) in named {
            found.append(&mut self.special(rows, rest, Ctor::Int(lo, hi), ty, 0)?);
        }
        Some(found)
    }
    fn slices(&mut self, rows: &[Vec<Pat>], rest: &[Ty], ty: Ty) -> Found {
        let length = match self.low.c.t.kind(ty) {
            Kind::Slice(_) => None,
            // A length that has to be calculated, or is a parameter, is not looked for.
            Kind::Array(_, n) => match self.low.c.t.kind(n) {
                Kind::Const(n) => Some(n.min(u32::MAX as u64) as u32),
                _ => return Some(vec![]),
            },
            _ => return Some(vec![]),
        };
        // The longest pattern without `..`, and the longest parts before and after one.
        let (mut fixed, mut before, mut after) = (None, 0, 0);
        for r in rows {
            if let Pat::Ctor(Ctor::Slice(a, b, more), ..) = r[0] {
                if more {
                    (before, after) = (before.max(a), after.max(b));
                } else {
                    fixed = fixed.max(Some(a + b));
                }
            }
        }
        // All that are longer than this match the same patterns.
        let long = fixed.map_or(0, |n| n + 1).max(before + after);
        let lengths = match length {
            // In a long array, what no pattern names is one `_`.
            Some(n) => {
                let n = if fixed.is_none() { n.min(before + after) } else { n };
                n..n + 1
            }
            None => 0..long + 1,
        };
        if lengths.end > 80 {
            return Some(vec![]);
        }
        let mut found = vec![];
        for len in lengths.clone() {
            // The last one stands for all that are longer.
            let more = length.is_none() && len + 1 == lengths.end || length.is_some_and(|n| n > len);
            let ctor = Ctor::Slice(len, 0, false);
            let w = self.special(rows, rest, ctor, ty, len as usize)?;
            for mut w in w {
                if more && let Witness::Ctor(c, ..) = &mut w[0] {
                    let b = after.min(len);
                    *c = Ctor::Slice(len - b, b, true);
                }
                found.push(w);
            }
        }
        Some(found)
    }
}

/// Whether a pattern with `a` elements before and `b` after a `..`, or without one, matches slices of this length.
fn slice_fits(a: u32, b: u32, more: bool, len: u32) -> bool {
    if more { a + b <= len } else { a + b == len }
}

/// A row for each alternative of the first column.
fn expand(row: Vec<Pat>, out: &mut Vec<Vec<Pat>>) -> Option<()> {
    if out.len() > 4096 {
        return None;
    }
    let Pat::Or(all) = &row[0] else {
        out.push(row);
        return Some(());
    };
    for p in all.clone().iter() {
        let mut new = row.clone();
        new[0] = p.clone();
        expand(new, out)?;
    }
    Some(())
}

fn without_first(rows: &[Vec<Pat>]) -> Vec<Vec<Pat>> {
    rows.iter().filter(|r| !matches!(r[0], Pat::Ctor(..))).map(|r| r[1..].to_vec()).collect()
}

fn prefixed(head: Witness, mut tail: Vec<Witness>) -> Vec<Witness> {
    tail.insert(0, head);
    tail
}
