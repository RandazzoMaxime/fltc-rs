//! Expressions: values into places, operands, and places.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id};
use ftl_types::ty::*;

use super::super::flow::{Borrow, Callee, End, Op, Part, Place, Step, Value};
use super::{Builder, expected, part_ty, whole};

pub(super) const MUT: Borrow = Borrow::Mut { two_phase: false };

fn borrow(mutable: bool) -> Borrow {
    if mutable { MUT } else { Borrow::Shared }
}

impl Builder<'_, '_> {
    pub(super) fn constant(&mut self, to: Place, t: Ty) {
        self.assign(to, Value::Use(Op::Constant(t)));
    }

    pub(super) fn reference(&mut self, m: bool, t: Ty) -> Ty {
        self.low.c.t.make(Kind::Ref(m, t))
    }

    /// A temporary with a borrow of a place, moved on.
    pub(super) fn borrowed(&mut self, b: Borrow, p: Place, of: Ty) -> Op {
        let t = self.reference(b != Borrow::Shared, of);
        let r = self.temp(t);
        self.assign(whole(r), Value::Ref(b, p));
        Op::Move(whole(r))
    }

    /// Whether it is a `&mut` that is somewhere, which is borrowed again where its type is known.
    fn borrows_again(&mut self, id: Id) -> bool {
        self.is_place(id) && matches!(self.kind_of(id), Kind::Ref(true, _))
    }

    /// The value of an expression, to be used by what comes next.
    pub(super) fn operand(&mut self, id: Id) -> Op {
        let t = self.ty(id);
        let tree = self.tree.clone();
        match tree.exprs[id as usize].e {
            E::Int(_) | E::Float(_) | E::Str(_) | E::Bytes(_) | E::CStr(_) | E::Param(_) | E::Const(..) | E::Fn | E::Ahead(_) | E::OffsetOf(..) => {
                (self.extend, self.coercing) = (None, false);
                Op::Constant(t)
            }
            _ => {
                let l = self.temp(t);
                self.into(whole(l), id);
                self.consume(whole(l), t)
            }
        }
    }

    /// An argument of a call, or a field of a value: a `&mut` that it has is only borrowed again.
    pub(super) fn argument(&mut self, id: Id) -> Op {
        self.coercing = true;
        self.operand(id)
    }

    /// The same, where `shared` says that a `&` is wanted: then a `&mut` is only borrowed to be read.
    fn argument_as(&mut self, x: Id, shared: bool) -> Op {
        if !shared || !self.borrows_again(x) {
            return self.argument(x);
        }
        let p = self.place(x, false).then(Part::Deref);
        let to = self.low.pointee(self.ty(x));
        self.borrowed(Borrow::Shared, p, to)
    }

