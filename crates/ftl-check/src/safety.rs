//! What needs `unsafe`.
//!
//! Only what is outside of `unsafe` blocks is looked at, and nothing in an `unsafe fn`: there rustc only
//! warns, at most.

use ftl_lower::Low;
use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::*;

use crate::Problem;

struct Check<'a, 'b> {
    low: &'a mut Low<'b>,
    tree: &'a Tree,
    owner: u32,
    out: &'a mut Vec<Problem>,
}

pub fn body(low: &mut Low, d: u32, tree: &Tree, out: &mut Vec<Problem>) {
    // A body that was typed without places does not know its `unsafe` blocks either.
    if tree.spans.len() != tree.exprs.len() || is_fn(low, d) && qualifiers(low, d) & qual::UNSAFE != 0 {
        return;
    }
    let mut check = Check { low, tree, owner: d, out };
    for &(p, _) in &tree.params {
        check.pattern(p);
    }
    check.expr(tree.root);
}

fn is_fn(low: &Low, d: u32) -> bool {
    low.c.r.defs[d as usize].kind == K::Fn
}
/// The words in front of `fn`.
fn qualifiers(low: &Low, d: u32) -> u32 {
    let def = low.c.r.defs[d as usize];
    let ast = low.c.r.ast(def.ast);
    ast.list(ast.nodes[def.node as usize].a)[5]
}

impl Check<'_, '_> {
    fn report(&mut self, id: Id, what: &str) {
        let text = format!("{what} is unsafe and requires unsafe function or block");
        self.out.push(Problem::new("E0133", self.tree.spans[id as usize], text));
    }

    fn all(&mut self, l: &[Id]) {
        l.iter().for_each(|&x| self.expr(x));
    }

    fn expr(&mut self, id: Id) {
        let tree = self.tree;
        if tree.unsafe_blocks.contains(&id) {
            return;
        }
        match &tree.exprs[id as usize].e {
            E::Call(f, args) => {
                self.call(id, *f);
                self.expr(*f);
                self.all(args);
            }
            E::Deref(x) => {
                if matches!(self.low.c.t.kind(tree.exprs[*x as usize].ty), Kind::Ptr(..)) {
                    self.report(id, "dereference of raw pointer");
                }
                self.expr(*x);
            }
            E::Field(x, _) => {
                if self.is_union(tree.exprs[*x as usize].ty) {
                    self.report(id, "access to union field");
                }
                self.expr(*x);
            }
            E::Static(d) => self.static_item(id, *d),
            E::Asm(asm, operands) => {
                if !asm.naked {
                    self.report(id, "use of inline assembly");
                }
                for o in operands {
                    o.input.into_iter().chain(o.output).for_each(|x| self.expr(x));
                }
            }
            // Writing to a field of a union and taking its address are allowed.
            E::Assign(to, from) => {
                self.place(*to);
                self.expr(*from);
            }
            E::Raw(_, x) => match tree.exprs[*x as usize].e {
                E::Static(_) => {}
                // `&raw const *pointer` reads nothing.
                E::Deref(y) => self.expr(y),
                _ => self.place(*x),
            },
            E::Closure(n) => {
                let closure = &self.low.c.closures[*n as usize];
                let (body, pats) = (closure.body, closure.pats.clone());
                pats.into_iter().for_each(|p| self.pattern(p));
                self.expr(body);
            }
            E::Block(stmts, end) => {
                for s in stmts {
                    match s {
                        Stmt::Let(p, init, other) => {
                            init.iter().chain(other).for_each(|&x| self.expr(x));
                            self.pattern(*p);
                        }
                        Stmt::Super(p, init) => {
                            init.iter().for_each(|&x| self.expr(x));
                            self.pattern(*p);
                        }
                        Stmt::Expr(x) => self.expr(*x),
                    }
                }
                end.iter().for_each(|&x| self.expr(x));
            }
            E::Match(of, arms) => {
                self.expr(*of);
                for &(p, guard, x) in arms {
                    self.pattern(p);
                    guard.into_iter().for_each(|g| self.expr(g));
                    self.expr(x);
                }
            }
            E::Let(p, x) => {
                self.expr(*x);
                self.pattern(*p);
            }
            E::For(_, p, of, _, body) => {
                self.expr(*of);
                self.pattern(*p);
                self.expr(*body);
            }
            E::Adt(_, fields, base) => {
                fields.iter().for_each(|f| self.expr(f.1));
                base.iter().for_each(|&x| self.expr(x));
            }
            E::Tuple(l) | E::Array(l) => self.all(l),
            E::CallTrait(_, f, args) => {
                self.expr(*f);
                self.all(args);
            }
            E::Format(f) => self.all(&f.args),
            E::Index(x, y) | E::OverIndex(x, y) | E::Bin(_, x, y) | E::And(x, y) | E::Or(x, y) | E::AssignOp(_, x, y) | E::While(_, x, y) => {
                self.expr(*x);
                self.expr(*y);
            }
            E::If(x, y, z) => {
                self.expr(*x);
                self.expr(*y);
                z.iter().for_each(|&z| self.expr(z));
            }
            E::Await(x)
            | E::Repeat(x)
            | E::OverDeref(x)
            | E::Ref(_, x)
            | E::Neg(x)
            | E::Not(x)
            | E::Cast(x)
            | E::Coerce(x)
            | E::Never(x)
            | E::Ahead(x)
            | E::Loop(_, x)
            | E::Labeled(_, x)
            | E::Try(x, ..) => self.expr(*x),
            E::Break(_, x) | E::Return(x) | E::Panic(x) => x.iter().for_each(|&x| self.expr(x)),
            _ => {}
        }
    }

