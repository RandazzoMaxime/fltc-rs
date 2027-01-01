//! What a body says: the regions of its locals, which has to outlive which, and what is borrowed.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use ftl_lower::Low;
use ftl_types::ty::{Kind, Ty};

use super::super::flow::{Borrow, Callee, End, Flow, L, Op, Part, Place, Step, Value, What};
use super::super::regions::{Constraints, Regions, Rv, STATIC, Typed, V, variants};
use super::source;
use crate::At;

mod captures;

#[derive(Clone)]
pub struct Loan {
    pub region: Rv,
    pub place: Place,
    pub kind: Borrow,
    /// Block and step.
    pub from: (u32, u32),
    pub at: At,
    /// The local that the reference goes into.
    pub holder: L,
    /// Where in the path the last reference is gone through: behind it, the data is not the local's.
    pub behind: Option<usize>,
    /// A closure captures it.
    pub captured: bool,
}

pub struct Facts {
    pub cons: Constraints,
    pub locals: Vec<Typed>,
    /// The regions of each local that its destructor may look at.
    pub dropped: Vec<Vec<Rv>>,
    pub loans: Vec<Loan>,
    /// Regions of the signature, or of what a closure is given: they last longer than the body.
    pub external: Vec<Rv>,
    /// Those of the signature about which something is known, and what `.0: .1` it says.
    pub universal: Vec<Rv>,
    pub declared: Vec<(Rv, Rv)>,
    /// The regions of the result.
    pub result: Vec<Rv>,
    /// What `impl Trait` as the result has.
    pub opaque: Vec<Rv>,
    pub at: At,
    /// The borrows with `&mut` that are shared ones in truth, by their place.
    pub shared: HashSet<(u32, u32)>,
    /// What is borrowed in truth where a closure borrows more than rustc would, by the place of the borrow.
    pub narrowed: HashMap<(u32, u32), Vec<(Place, Borrow)>>,
    /// The regions that stand for the type parameters.
    pub parameters: HashMap<Ty, Rv>,
    /// The variables of `let x = ..`, which rustc counts as used right there.
    pub lets: HashSet<L>,
}

struct Reader<'x, 'a> {
    low: &'x mut Low<'a>,
    f: &'x Flow,
    /// The body and its closures.
    all: &'x [Flow],
    regions: Regions,
    out: Facts,
    places: HashMap<Place, Option<Typed>>,
}

impl Facts {
    pub fn of(low: &mut Low, f: &Flow, all: &[Flow]) -> Facts {
        let def = low.c.r.defs[f.owner as usize];
        let out = Facts {
            cons: Constraints::default(),
            locals: vec![],
            dropped: vec![],
            loans: vec![],
            external: vec![STATIC],
            universal: vec![STATIC],
            declared: vec![],
            result: vec![],
            opaque: vec![],
            at: (def.ast, def.node),
            shared: HashSet::new(),
            lets: HashSet::new(),
            parameters: HashMap::new(),
            narrowed: HashMap::new(),
        };
        // What is known about types holds for all bodies of the program.
        thread_local! {
            static KNOWN: RefCell<Regions> = Default::default();
        }
        let mut regions = KNOWN.take();
        regions.lost = 0;
        let mut r = Reader { low, f, all, regions, out, places: HashMap::new() };
        r.locals();
        r.body();
        r.promoted();
        if r.regions.lost > 0 && std::env::var_os("FTL_LINT_STATS").is_some() {
            let name = r.low.c.r.s.names.get(def.name);
            eprintln!("stats: {} types not read in `{name}`", r.regions.lost);
        }
        KNOWN.set(r.regions);
        r.out
    }
}

impl Reader<'_, '_> {
    /// What `let` says about its variable: rustc reads it at once, and its type may name lifetimes.
    fn lets(&mut self, lives: &[(u32, Rv)]) {
        let f = self.f;
        for (l, x) in f.locals.iter().enumerate() {
            if !matches!(x.what, What::Var(..)) {
                continue;
            }
            let Some(written) = source::lets(self.low, x.at.0).types.get(&x.at.1).copied() else { continue };
            self.out.lets.insert(l as L);
            if written != 0 {
                let t = self.regions.written(&mut self.low.c, &mut self.out.cons, f.owner, lives, (x.at.0, written), x.ty);
                let local = self.out.locals[l].clone();
                self.regions.relate(&mut self.low.c, &mut self.out.cons, &local, &t, V::Inv, x.at);
            }
        }
    }

