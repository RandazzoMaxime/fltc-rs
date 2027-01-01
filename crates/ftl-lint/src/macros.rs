//! The calls of macros that the user wrote, which lints about macros of the library look at.

use std::collections::HashSet;

use ftl_syntax::Kind as K;
use ftl_types::tree::Tree;

use crate::{At, Cx};

pub struct Call {
    /// The `MacroCall` node.
    pub at: At,
    /// The last word of its path.
    pub name: String,
    /// The crate that the macro is from.
    pub of: String,
    /// The tree that it expands to.
    pub tree: u32,
    /// Whether no other call is around it.
    pub outer: bool,
    /// The opening bracket.
    pub open: u32,
}

impl Call {
    pub fn std(&self, name: &str) -> bool {
        self.name == name && matches!(&*self.of, "std" | "core" | "alloc")
    }
}

/// Each call that the user wrote and that made something of the body, once.
pub fn calls(cx: &Cx, tree: &Tree) -> Vec<Call> {
    let s = cx.low.c.r.s;
    let mut seen = HashSet::new();
    let mut placed = HashSet::new();
    let mut out = vec![];
    for &(b, x) in &tree.spans {
        // What the compiler expands in place, such as `panic!()`, leaves no tree behind.
        if !cx.from_macro(b) && cx.ast(b).nodes[x as usize].kind == K::MacroCall && placed.insert((b, x)) {
            out.push(call(cx, (b, x), s.inside.get(&(b, x)).copied().unwrap_or(u32::MAX)));
        }
        let mut b = b;
        while cx.from_macro(b) && seen.insert(b) {
            let Some(&(a, y)) = s.outside.get(&b) else { break };
            let ast = cx.ast(a);
            let node = ast.nodes[y as usize];
            if node.kind == K::Mod {
                break;
            }
            let tok = node.tok as usize;
            // A token that no macro wrote is one of the user.
            if ast.tokens.from.get(tok).copied().unwrap_or(0) == 0 && placed.insert((a, y)) {
                out.push(call(cx, (a, y), b));
            }
            b = a;
        }
    }
    // What is in a `const { .. }` is run before the program.
    let constant = crate::exprs::constant(tree);
    if !constant.is_empty() {
        out.retain(|c| !constant.contains(&c.at) && !constant.contains(&(c.tree, u32::MAX)));
    }
    out
}

fn call(cx: &Cx, at: At, tree: u32) -> Call {
    let s = cx.low.c.r.s;
    let ast = cx.ast(at.0);
    let t = &ast.tokens;
    let node = ast.nodes[at.1 as usize];
    let mut k = node.tok as usize;
    let mut name = "";
    while k < t.kind.len() && !matches!(t.kind[k], b'!') {
        if t.kind[k] == ftl_syntax::lex::IDENT {
            name = cx.text(at.0, k as u32);
        }
        k += 1;
    }
    Call {
        at,
        name: name.to_string(),
        // Without one, it is a macro that the compiler has built in, such as `panic!`.
        of: s.macro_crate(tree).unwrap_or("core").to_string(),
        tree,
        outer: !cx.from_macro(at.0),
        open: k as u32 + 1,
    }
}

/// The arguments of a call, as the first and the token behind the last of each.
pub fn arguments(cx: &Cx, c: &Call) -> Vec<(u32, u32)> {
    let t = &cx.ast(c.at.0).tokens;
    let open = c.open as usize;
    if !matches!(t.kind.get(open), Some(b'(' | b'[' | b'{')) {
        return vec![];
    }
    let end = t.data[open] as usize;
    let (mut out, mut from, mut k) = (vec![], open + 1, open + 1);
    while k < end {
        match t.kind[k] {
            b'(' | b'[' | b'{' => k = t.data[k] as usize,
            b',' => {
                out.push((from as u32, k as u32));
                from = k + 1;
            }
            _ => {}
        }
        k += 1;
    }
    if from < end {
        out.push((from as u32, end as u32));
    }
    out
}
