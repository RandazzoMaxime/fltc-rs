//! Makes the graph of a body from its tree, as the MIR of rustc: the order of evaluation, temporaries and how long
//! they live, moves and copies, reborrows, patterns, and what is destroyed at the end of a scope. Panics are left out.
//!
//! What is not understood gives no graph at all, and so nothing is told about the body (`FTL_LINT_STATS=1` says why,
//! `FTL_LINT_FLOW=name` prints the graphs).

mod control;
mod expr;
mod facts;
mod pat;
mod show;

use std::collections::HashMap;
use std::rc::Rc;

use ftl_lower::Low;
use ftl_lower::capture::Captures;
use ftl_types::tree::{E, Future, Id, Tree};
use ftl_types::ty::*;

pub use facts::part_ty;
use facts::{Facts, expected};

use super::flow::{self, Block, End, Flow, L, Local, Op, Part, Place, Step, Upvar, Value, What};
use crate::At;

/// The graph of a body, and those of the closures and `async` blocks in it. None if it has something that is not
/// understood.
pub fn flows(low: &mut Low, d: u32, tree: &Rc<Tree>) -> Vec<Flow> {
    let bounds = low.c.bounds(d);
    let env = Rc::new(low.c.elaborate(&bounds));
    let old = std::mem::replace(&mut low.c.i.env, env);
    // Which impls can be seen depends on the crate.
    let krate = std::mem::replace(&mut low.c.i.krate, low.c.r.defs[d as usize].krate);
    let mut facts = Facts::default();
    let mut out = vec![];
    let mut todo = vec![None];
    let mut failed = None;
    while let Some(closure) = todo.pop() {
        let mut b = Builder::new(low, d, tree.clone(), &mut facts, closure);
        if let Some(n) = closure {
            b.f.upvars = b.facts.upvars.get(&n).cloned().unwrap_or_default();
        }
        b.body(closure);
        failed = b.failed;
        todo.append(&mut b.closures);
        out.push(b.f);
        if failed.is_some() {
            break;
        }
    }
    (low.c.i.env, low.c.i.krate) = (old, krate);
    if let Some(why) = failed {
        if std::env::var_os("FTL_LINT_STATS").is_some() {
            eprintln!("stats: no check: {why}");
        }
        return vec![];
    }
    if let Some(name) = std::env::var_os("FTL_LINT_FLOW") {
        let own = low.c.r.s.names.get(low.c.r.defs[d as usize].name).to_string();
        if name.to_str() == Some(&own) {
            out.iter().for_each(|f| eprintln!("{}", show::show(f)));
        }
    }
    out
}

/// What `break` and `continue` leave.
struct Target {
    id: u32,
    /// How many scopes stay.
    depth: usize,
    exit: flow::B,
    again: flow::B,
    to: Place,
}

struct Builder<'x, 'a> {
    low: &'x mut Low<'a>,
    tree: Rc<Tree>,
    facts: &'x mut Facts,
    f: Flow,
    cur: flow::B,
    /// Where the expression that is being made was written.
    at: At,
    /// The local of each variable, by its number in the resolver.
    vars: HashMap<u32, L>,
    /// While a guard runs: names of its pattern, which it only sees through a reference in this temporary.
    guarded: HashMap<u32, L>,
    /// What each scope destroys at its end, and whether there is a destructor to run.
    scopes: Vec<Vec<(L, bool)>>,
    /// The scope that temporaries go into.
    temps: usize,
    /// For the next expression: temporaries that it refers to go into this scope instead.
    extend: Option<usize>,
    /// For the next expression: it is where the type is known, so a `&mut` is borrowed again and not moved.
    coercing: bool,
    targets: Vec<Target>,
    /// In a closure: what it captured, and the place of the closure.
    upvars: Option<(Rc<Captures>, Place)>,
    edition: u32,
    /// The closures that were found in it.
    closures: Vec<Option<u32>>,
    failed: Option<&'static str>,
}

fn whole(local: L) -> Place {
    Place { local, path: vec![] }
}

impl Place {
    fn then(mut self, part: Part) -> Place {
        self.path.push(part);
        self
    }
}

