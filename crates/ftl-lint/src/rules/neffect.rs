//! Statements that do nothing, or less than they look like.

use std::collections::{HashMap, HashSet};

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use super::bcommon::body_nodes;
use crate::{Cx, Group, Lint, Pass, Rule, lint};

static NO_EFFECT: Lint = lint("clippy::no_effect", Group::Complexity);
static OPERATION: Lint = lint("clippy::unnecessary_operation", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&NO_EFFECT, &OPERATION], pass: Pass::Body(statements) }];

struct Body<'t> {
    a: u32,
    tree: &'t Tree,
    /// The outermost expression of each node.
    exprs: HashMap<u32, Id>,
    /// The types of the crate with a destructor.
    drops: HashSet<u32>,
    /// What is in a `const` or `static`: there an index out of bounds stops the build.
    constant: HashSet<u32>,
}

impl Body<'_> {
    fn expr(&self, x: u32) -> Option<&E> {
        let mut k = *self.exprs.get(&x)?;
        while let E::Coerce(y) | E::Never(y) = self.tree.exprs[k as usize].e {
            k = y;
        }
        Some(&self.tree.exprs[k as usize].e)
    }

    fn dropped(&self, cx: &Cx, x: u32) -> bool {
        self.exprs.get(&x).is_some_and(|&k| matches!(cx.kind(self.tree.exprs[k as usize].ty), Kind::Adt(d, _) if self.drops.contains(&d)))
    }

    /// Whether a call makes a struct or a variant: its arguments.
    fn constructs(&self, cx: &Cx, x: u32) -> bool {
        match self.expr(x) {
            Some(E::Adt(..)) => true,
            Some(E::Call(f, _)) => cx.called(self.tree, *f).is_some_and(|d| matches!(cx.def(d).kind, K::Variant | K::Struct)),
            _ => false,
        }
    }

    /// Whether the node is an operator of the language, and no call of a trait.
    fn builtin(&self, x: u32) -> bool {
        !matches!(self.expr(x), None | Some(E::Call(..) | E::CallTrait(..) | E::OverIndex(..) | E::OverDeref(_)))
    }

    /// The parts of an expression that is no more than its parts.
    fn parts(&self, cx: &Cx, x: u32) -> Option<Vec<u32>> {
        let ast = cx.ast(self.a);
        let n = ast.nodes[x as usize];
        if ast.tokens.from(n.tok) != 0 {
            return None;
        }
        let list = |l: u32| if l == 0 { vec![] } else { ast.list(l).to_vec() };
        Some(match n.kind {
            K::Literal | K::Closure => vec![],
            K::TupleExpr | K::ArrayExpr => list(n.a),
            K::Index | K::Mul | K::Div | K::Rem | K::Add | K::Sub | K::Shl | K::Shr | K::BitAnd | K::BitXor | K::BitOr | K::Eq | K::Ne | K::Lt
            | K::Gt | K::Le | K::Ge | K::And | K::LogicOr => {
                // `a.cmp(&b)` of a trait may do anything.
                if !self.builtin(x) {
                    return None;
                }
                vec![n.a, n.b]
            }
            K::Neg | K::Not | K::Deref => {
                // `*&x` leaves no trace in the tree.
                if !self.builtin(x) && !(n.kind == K::Deref && ast.nodes[n.a as usize].kind == K::Ref) {
                    return None;
                }
                vec![n.a]
            }
            K::Repeat | K::Cast => vec![n.a],
            K::Ref | K::RefMut | K::Paren | K::FieldOf => vec![n.a],
            K::Range | K::RangeInclusive => [n.a, n.b].into_iter().filter(|&y| y != 0).collect(),
            K::StructExpr => {
                if self.dropped(cx, x) {
                    return None;
                }
                list(n.b).into_iter().map(|f| ast.nodes[f as usize].a).filter(|&y| y != 0).collect()
            }
            K::Call => {
                if !self.constructs(cx, x) || self.dropped(cx, x) || ast.nodes[n.a as usize].kind != K::Path {
                    return None;
                }
                list(n.b)
            }
            _ => return None,
        })
    }

    fn nothing(&self, cx: &Cx, x: u32) -> bool {
        let ast = cx.ast(self.a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Path => ast.tokens.from(n.tok) == 0 && !self.dropped(cx, x),
            // A plain block of one value.
            K::Block => n.b == 0 && ast.list(n.a).len() == 1 && self.nothing(cx, ast.list(n.a)[0]),
            K::Index | K::Call | K::StructExpr | K::Literal | K::Closure | K::TupleExpr | K::ArrayExpr | K::Repeat | K::Cast | K::Neg | K::Not
            | K::Deref | K::Ref | K::RefMut | K::Paren | K::FieldOf | K::Range | K::RangeInclusive | K::Mul | K::Div | K::Rem | K::Add | K::Sub
            | K::Shl | K::Shr | K::BitAnd | K::BitXor | K::BitOr | K::Eq | K::Ne | K::Lt | K::Gt | K::Le | K::Ge | K::And | K::LogicOr => {
                self.parts(cx, x).is_some_and(|l| l.into_iter().all(|y| self.nothing(cx, y)))
            }
            _ => false,
        }
    }

    /// Whether only parts of the expression are worth doing.
    fn reducible(&self, cx: &Cx, x: u32) -> bool {
        let ast = cx.ast(self.a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Block => n.b == 0 && ast.list(n.a).len() == 1 && !matches!(ast.nodes[ast.list(n.a)[0] as usize].kind, K::Semi | K::Let | K::With),
            K::Paren => self.reducible(cx, n.a),
            K::Literal | K::Closure | K::Path | K::And | K::LogicOr => false,
            // Without the cast, what a generic call makes may not be known.
            K::Cast if !matches!(ast.nodes[n.a as usize].kind, K::Literal | K::Path) => false,
            // A value of type `!` ends the function.
            K::FieldOf if self.exprs.get(&x).is_some_and(|&k| matches!(cx.kind(self.tree.exprs[k as usize].ty), Kind::Never)) => false,
            _ => self.parts(cx, x).is_some(),
        }
    }
}