    fn locals(&mut self) {
        let f = self.f;
        for x in &f.locals {
            let t = self.regions.fresh(&mut self.low.c, &mut self.out.cons, x.ty);
            self.out.locals.push(t);
        }
        for k in 0..f.locals.len() {
            let t = self.out.locals[k].clone();
            let mut d = vec![];
            self.regions.dropped(&mut self.low.c, &t, &mut d, &mut vec![]);
            self.out.dropped.push(d);
        }
        let mut found = vec![];
        for t in &self.out.locals.clone() {
            self.regions.parameters(&mut self.low.c, t, &mut found, 0);
        }
        self.equate(found);
        let n = f.params as usize;
        if f.closure.is_some() {
            for k in 0..=n {
                let regs = self.out.locals[k].regs.clone();
                self.out.external.extend(regs);
            }
            self.out.result = self.out.locals[0].regs.clone();
            self.lets(&[]);
            return;
        }
        let at = self.out.at;
        let args = self.low.c.identity(f.owner);
        let from = self.out.cons.list.len();
        let sig = self.regions.signature(&mut self.low.c, &mut self.out.cons, f.owner, args, at);
        // What holds for the signature holds; it is nothing that the body has to show.
        let given: Vec<(Rv, Rv)> = self.out.cons.list.split_off(from).into_iter().map(|x| (x.0, x.1)).collect();
        self.out.declared.extend(given);
        self.out.declared.extend(&sig.wheres);
        self.lets(&sig.lives);
        let mut found = vec![];
        for t in sig.params.iter().chain(&sig.args).chain([&sig.ret]).chain(&sig.around) {
            self.regions.parameters(&mut self.low.c, t, &mut found, 0);
        }
        self.equate(found);
        sig.around.iter().for_each(|t| self.implied(t));
        // `T: Any` says that `T` is `'static`.
        let bounds = self.low.c.bounds(f.owner);
        for &(tr, args) in &bounds.traits {
            let this = self.low.c.t.get(args).first().copied();
            if let Some(&r) = this.and_then(|t| self.out.parameters.get(&t))
                && self.regions.is_static(&mut self.low.c, tr, 0)
            {
                self.out.declared.push((r, STATIC));
            }
        }
        self.out.universal.extend(&sig.universal);
        self.out.external.extend(&sig.universal);
        for (k, p) in sig.params.iter().enumerate().take(n) {
            self.implied(p);
            self.out.external.extend(&p.regs);
            let local = self.out.locals[k + 1].clone();
            self.regions.relate(&mut self.low.c, &mut self.out.cons, p, &local, V::Inv, at);
        }
        self.implied(&sig.ret);
        self.out.external.extend(&sig.ret.regs);
        self.out.result = sig.ret.regs.clone();
        if let Kind::Opaque(..) = self.low.c.t.kind(sig.ret.ty)
            && let Some(&o) = sig.ret.regs.first()
        {
            self.out.universal.push(o);
            self.out.opaque.push(o);
            // `impl Trait` holds all type parameters.
            let held: Vec<(Rv, Rv)> = self.out.parameters.values().map(|&p| (p, o)).collect();
            self.out.declared.extend(held);
        }
        let local = self.out.locals[0].clone();
        self.regions.relate(&mut self.low.c, &mut self.out.cons, &local, &sig.ret, V::Co, at);
        if !matches!(self.low.c.t.kind(sig.ret.ty), Kind::Opaque(..) | Kind::Dyn(..)) {
            self.regions.relate(&mut self.low.c, &mut self.out.cons, &sig.ret, &local, V::Co, at);
        }
    }

    /// All values of a type parameter have the same lifetimes.
    fn equate(&mut self, found: Vec<(Ty, Rv)>) {
        let at = self.out.at;
        for (ty, r) in found {
            let one = *self.out.parameters.entry(ty).or_insert_with(|| {
                let one = self.out.cons.fresh();
                self.out.universal.push(one);
                one
            });
            self.out.cons.outlives(one, r, at);
            self.out.cons.outlives(r, one, at);
            // What the signature says of one of them holds for all.
            self.out.declared.extend([(one, r), (r, one)]);
        }
    }