impl<'x, 'a> Builder<'x, 'a> {
    fn new(low: &'x mut Low<'a>, d: u32, tree: Rc<Tree>, facts: &'x mut Facts, closure: Option<u32>) -> Self {
        let f = Flow { owner: d, closure, locals: vec![], params: 0, blocks: vec![Block::default()], kind: flow::Kind::FnOnce, upvars: vec![] };
        let def = low.c.r.defs[d as usize];
        let edition = low.c.r.s.crates[def.krate as usize].unit.edition;
        let at = (def.ast, def.node);
        Builder {
            low,
            tree,
            facts,
            f,
            cur: 0,
            at,
            vars: HashMap::new(),
            guarded: HashMap::new(),
            scopes: vec![vec![]],
            temps: 0,
            extend: None,
            coercing: false,
            targets: vec![],
            upvars: None,
            edition,
            closures: vec![],
            failed: None,
        }
    }

    /// The whole of a function or of a closure.
    fn body(&mut self, closure: Option<u32>) {
        let (ret, root) = match closure {
            None => (self.tree.ret, self.tree.root),
            Some(n) => {
                let k = &self.low.c.closures[n as usize];
                (k.ret, k.body)
            }
        };
        if self.tree.spans.len() != self.tree.exprs.len() || self.tree.pat_spans.len() != self.tree.pats.len() {
            return self.fail("a tree without places");
        }
        self.local(ret, What::Result, self.at);
        let params: Vec<(u32, Ty)> = match closure {
            None => self.tree.params.clone(),
            Some(n) => self.closure_params(n),
        };
        if self.failed.is_some() {
            return;
        }
        // A name for a whole parameter is the parameter.
        let locals: Vec<L> = params.iter().map(|&(p, t)| self.param(p, t)).collect();
        self.f.params += locals.len() as u32;
        for (&(p, _), &l) in params.iter().zip(&locals) {
            if self.f.locals[l as usize].what == What::Param {
                self.declare(p, 0, true);
                self.assign_pat(p, &whole(l), false);
            }
        }
        self.coercing = true;
        self.into(whole(0), root);
        self.exit_to(0);
        self.end(End::Return);
    }

    /// The patterns of a closure's parameters, after the closure itself has been made the first one.
    fn closure_params(&mut self, n: u32) -> Vec<(u32, Ty)> {
        let k = &self.low.c.closures[n as usize];
        let (owner, params, pats, future) = (k.owner, k.params, k.pats.clone(), k.future);
        self.edition = k.edition;
        match future {
            Future::Closure(_) => self.fail("an async closure"),
            // The body of an `async fn` has the parameters of the function.
            Future::Fn => return self.tree.params.clone(),
            _ => {}
        }
        let captures = self.low.captures_of(n);
        let around = self.low.c.identity(owner);
        let own = self.low.c.t.make(Kind::Closure(n, around));
        let writes = self.writes_through(&captures);
        let kind = match () {
            _ if captures.once || future == Future::Block => flow::Kind::FnOnce,
            // A `move` closure with a `&mut` may hand it on, which `captures_of` does not tell.
            _ if writes && self.low.c.closures[n as usize].is_move => flow::Kind::FnOnce,
            _ if captures.changes || writes => flow::Kind::FnMut,
            _ => flow::Kind::Fn,
        };
        // Where a bound asks for `Fn` or `FnMut`, it is one, and its body has to do with that.
        let kind = match self.facts.expected.get(&n) {
            Some(&flow::Kind::Fn) => flow::Kind::Fn,
            Some(&flow::Kind::FnMut) if kind == flow::Kind::FnOnce => flow::Kind::FnMut,
            Some(&flow::Kind::FnOnce) => flow::Kind::FnOnce,
            _ => kind,
        };
        let t = match kind {
            flow::Kind::FnOnce => own,
            _ => self.low.c.t.make(Kind::Ref(kind == flow::Kind::FnMut, own)),
        };
        let l = self.local(t, What::Param, self.at);
        let base = if kind == flow::Kind::FnOnce { whole(l) } else { whole(l).then(Part::Deref) };
        self.f.kind = kind;
        self.f.params = 1;
        self.upvars = Some((captures, base));
        let types = self.low.c.t.get(params).to_vec();
        pats.into_iter().zip(types).collect()
    }

