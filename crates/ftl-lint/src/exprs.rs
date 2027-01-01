//! Questions about expressions that several rules ask.

use ftl_syntax::Kind as K;
use std::collections::HashMap;

use ftl_syntax::ast::Id as Node;
use ftl_types::tree::{E, Id, Tree};

use crate::{At, Cx, syntax};

/// The expression of each node as it is written, before what the language adds around it.
pub fn written(tree: &Tree) -> HashMap<At, Id> {
    let mut out = HashMap::new();
    for (k, &at) in tree.spans.iter().enumerate() {
        // The function that a method call names is written where the call is.
        if !matches!(tree.exprs[k].e, E::Fn) {
            out.entry(at).or_insert(k as Id);
        }
    }
    out
}

/// Whether two nodes of a tree are written with the same tokens.
pub fn same_text(cx: &Cx, a: u32, x: Node, y: Node) -> bool {
    let s = cx.low.c.r.s;
    let words = |n| syntax::snippet(s, a, n).split_whitespace().collect::<String>();
    words(x) == words(y)
}

/// The places of what is in `const { .. }` blocks: nodes, and trees that macros wrote there.
pub fn constant(tree: &Tree) -> std::collections::HashSet<At> {
    let mut out = std::collections::HashSet::new();
    if !tree.exprs.iter().any(|x| matches!(x.e, E::Ahead(_))) {
        return out;
    }
    let up = crate::parents(tree);
    for k in 0..tree.exprs.len() {
        let mut x = up[k];
        while x != Id::MAX && !matches!(tree.exprs[x as usize].e, E::Ahead(_)) {
            x = up[x as usize];
        }
        if x != Id::MAX {
            out.insert(tree.spans[k]);
            out.insert((tree.spans[k].0, u32::MAX));
        }
    }
    out
}

/// Where an expression starts, with the parentheses around its first part, as clippy shows it.
pub fn start(cx: &Cx, a: u32, x: Node) -> At {
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let (mut first, mut last) = (u32::MAX, 0);
    syntax::walk(ast, x, &mut |x| {
        let tok = ast.nodes[x as usize].tok;
        (first, last) = (first.min(tok), last.max(tok));
        true
    });
    // Brackets that open in it close in it.
    let mut k = first;
    while k <= last {
        if matches!(t.kind[k as usize], b'(' | b'[' | b'{') {
            last = last.max(t.data[k as usize]);
        }
        k += 1;
    }
    while first > 0 && t.kind[first as usize - 1] == b'(' && t.data[first as usize - 1] <= last + 1 {
        // Not the parentheses of a call.
        let before = first.checked_sub(2).map(|k| (t.kind[k as usize], cx.text_or(a, k)));
        // `=>`, `->` and a comparison or a shift, with a space before it, are no generics.
        let arrow = before.is_some_and(|(kind, _)| kind == b'>') && {
            let s = cx.low.c.r.s;
            let end = s.token_at(a, first - 2) as usize;
            ["=>", "->", " >", " >>"].iter().any(|op| s.text[..end + 1].ends_with(op))
        };
        let call = !arrow
            && before.is_some_and(|(kind, word)| {
                matches!(kind, b')' | b']' | b'>' | b'!') && word.is_empty() && kind != b'!'
                    || !word.is_empty() && !matches!(word, "if" | "match" | "return" | "in" | "while" | "break" | "as" | "else")
            });
        if call {
            break;
        }
        last = last.max(t.data[first as usize - 1]);
        first -= 1;
    }
    // An `unsafe` block that it starts with.
    if first > 0 && t.kind[first as usize] == b'{' && cx.text_or(a, first - 1) == "unsafe" {
        first -= 1;
    }
    if first > 1 && t.kind[first as usize - 1] == b'{' && t.data[first as usize - 1] <= last && cx.text_or(a, first - 2) == "unsafe" {
        first -= 2;
    }
    (u32::MAX, cx.low.c.r.s.token_at(a, first))
}

/// The nodes of the current definition, without those of other definitions in it and what a `cfg` takes out.
pub fn own_nodes(cx: &Cx) -> Vec<(u32, Node)> {
    let def = cx.def(cx.d);
    let mut out = vec![];
    // What a derive or a macro wrote is not the user's.
    if cx.derived(def.ast) || cx.from_macro(def.ast) || def.node == 0 && def.kind != K::File {
        return out;
    }
    let a = def.ast;
    let ast = cx.ast(a);
    // A module that is a file of its own is in another tree.
    let mut trees = vec![(a, if def.kind == K::File { ast.root } else { def.node })];
    if def.kind == K::Mod
        && let Some(&file) = cx.low.c.r.s.inside.get(&(a, def.node))
    {
        trees.push((file, cx.ast(file).root));
    }
    let other = |k: K| matches!(k, K::Fn | K::Struct | K::Enum | K::Union | K::Trait | K::Impl | K::Mod | K::Const | K::Static | K::TypeAlias | K::MacroDef);
    for (a, from) in trees {
        let ast = cx.ast(a);
        syntax::walk(ast, from, &mut |x| {
            let kind = ast.nodes[x as usize].kind;
            if kind == K::With && cx.low.c.r.strip(a, x).is_none() {
                return false;
            }
            let own = x == from || !other(kind);
            if own {
                out.push((a, x));
            }
            own
        });
    }
    out
}