    /// Puts the value of an expression into a place.
    pub(super) fn into(&mut self, to: Place, id: Id) {
        let extend = self.extend.take();
        let coercing = std::mem::take(&mut self.coercing);
        let around = std::mem::replace(&mut self.at, self.tree.spans[id as usize]);
        let tree = self.tree.clone();
        let t = self.ty(id);
        match &tree.exprs[id as usize].e {
            E::Local(_) | E::Static(_) | E::Field(..) | E::Index(..) | E::OverIndex(..) | E::Deref(_) | E::OverDeref(_) => {
                if coercing && self.borrows_again(id) {
                    let shared = to.path.is_empty() && matches!(self.low.c.t.kind(self.f.locals[to.local as usize].ty), Kind::Ref(false, _));
                    let p = self.place(id, !shared);
                    let how = if shared { Borrow::Shared } else { Borrow::Mut { two_phase: true } };
                    self.assign(to, Value::Ref(how, p.then(Part::Deref)));
                } else {
                    let p = self.place(id, false);
                    let op = self.consume(p, t);
                    self.assign(to, Value::Use(op));
                }
            }
            E::Int(_) | E::Float(_) | E::Str(_) | E::Bytes(_) | E::CStr(_) | E::Param(_) | E::Const(..) | E::Fn | E::Ahead(_) | E::OffsetOf(..) => {
                self.constant(to, t);
            }
            E::Adt(d, fields, base) => self.adt(to, *d, fields, *base, t, extend),
            E::Tuple(l) | E::Array(l) => {
                let mut ops = vec![];
                for (k, &x) in l.iter().enumerate() {
                    self.extend = extend;
                    ops.push((k as u32, self.argument(x)));
                }
                match ops.is_empty() {
                    true => self.constant(to, t),
                    false => self.assign(to, Value::Made(t, ops)),
                }
            }
            E::Repeat(x) => {
                let op = self.operand(*x);
                self.assign(to, Value::Made(t, vec![(0, op)]));
            }
            E::Call(f, l) => self.call(to, id, *f, l, extend),
            E::CallTrait(tr, f, l) => self.call_trait(to, id, *tr, *f, l),
            E::Await(x) => {
                let of = self.ty(*x);
                let a = self.kept(of, self.temps);
                self.into(whole(a), *x);
                let next = self.new_block();
                self.end(End::Suspend(next));
                self.cur = next;
                // What comes out may refer to what the future did.
                self.assign(to, Value::Cast(Op::Move(whole(a)), t));
            }
            E::Ref(m, x) => {
                if !m && self.promotable(*x) {
                    self.constant(to, t);
                } else {
                    self.extend = extend;
                    let p = self.place(*x, *m);
                    self.assign(to, Value::Ref(borrow(*m), p));
                }
            }
            E::Raw(m, x) => {
                self.extend = extend;
                let p = self.place(*x, *m);
                self.assign(to, Value::Raw(*m, p));
            }
            E::Neg(x) | E::Not(x) => {
                let op = self.operand(*x);
                self.assign(to, Value::Computed(vec![op]));
            }
            E::Bin(_, a, b) => {
                let a = self.operand(*a);
                let b = self.operand(*b);
                self.assign(to, Value::Computed(vec![a, b]));
            }
            E::And(..) | E::Or(..) | E::Let(..) => {
                let (yes, no, join) = (self.new_block(), self.new_block(), self.new_block());
                self.cond(id, yes, no, self.temps);
                for b in [yes, no] {
                    self.cur = b;
                    self.constant(to.clone(), t);
                    self.goto(join);
                }
                self.cur = join;
            }
            E::Assign(a, b) => {
                let of = self.ty(*a);
                self.coercing = true;
                let value = self.operand(*b);
                let p = self.place(*a, true);
                if self.facts.may_drop(self.low, of) {
                    self.drop_of(p.clone());
                }
                self.assign(p, Value::Use(value));
                self.constant(to, t);
            }
            E::AssignOp(_, a, b) => {
                let b = self.operand(*b);
                let p = self.place(*a, true);
                self.assign(p.clone(), Value::Computed(vec![Op::Copy(p), b]));
                self.constant(to, t);
            }
            E::Cast(x) | E::Coerce(x) => {
                self.extend = extend;
                let op = if self.borrows_again(*x) {
                    let of = self.ty(*x);
                    let p = self.place(*x, true).then(Part::Deref);
                    let pointee = self.low.pointee(of);
                    match self.low.c.t.kind(t) {
                        Kind::Ptr(m, _) => {
                            let r = self.temp(of);
                            self.assign(whole(r), Value::Raw(m, p));
                            Op::Move(whole(r))
                        }
                        Kind::Ref(m, _) => self.borrowed(borrow(m), p, pointee),
                        _ => self.borrowed(MUT, p, pointee),
                    }
                } else {
                    self.argument(*x)
                };
                self.assign(to, Value::Cast(op, t));
            }
            E::Never(x) => {
                let of = self.ty(*x);
                let l = self.temp(of);
                self.into(whole(l), *x);
                self.never();
            }
            E::Block(stmts, end) => self.block(to, id, stmts, *end, extend, coercing),
            E::If(on, yes, no) => self.if_(to, id, *on, *yes, *no, extend, coercing),
            E::Match(on, arms) => self.match_(to, *on, arms, extend, coercing),
            E::Loop(label, body) => self.loop_(to, *label, *body),
            E::While(label, on, body) => self.while_(to, *label, *on, *body),
            E::For(label, p, iter, next, body) => self.for_(to, *label, *p, *iter, *next, *body),
            E::Labeled(label, x) => self.labeled(to, *label, *x),
            E::Break(label, x) => self.break_(*label, *x),
            E::Continue(label) => self.continue_(*label),
            E::Return(x) => self.return_(*x),
            E::Try(x, branch, from, block) => self.try_(to, *x, *branch, *from, *block),
            E::Closure(n) => self.closure(to, *n, t),
            E::Format(f) => {
                let mut ops = vec![];
                for (k, &x) in f.args.iter().enumerate() {
                    let of = self.ty(x);
                    self.extend = extend;
                    let p = self.place(x, false);
                    ops.push((k as u32, self.borrowed(Borrow::Shared, p, of)));
                }
                match ops.is_empty() {
                    true => self.constant(to, t),
                    false => self.assign(to, Value::Made(t, ops)),
                }
            }
            E::Panic(x) => {
                if let Some(x) = x {
                    self.operand(*x);
                }
                self.never();
            }
            E::Asm(..) => self.fail("asm!"),
            E::Missing(_) => self.fail("an expression that is missing"),
        }
        self.at = around;
    }

