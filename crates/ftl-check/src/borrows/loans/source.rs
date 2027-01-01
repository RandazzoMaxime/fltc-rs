//! What the graph does not say about `let`: its written type, and which temporaries live as long as its variables.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ftl_lower::Low;
use ftl_syntax::Kind as K;
use ftl_syntax::ast::Ast;
use ftl_syntax::lex::{IDENT, kw};

use crate::At;

#[derive(Default)]
pub struct Lets {
    /// For the pattern of each `let`, the node of the type that is written there, or 0.
    pub types: HashMap<u32, u32>,
    /// The `&` whose temporary lives as long as the variable: `let x = S { a: &temporary() };`.
    pub extended: HashSet<u32>,
}

/// What the file of `a` says.
pub fn lets(low: &Low, a: u32) -> Rc<Lets> {
    thread_local! {
        static SEEN: RefCell<HashMap<u32, Rc<Lets>>> = Default::default();
    }
    let ast = low.c.r.ast(a);
    SEEN.with_borrow_mut(|seen| {
        seen.entry(a)
            .or_insert_with(|| {
                let mut out = Lets::default();
                for n in ast.nodes.iter().filter(|n| n.kind == K::Let) {
                    let l = ast.list(n.a);
                    out.types.insert(l[0], l[1]);
                    extend(ast, l[2], &mut out.extended, 0);
                    // `let Foo { ref a, .. } = *temporary();`
                    let t = &ast.tokens;
                    let (from, to) = (ast.nodes[l[0] as usize].tok as usize, ast.nodes[l[2] as usize].tok as usize);
                    if l[2] != 0 && (from.saturating_sub(4)..to).any(|k| t.kind[k] == IDENT && t.data[k] == kw::ref_) {
                        place(ast, l[2], &mut out.extended);
                    }
                }
                // What `match` looks at keeps its temporaries until the end of the `match`.
                for n in ast.nodes.iter().filter(|n| n.kind == K::Match) {
                    place(ast, n.a, &mut out.extended);
                }
                Rc::new(out)
            })
            .clone()
    })
}

/// The expression that names a place, and what that is made from.
fn place(ast: &Ast, mut x: u32, out: &mut HashSet<u32>) {
    for _ in 0..8 {
        out.insert(x);
        let at = ast.nodes[x as usize];
        if !matches!(at.kind, K::Deref | K::Method | K::FieldOf | K::Index | K::Paren | K::Ref | K::Try) {
            return;
        }
        x = at.a;
    }
}

fn extend(ast: &Ast, x: u32, out: &mut HashSet<u32>, depth: u32) {
    if x == 0 || depth > 8 {
        return;
    }
    let n = ast.nodes[x as usize];
    let mut go = |y: u32| extend(ast, y, out, depth + 1);
    match n.kind {
        K::Ref | K::RefMut => {
            go(n.a);
            out.insert(x);
        }
        K::Paren | K::Cast => go(n.a),
        K::With => go(n.b),
        K::TupleExpr | K::ArrayExpr => ast.list(n.a).iter().for_each(|&y| go(y)),
        K::StructExpr => ast.list(n.b).iter().for_each(|&y| {
            if ast.nodes[y as usize].kind == K::FieldInit {
                go(ast.nodes[y as usize].a);
            }
        }),
        K::Block => go(ast.list(n.a).last().copied().unwrap_or(0)),
        _ => {}
    }
}

/// Whether the borrow written at `at` is one of those.
pub fn is_extended(low: &Low, (a, x): At) -> bool {
    lets(low, a).extended.contains(&x)
}