    /// What has to hold for a type to exist at all: what a reference points to outlives it.
    fn implied(&mut self, t: &Typed) {
        if t.regs.is_empty() {
            return;
        }
        match self.low.c.t.kind(t.ty) {
            Kind::Ref(..) => {
                let outer = t.regs[0];
                self.out.declared.extend(t.regs[1..].iter().map(|&r| (r, outer)));
            }
            // A struct may say anything about its lifetimes.
            Kind::Adt(d, _) => {
                let first = t.regs[0];
                self.out.declared.extend(t.regs.iter().flat_map(|&r| [(r, first), (first, r)]));
                if self.regions.asks_static(&mut self.low.c, d) {
                    self.out.declared.push((first, STATIC));
                }
            }
            _ => {}
        }
        let n = self.regions.shape(&mut self.low.c, t.ty).parts.len();
        for k in 0..n {
            if let Some(p) = self.regions.part(&mut self.low.c, t, k) {
                self.implied(&p);
            }
        }
    }

    pub fn place(&mut self, p: &Place) -> Option<Typed> {
        if p.path.is_empty() {
            return self.out.locals.get(p.local as usize).cloned();
        }
        if let Some(t) = self.places.get(p) {
            return t.clone();
        }
        let mut t = self.out.locals.get(p.local as usize).cloned();
        let mut variant = None;
        for &part in &p.path {
            let Some(x) = t else { break };
            let kind = self.low.c.t.kind(x.ty);
            t = match (part, kind) {
                (Part::Deref, Kind::Ref(..) | Kind::Ptr(..)) => self.regions.part(&mut self.low.c, &x, 0),
                (Part::Deref, Kind::Adt(d, _)) if d == self.low.c.lang.owned_box => self.regions.part(&mut self.low.c, &x, 0),
                (Part::Variant(v), _) => {
                    variant = Some(v);
                    Some(x)
                }
                (Part::Field(k), Kind::Adt(d, _)) => {
                    let d = variant.and_then(|v| variants(&self.low.c, d).get(v as usize).copied()).unwrap_or(d);
                    self.regions.field(&mut self.low.c, &x, d, k as usize)
                }
                (Part::Field(k), Kind::Tuple(_) | Kind::Closure(..)) => self.regions.part(&mut self.low.c, &x, k as usize),
                (Part::Index | Part::Element(..), Kind::Array(..) | Kind::Slice(_)) => self.regions.part(&mut self.low.c, &x, 0),
                (Part::Rest(..), Kind::Array(u, _) | Kind::Slice(u)) => Some(Typed { ty: self.low.c.t.make(Kind::Slice(u)), regs: x.regs }),
                _ => None,
            };
        }
        self.places.insert(p.clone(), t.clone());
        t
    }

    fn op(&mut self, o: &Op) -> Option<Typed> {
        match o {
            Op::Copy(p) | Op::Move(p) => self.place(p),
            Op::Constant(_) => None,
        }
    }

    fn flows(&mut self, from: Option<Typed>, to: Option<Typed>, at: At) {
        if let (Some(a), Some(b)) = (from, to) {
            self.regions.relate(&mut self.low.c, &mut self.out.cons, &a, &b, V::Co, at);
        }
    }

    /// The last place in the path that goes through a reference, and whether one goes through a raw pointer.
    fn through(&mut self, p: &Place) -> (Option<usize>, bool) {
        let (mut behind, mut raw) = (None, false);
        for (k, part) in p.path.iter().enumerate() {
            if *part != Part::Deref {
                continue;
            }
            let prefix = Place { local: p.local, path: p.path[..k].to_vec() };
            match self.place(&prefix).map(|t| self.low.c.t.kind(t.ty)) {
                Some(Kind::Adt(..)) => {}
                Some(Kind::Ref(..)) => behind = Some(k),
                _ => raw = true,
            }
        }
        (behind, raw)
    }