    fn adt(&mut self, to: Place, d: u32, fields: &[(u32, Id)], base: Option<Id>, t: Ty, extend: Option<usize>) {
        let written = self.low.c.fields(d);
        let mut ops = vec![];
        for &(k, x) in fields {
            let shared = written.get(k as usize).is_some_and(|f| matches!(self.low.c.t.kind(f.ty), Kind::Ref(false, _)));
            self.extend = extend;
            ops.push((k, self.argument_as(x, shared)));
        }
        if let Some(base) = base {
            let of = self.ty(base);
            let from = self.place(base, false);
            if let Kind::Adt(_, args) = self.low.c.t.kind(of) {
                for (k, ty) in self.low.field_types(d, args).into_iter().enumerate() {
                    let k = k as u32;
                    if fields.iter().all(|f| f.0 != k) {
                        let l = self.temp(ty);
                        let op = self.consume(from.clone().then(Part::Field(k)), ty);
                        self.assign(whole(l), Value::Use(op));
                        ops.push((k, Op::Move(whole(l))));
                    }
                }
            }
        }
        self.assign(to, Value::Made(t, ops));
    }

    /// Ends the block with a call, and goes on after it if it returns.
    pub(super) fn emit_call(&mut self, callee: Callee, args: Vec<Op>, to: Place, returns: bool) {
        let next = returns.then(|| self.new_block());
        self.end(End::Call { callee, args, to, next });
        self.cur = match next {
            Some(b) => b,
            None => self.new_block(),
        };
    }

    fn call(&mut self, to: Place, id: Id, f: Id, args: &[Id], extend: Option<usize>) {
        let t = self.ty(id);
        let of = self.ty(f);
        let callee = match self.low.c.t.kind(of) {
            Kind::FnDef(d, _) => {
                if matches!(self.low.c.r.defs[d as usize].kind, K::Variant | K::Struct) {
                    let mut ops = vec![];
                    for (k, &x) in args.iter().enumerate() {
                        self.extend = extend;
                        ops.push((k as u32, self.argument(x)));
                    }
                    return self.assign(to, Value::Made(t, ops));
                }
                Callee::Known(of)
            }
            Kind::Closure(n, _) => {
                let captures = self.low.captures_of(n);
                // As asked for where it was passed, as in `let c = as_fn_once(|| ..)`.
                if captures.once || self.facts.expected.get(&n) == Some(&super::super::flow::Kind::FnOnce) {
                    Callee::Value(self.operand(f))
                } else {
                    let changes = captures.changes || self.writes_through(&captures);
                    let p = self.place(f, changes);
                    // Calling it needs no `mut` where only what a `&mut` refers to is changed.
                    let how = if captures.changes { MUT } else { Borrow::Shared };
                    Callee::Value(self.borrowed(how, p, of))
                }
            }
            _ => Callee::Value(self.operand(f)),
        };
        // The receiver of a method, and the left side of `+=`, are borrowed in two steps.
        let (a, x) = self.at;
        let node = self.low.c.r.ast(a).nodes.get((x & !ftl_expand::BY_TOKEN) as usize);
        let two_phase = node.is_some_and(|n| matches!(n.kind, K::Method | K::AssignOp));
        let tree = self.tree.clone();
        let mut ops = vec![];
        for (k, &x) in args.iter().enumerate() {
            if let (E::Closure(n), Kind::FnDef(d, _)) = (&tree.exprs[x as usize].e, self.low.c.t.kind(of))
                && let Some(kind) = expected(self.low, d, k)
            {
                self.facts.expected.insert(*n, kind);
            }
            let shared = match self.low.c.t.kind(of) {
                Kind::FnDef(d, _) => self.low.c.sig(d).params.get(k).is_some_and(|&p| matches!(self.low.c.t.kind(p), Kind::Ref(false, _))),
                _ => false,
            };
            if shared && self.borrows_again(x) {
                ops.push(self.argument_as(x, true));
                continue;
            }
            // Where nothing says that a reference is expected, it is moved, as by `drop(r)`.
            if self.borrows_again(x) && self.takes_anything(f, of, k) {
                ops.push(self.operand(x));
                continue;
            }
            match tree.exprs[x as usize].e {
                E::Ref(true, y) if k == 0 && two_phase => {
                    let of = self.ty(y);
                    let p = self.place(y, true);
                    ops.push(self.borrowed(Borrow::Mut { two_phase: true }, p, of));
                }
                _ => ops.push(self.argument(x)),
            }
        }
        let returns = !self.facts.uninhabited(self.low, t);
        self.emit_call(callee, ops, to, returns);
    }

