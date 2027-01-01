//! What runs while compiling: the values of constants and statics, and `const fn`.

use ftl_lower::Item;
use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::E;
use ftl_types::ty::*;

use super::Items;

impl Items<'_, '_> {
    /// Whether an item is evaluated by the compiler, at least for some who use it.
    fn is_const(&self, d: u32) -> bool {
        match self.low.c.r.defs[d as usize].kind {
            K::Const | K::Static => true,
            K::Fn => self.parts(d)[5] & qual::CONST != 0,
            _ => false,
        }
    }

    pub(super) fn constants(&mut self, d: u32) {
        if !self.is_const(d) || !self.low.has_body(d) {
            return;
        }
        let tree = self.low.c.tree(d);
        if !tree.problems.is_empty() || tree.spans.len() != tree.exprs.len() {
            return;
        }
        // With `const` traits and closures there is more that may be done, which is not looked into. What
        // `unsafe` code reads may not be there for the interpreter.
        if tree.has_more() || !tree.unsafe_blocks.is_empty() || self.low.c.has_feature(self.krate, "const_trait_impl") {
            return;
        }
        let mut wrong = false;
        for (k, x) in tree.exprs.iter().enumerate() {
            let at = tree.spans[k];
            let written = self.low.c.r.ast(at.0).nodes.get(at.1 as usize).map(|n| n.kind);
            let what = match &x.e {
                E::Call(f, _) if matches!(written, Some(K::Call | K::Method)) => match self.low.c.t.kind(tree.exprs[*f as usize].ty) {
                    Kind::FnDef(of, _) if self.low.c.r.defs[of as usize].kind == K::Fn && !self.is_const(of) => {
                        format!("cannot call non-const function `{}` in constants", self.name(of))
                    }
                    _ => continue,
                },
                // Operators of types that are not built in are methods of traits.
                E::Bin(_, a, b) | E::AssignOp(_, a, b) if [a, b].iter().any(|&&x| matches!(self.low.c.t.kind(tree.exprs[x as usize].ty), Kind::Adt(..))) => {
                    "cannot call non-const operator in constants".into()
                }
                _ => continue,
            };
            wrong = true;
            self.problem("E0015", at, what);
        }
        if !wrong {
            self.value(d, tree.ret);
        }
    }

    fn plain(&self, t: Ty) -> bool {
        match self.low.c.t.kind(t) {
            Kind::Prim(_) | Kind::Never => true,
            Kind::Tuple(l) => self.low.c.t.get(l).iter().all(|&t| self.plain(t)),
            Kind::Ref(_, t) | Kind::Slice(t) | Kind::Array(t, _) => self.plain(t),
            _ => false,
        }
    }

    /// Evaluates a constant or static that stands for one value.
    fn value(&mut self, d: u32, t: Ty) {
        let item = match self.low.c.r.defs[d as usize].kind {
            K::Const => Item::Const(d, EMPTY),
            K::Static => Item::Static(d),
            _ => return,
        };
        // The interpreter is not sure enough with other types than the plain ones.
        if !self.low.c.generics(d).identity.is_empty() || !self.plain(t) {
            return;
        }
        let before: Vec<String> = self.low.problems.keys().cloned().collect();
        // What the interpreter cannot do is not an error of the program.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.low.known_value(item)));
        if done.is_err() {
            return;
        }
        let failed = self.low.problems.keys().find(|p| !before.contains(p) && p.starts_with("a constant: "));
        let Some(why) = failed else { return };
        // Only what a program would do wrong, too.
        if ["divides by zero", "it panics", "it stops"].iter().any(|w| why.contains(w)) {
            self.report("E0080", d, "evaluation of constant value failed");
        }
    }
}