    /// A place that is written to, or whose address is taken.
    fn place(&mut self, id: Id) {
        match self.tree.exprs[id as usize].e {
            E::Field(x, _) => self.place(x),
            E::Index(x, i) if !matches!(self.low.c.t.kind(self.tree.exprs[x as usize].ty), Kind::Ptr(..)) => {
                self.place(x);
                self.expr(i);
            }
            _ => self.expr(id),
        }
    }

    fn is_union(&self, t: Ty) -> bool {
        matches!(self.low.c.t.kind(t), Kind::Adt(d, _) if self.low.c.r.defs[d as usize].kind == K::Union)
    }

    /// Taking a union apart reads its fields.
    fn pattern(&mut self, p: Pid) {
        let tree = self.tree;
        match &tree.pats[p as usize].p {
            P::Adt(d, fields) => {
                if self.low.c.r.defs[*d as usize].kind == K::Union
                    && fields.iter().any(|f| self.reads(f.1))
                    && let Some(&at) = tree.pat_spans.get(p as usize)
                {
                    self.out.push(Problem::new("E0133", at, "access to union field is unsafe and requires unsafe function or block"));
                }
                fields.iter().for_each(|f| self.pattern(f.1));
            }
            P::Bind(_, _, Some(s)) | P::Deref(s) => self.pattern(*s),
            P::Tuple(l) => l.iter().for_each(|f| self.pattern(f.1)),
            P::Or(l) => l.iter().for_each(|&s| self.pattern(s)),
            P::Slice(a, _, b) => a.iter().chain(b).for_each(|&s| self.pattern(s)),
            _ => {}
        }
    }

    /// Whether a pattern looks at the value at all, unlike `_`.
    fn reads(&self, p: Pid) -> bool {
        match &self.tree.pats[p as usize].p {
            P::Wild => false,
            P::Or(l) => l.iter().any(|&s| self.reads(s)),
            _ => true,
        }
    }

    /// Declared in an `extern` block, and not as `safe`.
    fn is_foreign(&self, d: u32) -> bool {
        self.low.c.r.extern_blocks.iter().any(|b| (b.0..b.1).contains(&d))
    }

    fn static_item(&mut self, id: Id, d: u32) {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let is_mut = ast.list(ast.nodes[def.node as usize].a)[3] != 0;
        if is_mut {
            self.report(id, "use of mutable static");
        } else if self.is_foreign(d) && !self.is_declared_safe(d) {
            self.report(id, "use of extern static");
        }
    }
    /// `safe static` in an `extern` block, which the tree does not keep: the word is in front of the name.
    fn is_declared_safe(&self, d: u32) -> bool {
        let def = self.low.c.r.defs[d as usize];
        let ast = self.low.c.r.ast(def.ast);
        let t = &ast.tokens;
        let name = ast.nodes[def.node as usize].tok as usize;
        let safe = self.low.c.r.s.names.find(b"safe");
        (name.saturating_sub(4)..name).any(|k| t.kind[k] == ftl_syntax::lex::IDENT && Some(t.data[k]) == safe)
    }

    fn call(&mut self, id: Id, f: Id) {
        let Kind::FnDef(d, _) = self.low.c.t.kind(self.tree.exprs[f as usize].ty) else { return };
        if !is_fn(self.low, d) {
            return;
        }
        let def = self.low.c.r.defs[d as usize];
        let words = qualifiers(self.low, d);
        let name = self.low.c.r.s.names.get(def.name);
        let krate = self.low.c.r.defs[self.owner as usize].krate as usize;
        if words & qual::UNSAFE != 0 || self.is_foreign(d) && words & qual::SAFE == 0 {
            // `env::set_var` and others are only unsafe since the edition 2024.
            let newly = def.attrs != 0 && self.low.attribute(d, "rustc_deprecated_safe_2024").is_some();
            if !(newly && self.low.c.r.s.crates[krate].unit.edition < 2024) {
                self.report(id, &format!("call to unsafe function `{name}`"));
            }
        } else if def.attrs != 0 && self.needs_features(d, krate) {
            self.report(id, &format!("call to function `{name}` with `#[target_feature]`"));
        }
    }
    /// Whether a function needs processor features that the caller may not have.
    fn needs_features(&mut self, d: u32, krate: usize) -> bool {
        if self.low.attribute(d, "target_feature").is_none() || self.low.attribute(self.owner, "target_feature").is_some() {
            return false;
        }
        let Some(text) = self.low.attribute_text(d, "target_feature") else { return false };
        let cfg = &self.low.c.r.s.crates[krate].unit.cfg;
        // What is between quotes: the names, with commas.
        let names = text.split('"').skip(1).step_by(2).flat_map(|s| s.split(','));
        !names.into_iter().all(|f| cfg.iter().any(|c| c.0 == "target_feature" && c.1.as_deref() == Some(f.trim())))
    }
}