    /// Whether the `k`-th parameter of a function is a type parameter of its own, which nothing else tells of.
    fn takes_anything(&mut self, f: Id, of: Ty, k: usize) -> bool {
        let Kind::FnDef(d, _) = self.low.c.t.kind(of) else { return false };
        // Not with `f::<T>(..)`.
        let (a, x) = self.tree.spans[f as usize];
        let ast = self.low.c.r.ast(a);
        let Some(n) = ast.nodes.get((x & !ftl_expand::BY_TOKEN) as usize) else { return false };
        if ast.tokens.kind[n.tok as usize..].iter().take_while(|&&t| t != b'(').any(|&t| t == b'<') {
            return false;
        }
        let parent = self.low.c.generics(d).parent;
        let sig = self.low.c.sig(d);
        let own = sig.params.get(k).is_some_and(|&p| matches!(self.low.c.t.kind(p), Kind::Param(i, _) if i as usize >= parent));
        own && sig.params.iter().enumerate().filter(|x| x.0 != k).map(|x| x.1).chain([&sig.ret]).all(|&t| !self.low.c.t.has(t, PARAM))
    }

    fn call_trait(&mut self, to: Place, id: Id, tr: u32, f: Id, args: &[Id]) {
        let t = self.ty(id);
        let of = self.ty(f);
        let lang = &self.low.c.lang;
        let once = tr == lang.fn_once || tr == lang.async_fn_once;
        let changes = tr == lang.call_mut || tr == lang.async_fn_mut;
        let op = if once {
            self.argument(f)
        } else {
            let p = self.place(f, changes);
            self.borrowed(borrow(changes), p, of)
        };
        let ops = args.iter().map(|&x| self.argument(x)).collect();
        let returns = !self.facts.uninhabited(self.low, t);
        self.emit_call(Callee::Value(op), ops, to, returns);
    }

    /// The place of an expression; a value that has none gets a temporary one.
    pub(super) fn place(&mut self, id: Id, mutate: bool) -> Place {
        let around = std::mem::replace(&mut self.at, self.tree.spans[id as usize]);
        let tree = self.tree.clone();
        let out = match &tree.exprs[id as usize].e {
            E::Local(l) => match self.captured(id) {
                Some(p) => p,
                None => match self.vars.get(l) {
                    Some(&x) => match self.guarded.get(l) {
                        Some(&r) => whole(r).then(Part::Deref),
                        None => whole(x),
                    },
                    None => {
                        self.fail("a variable that is not there");
                        whole(0)
                    }
                },
            },
            E::Field(x, k) => match self.captured(id) {
                Some(p) => p,
                None => self.place(*x, mutate).then(Part::Field(*k)),
            },
            E::Static(d) => {
                let t = self.ty(id);
                let ptr = match self.static_is_mut(*d) {
                    true => self.low.c.t.make(Kind::Ptr(true, t)),
                    false => self.reference(false, t),
                };
                let l = self.temp(ptr);
                self.constant(whole(l), ptr);
                whole(l).then(Part::Deref)
            }
            E::Deref(x) => self.place(*x, mutate).then(Part::Deref),
            E::OverDeref(x) => {
                let of = self.ty(*x);
                if self.low.is_box(of) { self.place(*x, mutate).then(Part::Deref) } else { self.overloaded(*x, None, self.ty(id), mutate) }
            }
            E::Index(x, i) => {
                let p = self.place(*x, mutate);
                self.operand(*i);
                p.then(Part::Index)
            }
            E::OverIndex(x, i) => self.overloaded(*x, Some(*i), self.ty(id), mutate),
            _ => {
                let t = self.ty(id);
                let scope = self.extend.unwrap_or(self.temps);
                let l = self.temp(t);
                self.push(Step::Live(l));
                self.into(whole(l), id);
                let drops = self.facts.may_drop(self.low, t);
                self.scopes[scope].push((l, drops));
                whole(l)
            }
        };
        self.at = around;
        out
    }