    /// What is changed through a captured `&mut` needs the closure to be `&mut`, too.
    fn writes_through(&self, captures: &Captures) -> bool {
        captures.list.iter().any(|c| c.how == ftl_lower::capture::How::Pointer && matches!(self.low.c.t.kind(c.ty), Kind::Ref(true, _)))
    }

    /// The local of a parameter.
    fn param(&mut self, p: u32, t: Ty) -> L {
        let at = self.tree.pat_spans[p as usize];
        if let ftl_types::tree::P::Bind(v, ftl_types::tree::By::Value, None) = self.tree.pats[p as usize].p {
            let mutable = self.is_mut(p);
            let l = self.local(t, What::Var(v, mutable), at);
            self.vars.insert(v, l);
            self.scopes[0].push((l, self.facts.may_drop(self.low, t)));
            return l;
        }
        let l = self.local(t, What::Param, at);
        self.scopes[0].push((l, self.facts.may_drop(self.low, t)));
        l
    }

    // Steps.

    fn fail(&mut self, why: &'static str) {
        self.failed.get_or_insert(why);
    }
    fn local(&mut self, ty: Ty, what: What, at: At) -> L {
        self.f.locals.push(Local { ty, what, at });
        self.f.locals.len() as L - 1
    }
    fn push(&mut self, s: Step) {
        self.f.blocks[self.cur as usize].steps.push((s, self.at));
    }
    fn assign(&mut self, to: Place, v: Value) {
        self.push(Step::Assign(to, v));
    }
    fn new_block(&mut self) -> flow::B {
        self.f.blocks.push(Block::default());
        self.f.blocks.len() as flow::B - 1
    }
    fn end(&mut self, e: End) {
        let at = self.at;
        self.f.blocks[self.cur as usize].end.get_or_insert((e, at));
    }
    fn goto(&mut self, b: flow::B) {
        self.end(End::Goto(b));
    }
    /// What follows is not reached.
    fn never(&mut self) {
        self.end(End::Unreachable);
        self.cur = self.new_block();
    }
    /// Goes on in one of two new blocks.
    fn fork(&mut self, on: Option<Op>) -> (flow::B, flow::B) {
        let (yes, no) = (self.new_block(), self.new_block());
        self.end(End::Branch(on, vec![yes, no]));
        (yes, no)
    }
    fn drop_of(&mut self, p: Place) {
        let next = self.new_block();
        self.end(End::Drop(p, next));
        self.cur = next;
    }

    // Scopes and temporaries.