    fn borrow(&mut self, to: &Place, kind: Borrow, of: &Place, from: (u32, u32), at: At) {
        let (behind, raw) = self.through(of);
        // Who goes through a raw pointer is on their own.
        if raw {
            return;
        }
        let region = self.out.cons.fresh();
        let dest = self.place(to);
        if let Some(dest) = dest
            && matches!(self.low.c.t.kind(dest.ty), Kind::Ref(..))
            && let Some(&r) = dest.regs.first()
        {
            self.out.cons.outlives(region, r, at);
            let inner = self.regions.part(&mut self.low.c, &dest, 0);
            if let (Some(src), Some(inner)) = (self.place(of), inner) {
                let v = if matches!(kind, Borrow::Mut { .. } | Borrow::Unique) { V::Inv } else { V::Co };
                self.regions.relate(&mut self.low.c, &mut self.out.cons, &src, &inner, v, at);
            }
        }
        // A reference through references: those have to last as long.
        for k in (0..of.path.len()).rev() {
            if of.path[k] != Part::Deref {
                continue;
            }
            let prefix = Place { local: of.local, path: of.path[..k].to_vec() };
            let Some(t) = self.place(&prefix) else { break };
            let Kind::Ref(mutable, _) = self.low.c.t.kind(t.ty) else { continue };
            if let Some(&r) = t.regs.first() {
                self.out.cons.outlives(r, region, at);
            }
            if !mutable {
                break;
            }
        }
        // rustc does not follow what is borrowed through a shared reference that is itself inside of something.
        let shared_inside = (1..of.path.len()).any(|k| {
            let prefix = Place { local: of.local, path: of.path[..k].to_vec() };
            of.path[k] == Part::Deref && matches!(self.place(&prefix).map(|t| self.low.c.t.kind(t.ty)), Some(Kind::Ref(false, _)))
        });
        if kind != Borrow::Fake && !shared_inside {
            self.out.loans.push(Loan { region, place: of.clone(), kind, from, at, holder: to.local, behind, captured: false });
        }
    }

    fn leads_to_static(&mut self, t: &Typed) -> bool {
        let c = &mut self.low.c;
        let Kind::Ref(false, _) = c.t.kind(t.ty) else { return false };
        let Some(of) = self.regions.part(c, t, 0) else { return false };
        let Kind::Adt(d, _) = c.t.kind(of.ty) else { return false };
        if c.r.defs[d as usize].kind != ftl_syntax::Kind::Struct {
            return false;
        }
        (0..c.fields(d).len()).any(|k| {
            let field = self.regions.field(c, &of, d, k);
            field.is_some_and(|f| matches!(c.t.kind(f.ty), Kind::Ref(false, _)) && f.regs.first() == Some(&STATIC))
        })
    }

    fn made(&mut self, to: &Place, ty: Ty, ops: &[(u32, Op)], at: At) {
        let Some(dest) = self.place(to) else { return };
        // The graph leaves out some coercions to raw pointers.
        if let Kind::Tuple(types) = self.low.c.t.kind(ty) {
            for (k, o) in ops {
                if let Op::Move(x) = o
                    && x.path.is_empty()
                    && matches!(self.low.c.t.kind(self.low.c.t.at(types, *k as usize)), Kind::Ptr(..))
                {
                    self.out.loans.retain(|l| l.holder != x.local);
                }
            }
        }
        // `[&mut a, &mut b]` of raw pointers: the references end where they are turned into those.
        if let Kind::Array(of, _) = self.low.c.t.kind(ty)
            && matches!(self.low.c.t.kind(of), Kind::Ptr(..))
        {
            for (_, o) in ops {
                if let Op::Move(x) = o
                    && x.path.is_empty()
                    && self.f.locals[x.local as usize].what == What::Temp
                {
                    self.out.locals[x.local as usize].regs.clear();
                    self.out.loans.retain(|l| l.holder != x.local);
                }
            }
        }
        if dest.regs.is_empty() {
            return;
        }
        let all: Vec<Option<Typed>> = ops.iter().map(|x| self.op(&x.1)).collect();
        match self.low.c.t.kind(ty) {
            Kind::Tuple(_) | Kind::Closure(..) => {
                let closure = matches!(self.low.c.t.kind(ty), Kind::Closure(..));
                for (&(k, _), t) in ops.iter().zip(all) {
                    // What a closure takes of a `&T` may be more than what rustc takes: nothing is told about
                    // its lifetimes if `T` has a `&'static` field, which would then do.
                    if closure && t.as_ref().is_some_and(|t| self.leads_to_static(t)) {
                        continue;
                    }
                    let part = self.regions.part(&mut self.low.c, &dest, k as usize);
                    self.flows(t, part, at);
                }
            }
            Kind::Array(..) => {
                for t in all {
                    let part = self.regions.part(&mut self.low.c, &dest, 0);
                    self.flows(t, part, at);
                }
            }
            Kind::Adt(d, _) => {
                // Which variant it is can be seen from what goes into it.
                let mut found = variants(&self.low.c, d).into_iter().filter_map(|v| {
                    if self.low.c.fields(v).len() != ops.len() {
                        return None;
                    }
                    let fields: Vec<Typed> = ops.iter().filter_map(|x| self.regions.field(&mut self.low.c, &dest, v, x.0 as usize)).collect();
                    let same = fields.len() == ops.len() && fields.iter().zip(&all).all(|(f, t)| t.as_ref().is_none_or(|t| t.ty == f.ty));
                    same.then_some(fields)
                });
                if let (Some(fields), None) = (found.next(), found.next()) {
                    for (f, t) in fields.into_iter().zip(all) {
                        self.flows(t, Some(f), at);
                    }
                }
            }
            _ => {}
        }
    }