    /// `*Deref::deref(&x)` and `*Index::index(&x, i)`, or their `mut` forms.
    fn overloaded(&mut self, x: Id, index: Option<Id>, out: Ty, mutate: bool) -> Place {
        let of = self.ty(x);
        // Without `IndexMut` or `DerefMut` there is only a `&`, which the checks then tell about.
        let mutate = mutate && {
            let lang = &self.low.c.lang;
            let has = match index {
                None => self.low.c.has_trait(lang.deref_mut, &[of]),
                Some(i) => self.low.c.has_trait(lang.index_mut, &[of, self.ty(i)]),
            };
            has != ftl_types::infer::Tri::No
        };
        let p = self.place(x, mutate);
        let mut args = vec![self.borrowed(borrow(mutate), p, of)];
        let lang = &self.low.c.lang;
        let (tr, name) = match (index.is_some(), mutate) {
            (false, false) => (lang.deref, "deref"),
            (false, true) => (lang.deref_mut, "deref_mut"),
            (true, false) => (lang.index, "index"),
            (true, true) => (lang.index_mut, "index_mut"),
        };
        let f = self.low.method(tr, name);
        let mut of_what = vec![of];
        if let Some(i) = index {
            of_what.push(self.ty(i));
            args.push(self.operand(i));
        }
        let list = self.low.c.t.list(&of_what);
        let callee = self.low.c.t.make(Kind::FnDef(f, list));
        let t = self.reference(mutate, out);
        let l = self.temp(t);
        self.emit_call(Callee::Known(callee), args, whole(l), true);
        whole(l).then(Part::Deref)
    }

    fn static_is_mut(&self, d: u32) -> bool {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let n = ast.nodes[def.node as usize];
        let t = &ast.tokens;
        // `static mut NAME`: the word before the name.
        let tok = n.tok as usize;
        tok > 0 && t.kind[tok - 1] == ftl_syntax::lex::IDENT && t.data[tok - 1] == ftl_syntax::lex::kw::mut_
    }

    /// Whether `&value` may be a reference to a constant, which lives forever.
    fn promotable(&mut self, id: Id) -> bool {
        let tree = self.tree.clone();
        match &tree.exprs[id as usize].e {
            E::Int(_) | E::Float(_) | E::Str(_) | E::Bytes(_) | E::CStr(_) | E::Param(_) | E::Const(..) | E::Fn | E::Ahead(_) | E::OffsetOf(..) => true,
            E::Adt(_, fields, None) => {
                let t = self.ty(id);
                !self.facts.may_drop(self.low, t) && fields.iter().all(|f| self.promotable(f.1))
            }
            E::Call(f, l) => {
                matches!(self.kind_of(*f), Kind::FnDef(d, _) if matches!(self.low.c.r.defs[d as usize].kind, K::Variant | K::Struct)) && {
                    let t = self.ty(id);
                    !self.facts.may_drop(self.low, t) && l.iter().all(|&x| self.promotable(x))
                }
            }
            E::Tuple(l) | E::Array(l) => l.iter().all(|&x| self.promotable(x)),
            E::Repeat(x) | E::Neg(x) | E::Not(x) | E::Cast(x) | E::Coerce(x) | E::Field(x, _) | E::Ref(false, x) => self.promotable(*x),
            E::Bin(_, a, b) => self.promotable(*a) && self.promotable(*b),
            E::Block(l, Some(x)) if l.is_empty() => self.promotable(*x),
            _ => false,
        }
    }

    /// The type of the variant of an `Option` or `ControlFlow` that is in a place.
    pub(super) fn inside(&mut self, p: &Place, t: Ty, variant: u32) -> (Place, Ty) {
        let ty = part_ty(self.low, t, Some(variant), Part::Field(0));
        (p.clone().then(Part::Variant(variant)).then(Part::Field(0)), ty)
    }

    /// What a function that is known gives.
    pub(super) fn result_of(&mut self, f: Ty) -> Ty {
        match self.low.c.t.kind(f) {
            Kind::FnDef(d, args) => self.low.result(d, args),
            _ => ERROR,
        }
    }

    pub(super) fn has_let(&self, id: Id) -> bool {
        match self.tree.exprs[id as usize].e {
            E::Let(..) => true,
            E::And(a, b) | E::Or(a, b) => self.has_let(a) || self.has_let(b),
            _ => false,
        }
    }
}