/// The local types that implement `Drop`.
fn destructors(cx: &mut Cx) -> HashSet<u32> {
    let impls: Vec<u32> = cx.defs().filter(|&d| cx.def(d).kind == K::Impl).collect();
    let mut out = HashSet::new();
    for d in impls {
        let i = cx.low.c.implementation(d);
        if let Some((tr, _)) = i.of
            && cx.name(tr) == "Drop"
            && let Kind::Adt(t, _) = cx.kind(i.this)
        {
            out.insert(t);
        }
    }
    out
}

fn statements(cx: &mut Cx, tree: &Tree) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let mut found = vec![];
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::Block {
            continue;
        }
        for &s in ast.list(n.a) {
            let s_node = ast.nodes[s as usize];
            if s_node.kind == K::Semi && s_node.a != 0 && ast.tokens.from(s_node.tok) == 0 {
                found.push((s, s_node.a));
            }
        }
    }
    if found.is_empty() {
        return;
    }
    let exprs = tree.spans.iter().enumerate().filter(|s| s.1.0 == a).map(|(k, s)| (s.1, k as Id)).collect();
    let mut constant = HashSet::new();
    if matches!(cx.def(cx.d).kind, K::Const | K::Static) {
        constant.extend(found.iter().map(|f| f.0));
    }
    let blocks = body_nodes(cx).map_or(vec![], |b| b.1);
    for x in blocks {
        let n = ast.nodes[x as usize];
        if n.kind == K::Block && n.b != 0 && cx.text_or(a, n.b) == "const" {
            crate::syntax::walk(ast, x, &mut |y| constant.insert(y));
        }
    }
    let body = Body { a, tree, exprs, drops: destructors(cx), constant };
    for (s, x) in found {
        let mut inner = x;
        while ast.nodes[inner as usize].kind == K::Paren {
            inner = ast.nodes[inner as usize].a;
        }
        // `path;` is a lint of rustc.
        if ast.nodes[inner as usize].kind == K::Path || ast.tokens.from(ast.nodes[x as usize].tok) != 0 {
            continue;
        }
        if body.nothing(cx, inner) {
            cx.emit(&NO_EFFECT, (a, s), "statement with no effect", vec![]);
        } else if !(ast.nodes[inner as usize].kind == K::Index && body.constant.contains(&s)) && body.reducible(cx, inner) {
            cx.emit(&OPERATION, (a, s), "unnecessary operation", vec![]);
        }
    }
}