    fn push_scope(&mut self) -> usize {
        self.scopes.push(vec![]);
        self.scopes.len() - 1
    }
    /// Destroys what is in the scopes from `depth` on, without leaving them.
    fn exit_to(&mut self, depth: usize) {
        for s in (depth..self.scopes.len()).rev() {
            for k in (0..self.scopes[s].len()).rev() {
                let (l, drops) = self.scopes[s][k];
                if drops {
                    self.drop_of(whole(l));
                }
                if k >= self.f.params as usize || s > 0 {
                    self.push(Step::Dead(l));
                }
            }
        }
    }
    fn pop_scope(&mut self, depth: usize) {
        self.exit_to(depth);
        self.scopes.truncate(depth);
    }
    /// A temporary that is used once, right away.
    fn temp(&mut self, t: Ty) -> L {
        self.local(t, What::Temp, self.at)
    }
    /// A temporary that stays until its scope ends.
    fn kept(&mut self, t: Ty, scope: usize) -> L {
        let l = self.temp(t);
        self.push(Step::Live(l));
        let drops = self.facts.may_drop(self.low, t);
        self.scopes[scope].push((l, drops));
        l
    }
    /// Runs `f` with a scope for its temporaries.
    fn with_temps<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let s = self.push_scope();
        let old = std::mem::replace(&mut self.temps, s);
        let out = f(self);
        self.temps = old;
        self.pop_scope(s);
        out
    }

    // Variables.

    fn is_mut(&self, p: u32) -> bool {
        let (a, x) = self.tree.pat_spans[p as usize];
        let ast = self.low.c.r.ast(a);
        match ast.nodes.get((x & !ftl_expand::BY_TOKEN) as usize) {
            // `mut x`, but not `ref mut x`.
            Some(n) if n.kind == ftl_syntax::Kind::Bind => n.b & 3 == 2,
            Some(n) if n.kind == ftl_syntax::Kind::SelfParam => n.a & 3 == 2,
            _ => false,
        }
    }

    /// The captured place that a path of fields names, if this is a closure that has it.
    fn captured(&mut self, id: Id) -> Option<Place> {
        let (captures, base) = self.upvars.as_ref()?;
        let (l, path) = self.path(id)?;
        if self.vars.contains_key(&l) {
            return None;
        }
        let Some(k) = captures.list.iter().position(|c| c.local == l && c.path == path) else { return self.gathered(id, l, &path) };
        let p = base.clone().then(Part::Field(k as u32));
        Some(match captures.list[k].how {
            ftl_lower::capture::How::Ref(_) => p.then(Part::Deref),
            _ => p,
        })
    }

    /// A value of which a closure only has some parts, which patterns look at: a temporary with what there is.
    fn gathered(&mut self, id: Id, local: u32, path: &[u32]) -> Option<Place> {
        let (captures, base) = self.upvars.as_ref()?;
        let parts: Vec<(Vec<u32>, Place)> = captures
            .list
            .iter()
            .enumerate()
            .filter(|(_, c)| c.local == local && c.path.starts_with(path))
            .map(|(k, c)| {
                let p = base.clone().then(Part::Field(k as u32));
                let p = if let ftl_lower::capture::How::Ref(_) = c.how { p.then(Part::Deref) } else { p };
                (c.path[path.len()..].to_vec(), p)
            })
            .collect();
        if parts.is_empty() {
            return None;
        }
        let t = self.ty(id);
        let l = self.temp(t);
        self.constant(whole(l), t);
        for (rest, from) in parts {
            let mut to = whole(l);
            for step in rest {
                if step >> 16 != 0 {
                    to = to.then(Part::Variant((step >> 16) - 1));
                }
                to = to.then(Part::Field(step & 0xffff));
            }
            self.assign(to, Value::Use(Op::Copy(from)));
        }
        Some(whole(l))
    }

    /// The local and fields that an expression names.
    fn path(&self, id: Id) -> Option<(u32, Vec<u32>)> {
        match self.tree.exprs[id as usize].e {
            E::Local(l) => Some((l, vec![])),
            E::Field(x, k) => {
                let (l, mut p) = self.path(x)?;
                p.push(k);
                Some((l, p))
            }
            _ => None,
        }
    }

    /// Makes a closure value: what it captures, in the order of its fields.
    fn closure(&mut self, to: Place, n: u32, t: Ty) {
        let k = &self.low.c.closures[n as usize];
        let future = k.future;
        match future {
            Future::Closure(_) => return self.fail("an async closure"),
            // The parameters go into the future of an `async fn`.
            Future::Fn => {
                self.closures.push(Some(n));
                let n = self.f.params;
                let ops = (1..=n).map(|l| (l - 1, self.consume(whole(l), self.f.locals[l as usize].ty))).collect();
                return self.assign(to, Value::Made(t, ops));
            }
            _ => {}
        }
        let captures = self.low.captures_of(n);
        self.closures.push(Some(n));
        let mut ops = vec![];
        let mut upvars = vec![];
        for (i, c) in captures.list.iter().enumerate() {
            let Some((place, ty, mutable, at)) = self.outer(c.local, &c.path) else { return self.fail("a capture that is not found") };
            use ftl_lower::capture::How;
            let mut by_ref = false;
            let op = match c.how {
                How::Ref(m) => {
                    by_ref = true;
                    let borrow = if m { expr::MUT } else { flow::Borrow::Shared };
                    self.borrowed(borrow, place, ty)
                }
                // A `move` closure takes the reference itself.
                How::Pointer if matches!(self.low.c.t.kind(ty), Kind::Ref(true, _)) && self.low.c.closures[n as usize].is_move => Op::Move(place),
                How::Pointer if matches!(self.low.c.t.kind(ty), Kind::Ref(true, _)) => {
                    let to = self.low.pointee(ty);
                    self.borrowed(expr::MUT, place.then(Part::Deref), to)
                }
                How::Pointer => Op::Copy(place),
                How::Value => {
                    // A `move` closure does not take a field out of what has a destructor, but all of it.
                    let whole = self.low.c.closures[n as usize].is_move && !self.facts.is_copy(self.low, ty);
                    match whole.then(|| self.before_drop(&place)).flatten() {
                        Some(all) => Op::Move(all),
                        None => self.consume(place, ty),
                    }
                }
            };
            upvars.push(Upvar { mutable, by_ref, at });
            ops.push((i as u32, op));
        }
        self.facts.upvars.insert(n, upvars);
        self.assign(to, Value::Made(t, ops));
    }

    /// A captured place as it is where the closure is made: place, type, whether it may be changed.
    fn outer(&mut self, local: u32, path: &[u32]) -> Option<(Place, Ty, bool, At)> {
        let (mut place, mut ty, mutable, at, mut done) = match self.vars.get(&local) {
            Some(&l) => {
                let x = &self.f.locals[l as usize];
                let mutable = matches!(x.what, What::Var(_, true));
                match self.guarded.get(&local) {
                    Some(&r) => (whole(r).then(Part::Deref), x.ty, false, x.at, 0),
                    None => (whole(l), x.ty, mutable, x.at, 0),
                }
            }
            None => {
                let (captures, base) = self.upvars.as_ref()?;
                let k = captures.list.iter().position(|c| c.local == local && path.starts_with(&c.path))?;
                let c = &captures.list[k];
                let (mut p, n, how, mut t) = (base.clone().then(Part::Field(k as u32)), c.path.len(), c.how, c.ty);
                if let ftl_lower::capture::How::Ref(_) = how {
                    p = p.then(Part::Deref);
                    t = self.low.pointee(t);
                }
                let up = self.f.upvars.get(k).copied();
                let mutable = up.is_some_and(|u| u.mutable);
                (p, t, mutable, up.map_or(self.at, |u| u.at), n)
            }
        };
        // What is behind a `&mut` can be changed, what is behind a `&` cannot.
        let mut mutable = mutable;
        while done < path.len() {
            let step = path[done];
            done += 1;
            if let Kind::Ref(m, to) = self.low.c.t.kind(ty) {
                (mutable, ty) = (m, to);
                place = place.then(Part::Deref);
            }
            let (variant, field) = if step >> 16 == 0 { (None, step) } else { (Some((step >> 16) - 1), step & 0xffff) };
            if let Some(v) = variant {
                place = place.then(Part::Variant(v));
            }
            ty = part_ty(self.low, ty, variant, Part::Field(field));
            place = place.then(Part::Field(field));
        }
        Some((place, ty, mutable, at))
    }

    /// The place up to the first value with a destructor that a part of is taken from.
    fn before_drop(&mut self, p: &Place) -> Option<Place> {
        let mut ty = self.f.locals[p.local as usize].ty;
        for (i, &part) in p.path.iter().enumerate() {
            if let (Part::Field(_), Kind::Adt(d, _)) = (part, self.low.c.t.kind(ty))
                && self.low.drop_impl(d).is_some()
            {
                return Some(Place { local: p.local, path: p.path[..i].to_vec() });
            }
            ty = part_ty(self.low, ty, None, part);
        }
        None
    }

    fn consume(&mut self, p: Place, t: Ty) -> Op {
        if self.facts.is_copy(self.low, t) { Op::Copy(p) } else { Op::Move(p) }
    }

    fn kind_of(&mut self, id: Id) -> Kind {
        let t = self.tree.exprs[id as usize].ty;
        self.low.c.t.kind(t)
    }
    fn ty(&self, id: Id) -> Ty {
        self.tree.exprs[id as usize].ty
    }
    fn is_place(&self, id: Id) -> bool {
        matches!(self.tree.exprs[id as usize].e, E::Local(_) | E::Static(_) | E::Field(..) | E::Index(..) | E::OverIndex(..) | E::Deref(_) | E::OverDeref(_))
    }
}
