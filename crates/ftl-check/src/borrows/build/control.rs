//! Blocks, `let`, conditions, loops and what leaves them.

use ftl_types::tree::{By, E, Id, P, Pid, Stmt};
use ftl_types::ty::*;

use super::super::flow::{Borrow, Callee, End, Op, Part, Place, Step, Value};
use super::{Builder, Target, part_ty, whole};

impl Builder<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn block(&mut self, to: Place, id: Id, stmts: &[Stmt], end: Option<Id>, extend: Option<usize>, coercing: bool) {
        let scope = self.push_scope();
        for s in stmts {
            match *s {
                Stmt::Let(p, init, no) => self.let_(p, init, no, scope),
                // Its variables live as long as what is around the block.
                Stmt::Super(p, init) => self.let_(p, init, None, extend.unwrap_or(self.temps)),
                Stmt::Expr(x) => self.statement(x),
            }
        }
        match end {
            Some(x) if self.edition_of(id) >= 2024 => {
                // Temporaries of the last expression go before the variables of the block.
                self.with_temps(|b| {
                    (b.extend, b.coercing) = (extend, coercing);
                    b.into(to, x);
                });
            }
            Some(x) => {
                (self.extend, self.coercing) = (extend, coercing);
                self.into(to, x);
            }
            None => {
                let t = self.ty(id);
                if t != NEVER {
                    self.constant(to, t);
                }
            }
        }
        self.pop_scope(scope);
    }

    fn edition_of(&self, id: Id) -> u32 {
        self.tree.editions.iter().find(|e| e.0 == id).map_or(self.edition, |e| e.1)
    }

    /// An expression whose value nobody needs.
    fn statement(&mut self, id: Id) {
        self.with_temps(|b| {
            let t = b.ty(id);
            let l = b.temp(t);
            b.into(whole(l), id);
            if b.facts.may_drop(b.low, t) {
                b.scopes[b.temps].push((l, true));
            }
        });
    }

    fn let_(&mut self, p: Pid, init: Option<Id>, no: Option<Id>, scope: usize) {
        let tree = self.tree.clone();
        self.at = tree.pat_spans[p as usize];
        let Some(init) = init else {
            self.declare(p, scope, true);
            return;
        };
        let typed = tree.typed_lets.contains(&p);
        // A value goes directly to a name for all of it.
        if let (P::Bind(v, By::Value, None), None) = (&tree.pats[p as usize].p, no) {
            let t = tree.pats[p as usize].ty;
            let (l, drops) = self.variable(*v, t, p);
            self.with_temps(|b| {
                (b.extend, b.coercing) = (Some(scope), typed);
                b.into(whole(l), init);
            });
            self.scopes[scope].push((l, drops));
            return;
        }
        let fail = no.map(|_| self.new_block());
        self.with_temps(|b| {
            let at = b.at;
            let value = if b.is_place(init) {
                b.place(init, b.binds(p, By::RefMut))
            } else {
                // What a name refers to lives as long as the name.
                let into = if b.binds(p, By::Ref) || b.binds(p, By::RefMut) { scope } else { b.temps };
                (b.extend, b.coercing) = (Some(scope), typed);
                let t = b.ty(init);
                let l = b.temp(t);
                b.push(Step::Live(l));
                b.into(whole(l), init);
                let drops = b.facts.may_drop(b.low, t);
                b.scopes[into].push((l, drops));
                whole(l)
            };
            b.at = at;
            b.push(Step::Touch(value.clone()));
            b.test(p, &value, fail);
            if let (Some(no), Some(fail)) = (no, fail) {
                let yes = std::mem::replace(&mut b.cur, fail);
                b.exit_to(b.temps);
                let t = b.ty(no);
                let l = b.temp(t);
                b.into(whole(l), no);
                b.never();
                b.cur = yes;
                b.at = at;
            }
            b.declare(p, scope, true);
            b.assign_pat(p, &value, false);
        });
    }

    /// Goes to `yes` or `no`. Names that patterns in it bind go into the scope `bind`.
    pub(super) fn cond(&mut self, id: Id, yes: u32, no: u32, bind: usize) {
        let tree = self.tree.clone();
        let around = std::mem::replace(&mut self.at, tree.spans[id as usize]);
        match tree.exprs[id as usize].e {
            E::And(a, b) | E::Or(a, b) => {
                let and = matches!(tree.exprs[id as usize].e, E::And(..));
                let second = self.new_block();
                if and {
                    self.cond(a, second, no, bind);
                } else {
                    self.cond(a, yes, second, bind);
                }
                self.cur = second;
                self.cond(b, yes, no, bind);
            }
            E::Not(a) if self.ty(id) == BOOL && !self.has_let(a) => self.cond(a, no, yes, bind),
            E::Let(p, x) => {
                let value = self.place(x, self.binds(p, By::RefMut));
                self.at = tree.pat_spans[p as usize];
                self.push(Step::Touch(value.clone()));
                self.test(p, &value, Some(no));
                self.declare(p, bind, true);
                self.assign_pat(p, &value, false);
                self.goto(yes);
            }
            _ => {
                let t = self.temp(BOOL);
                self.with_temps(|b| b.into(whole(t), id));
                self.end(End::Branch(Some(Op::Move(whole(t))), vec![yes, no]));
            }
        }
        self.at = around;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn if_(&mut self, to: Place, id: Id, on: Id, yes: Id, no: Option<Id>, extend: Option<usize>, coercing: bool) {
        let (then, other, join) = (self.new_block(), self.new_block(), self.new_block());
        let outer = self.temps;
        // The names of `if let`, and since 2024 the temporaries of what it looks at, which `else` does not see.
        let scope = self.has_let(on).then(|| self.push_scope());
        if let Some(s) = scope
            && self.edition_of(id) >= 2024
        {
            self.temps = s;
        }
        self.cond(on, then, other, scope.unwrap_or(outer));
        self.cur = then;
        self.with_temps(|b| {
            (b.extend, b.coercing) = (extend, coercing);
            b.into(to.clone(), yes);
        });
        if let Some(s) = scope {
            self.exit_to(s);
        }
        self.goto(join);
        self.cur = other;
        self.temps = outer;
        if let Some(s) = scope {
            self.exit_to(s);
            self.scopes.truncate(s);
        }
        match no {
            Some(no) => self.with_temps(|b| {
                (b.extend, b.coercing) = (extend, coercing);
                b.into(to, no);
            }),
            None => self.constant(to, UNIT),
        }
        self.goto(join);
        self.cur = join;
    }

    pub(super) fn match_(&mut self, to: Place, on: Id, arms: &[(Pid, Option<Id>, Id)], extend: Option<usize>, coercing: bool) {
        let tree = self.tree.clone();
        let mutate = arms.iter().any(|a| self.binds(a.0, By::RefMut));
        let value = self.place(on, mutate);
        let around = std::mem::replace(&mut self.at, tree.spans[on as usize]);
        self.push(Step::Touch(value.clone()));
        self.at = around;
        if arms.is_empty() {
            return self.never();
        }
        let join = self.new_block();
        for (k, &(p, guard, body)) in arms.iter().enumerate() {
            self.at = tree.pat_spans[p as usize];
            let refutable = self.refutable(p);
            let next = (k + 1 < arms.len() && (refutable || guard.is_some())).then(|| self.new_block());
            self.probe(p, &value);
            if let Some(next) = next
                && refutable
            {
                let this = self.new_block();
                self.end(End::Branch(None, vec![this, next]));
                self.cur = this;
            }
            let scope = self.push_scope();
            if let Some(guard) = guard {
                // A `ref mut` name is the same in the guard and in the arm, so it is made first. Then nothing is left
                // to keep what is matched as it is.
                let early = self.binds(p, By::RefMut);
                let fake = (!early).then(|| {
                    // Nothing may change what is matched while the guard runs.
                    let t = self.reference(false, tree.pats[p as usize].ty);
                    let fake = self.temp(t);
                    self.assign(whole(fake), Value::Ref(Borrow::Fake, value.clone()));
                    fake
                });
                if early {
                    self.declare(p, scope, true);
                    self.assign_pat(p, &value, false);
                }
                let names = self.push_scope();
                if !early {
                    self.declare(p, names, false);
                    self.assign_pat(p, &value, true);
                }
                self.hide(p, names);
                let (yes, no) = (self.new_block(), self.new_block());
                // Temporaries of an `if let` are there in the arm.
                let temps = if self.has_let(guard) { scope } else { names };
                let outer = std::mem::replace(&mut self.temps, temps);
                // What `if let` binds in a guard is there in the arm, too.
                self.cond(guard, yes, no, scope);
                self.temps = outer;
                self.guarded.clear();
                self.cur = no;
                self.exit_to(scope);
                match next {
                    Some(next) => self.goto(next),
                    None => self.never(),
                }
                self.cur = yes;
                if let Some(fake) = fake {
                    self.push(Step::Touch(whole(fake)));
                }
                self.pop_scope(names);
            }
            self.at = tree.pat_spans[p as usize];
            if guard.is_none() || !self.binds(p, By::RefMut) {
                self.declare(p, scope, true);
                self.assign_pat(p, &value, false);
            }
            let outer = std::mem::replace(&mut self.temps, scope);
            (self.extend, self.coercing) = (extend, coercing);
            self.into(to.clone(), body);
            self.temps = outer;
            self.pop_scope(scope);
            self.goto(join);
            self.cur = next.unwrap_or_else(|| self.new_block());
        }
        self.cur = join;
    }

    /// Runs `f` as what `break` and `continue` with this label leave.
    fn target(&mut self, id: u32, to: Place, exit: u32, again: u32, f: impl FnOnce(&mut Self)) {
        self.targets.push(Target { id, depth: self.scopes.len(), exit, again, to });
        f(self);
        self.targets.pop();
    }

    /// The body of a loop, whose temporaries go each time.
    fn round(&mut self, body: Id) {
        self.with_temps(|b| {
            let t = b.ty(body);
            let l = b.temp(t);
            b.into(whole(l), body);
        });
    }

    pub(super) fn loop_(&mut self, to: Place, label: u32, body: Id) {
        let (header, exit) = (self.new_block(), self.new_block());
        self.goto(header);
        self.cur = header;
        self.target(label, to, exit, header, |b| b.round(body));
        self.goto(header);
        self.cur = exit;
    }

    pub(super) fn while_(&mut self, to: Place, label: u32, on: Id, body: Id) {
        let (header, exit) = (self.new_block(), self.new_block());
        self.goto(header);
        self.cur = header;
        // `break` has no value, so the loop gets its own only once.
        let unused = whole(self.temp(UNIT));
        self.target(label, unused, exit, header, |b| {
            let (yes, no) = (b.new_block(), b.new_block());
            if b.has_let(on) {
                let scope = b.push_scope();
                let outer = std::mem::replace(&mut b.temps, scope);
                b.cond(on, yes, no, scope);
                b.temps = outer;
                b.cur = no;
                b.exit_to(scope);
                b.goto(exit);
                b.cur = yes;
                b.round(body);
                b.pop_scope(scope);
            } else {
                b.cond(on, yes, no, b.temps);
                b.cur = no;
                b.goto(exit);
                b.cur = yes;
                b.round(body);
            }
            b.goto(header);
        });
        self.cur = exit;
        self.constant(to, UNIT);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn for_(&mut self, to: Place, label: u32, p: Pid, iter: Id, next: Ty, body: Id) {
        let tree = self.tree.clone();
        let outer = self.push_scope();
        let it = self.ty(iter);
        let all = self.kept(it, outer);
        // `for x in r` moves a `&mut` into `into_iter`, which takes anything.
        match tree.exprs[iter as usize].e {
            E::Call(f, ref args) if args.len() == 1 && self.is_place(args[0]) => {
                let of = self.operand(args[0]);
                let callee = self.ty(f);
                self.emit_call(Callee::Known(callee), vec![of], whole(all), true);
            }
            _ => self.into(whole(all), iter),
        }
        let (header, exit) = (self.new_block(), self.new_block());
        self.goto(header);
        self.cur = header;
        let unused = whole(self.temp(UNIT));
        self.target(label, unused, exit, header, |b| {
            let this = b.borrowed(super::expr::MUT, whole(all), it);
            let got = b.result_of(next);
            let got_in = b.temp(got);
            b.emit_call(Callee::Known(next), vec![this], whole(got_in), true);
            let look = b.temp(USIZE);
            b.assign(whole(look), Value::Look(whole(got_in)));
            let (yes, no) = b.fork(Some(Op::Move(whole(look))));
            b.cur = no;
            b.goto(exit);
            b.cur = yes;
            b.at = tree.pat_spans[p as usize];
            let scope = b.push_scope();
            let item = whole(got_in).then(Part::Variant(1)).then(Part::Field(0));
            b.declare(p, scope, true);
            b.assign_pat(p, &item, false);
            b.round(body);
            b.pop_scope(scope);
            b.goto(header);
        });
        self.cur = exit;
        self.pop_scope(outer);
        self.constant(to, UNIT);
    }

    pub(super) fn labeled(&mut self, to: Place, label: u32, x: Id) {
        let exit = self.new_block();
        self.target(label, to.clone(), exit, exit, |b| b.into(to, x));
        self.goto(exit);
        self.cur = exit;
    }

    fn found(&mut self, label: u32) -> Option<(usize, u32, u32, Place)> {
        let t = self.targets.iter().rev().find(|t| t.id == label);
        let out = t.map(|t| (t.depth, t.exit, t.again, t.to.clone()));
        if out.is_none() {
            self.fail("`break` to nowhere");
        }
        out
    }

    /// Leaves the scopes from `depth` on, and goes to `to` or returns.
    fn leave(&mut self, depth: usize, to: Option<u32>) {
        self.exit_to(depth);
        match to {
            Some(b) => self.goto(b),
            None => self.end(End::Return),
        }
        self.cur = self.new_block();
    }

    pub(super) fn break_(&mut self, label: u32, value: Option<Id>) {
        let Some((depth, exit, _, to)) = self.found(label) else { return };
        match value {
            Some(x) => {
                self.coercing = true;
                self.into(to, x);
            }
            None => self.constant(to, UNIT),
        }
        self.leave(depth, Some(exit));
    }

    pub(super) fn continue_(&mut self, label: u32) {
        let Some((depth, _, again, _)) = self.found(label) else { return };
        self.leave(depth, Some(again));
    }

    pub(super) fn return_(&mut self, value: Option<Id>) {
        match value {
            Some(x) => {
                self.coercing = true;
                self.into(whole(0), x);
            }
            None => self.constant(whole(0), UNIT),
        }
        self.leave(0, None);
    }

    /// `x?`: `Try::branch(x)`, and on a residual `return FromResidual::from_residual(r)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_(&mut self, to: Place, x: Id, branch: Ty, from: Ty, block: Option<u32>) {
        let value = self.operand(x);
        let flow = self.result_of(branch);
        let got = self.temp(flow);
        self.emit_call(Callee::Known(branch), vec![value], whole(got), true);
        let look = self.temp(USIZE);
        self.assign(whole(look), Value::Look(whole(got)));
        let (brk, cont) = self.fork(Some(Op::Move(whole(look))));
        self.cur = brk;
        let (p, residual) = self.inside(&whole(got), flow, 1);
        let r = self.temp(residual);
        let op = self.consume(p, residual);
        self.assign(whole(r), Value::Use(op));
        let (depth, exit, out) = match block {
            Some(label) => match self.found(label) {
                Some((depth, exit, _, out)) => (depth, Some(exit), out),
                None => return,
            },
            None => (0, None, whole(0)),
        };
        self.emit_call(Callee::Known(from), vec![Op::Move(whole(r))], out, true);
        self.leave(depth, exit);
        self.cur = cont;
        let p = whole(got).then(Part::Variant(0)).then(Part::Field(0));
        let ty = part_ty(self.low, flow, Some(0), Part::Field(0));
        let op = self.consume(p, ty);
        self.assign(to, Value::Use(op));
    }
}