    fn call(&mut self, callee: &Callee, args: &[Op], to: &Place, at: At) {
        let Callee::Known(f) = callee else { return };
        let Kind::FnDef(d, list) = self.low.c.t.kind(*f) else { return };
        let dest = self.place(to);
        let given: Vec<Option<Typed>> = args.iter().map(|a| self.op(a)).collect();
        if given.iter().flatten().all(|t| t.regs.is_empty()) && dest.as_ref().is_none_or(|t| t.regs.is_empty()) {
            return;
        }
        let sig = self.regions.signature(&mut self.low.c, &mut self.out.cons, d, list, at);
        for (a, b) in sig.wheres {
            self.out.cons.outlives(a, b, at);
        }
        if given.len() == sig.params.len() {
            // The graph leaves out some coercions of a `&mut` that is borrowed again.
            for (a, p) in args.iter().zip(&sig.params) {
                let Op::Move(x) = a else { continue };
                match self.low.c.t.kind(p.ty) {
                    Kind::Ptr(..) => self.out.loans.retain(|l| !x.path.is_empty() || l.holder != x.local),
                    Kind::Ref(false, _) if x.path.is_empty() => {
                        for l in self.out.loans.iter_mut().filter(|l| l.holder == x.local && matches!(l.kind, Borrow::Mut { .. })) {
                            l.kind = Borrow::Shared;
                            self.out.shared.insert(l.from);
                        }
                    }
                    _ => {}
                }
            }
            for (a, p) in given.into_iter().zip(sig.params) {
                self.flows(a, Some(p), at);
            }
        }
        self.flows(Some(sig.ret), dest, at);
    }

    fn body(&mut self) {
        let f = self.f;
        for (b, block) in f.blocks.iter().enumerate() {
            if block.unwinds {
                continue;
            }
            for (k, (step, at)) in block.steps.iter().enumerate() {
                let Step::Assign(to, v) = step else { continue };
                let at = *at;
                match v {
                    // What a raw pointer points to is not looked after.
                    Value::Cast(_, t) if matches!(self.low.c.t.kind(*t), Kind::Ptr(..)) => {}
                    Value::Use(o) | Value::Cast(o, _) => {
                        let (from, to) = (self.op(o), self.place(to));
                        self.flows(from, to, at);
                    }
                    Value::Ref(kind, of) => {
                        let shared = matches!(self.place(to).map(|t| self.low.c.t.kind(t.ty)), Some(Kind::Ref(false, _) | Kind::Ptr(..)));
                        let kind = if matches!(kind, Borrow::Mut { .. }) && shared { Borrow::Shared } else { *kind };
                        self.borrow(to, kind, of, (b as u32, k as u32), at);
                    }
                    Value::Made(ty, ops) => {
                        if let Kind::Closure(n, _) = self.low.c.t.kind(*ty) {
                            self.mark(n, ops);
                        }
                        self.made(to, *ty, ops, at);
                    }
                    Value::Raw(..) | Value::Computed(_) | Value::Look(_) => {}
                }
            }
            if let Some((End::Call { callee, args, to, .. }, at)) = &block.end {
                self.call(callee, args, to, *at);
            }
        }
    }
}
