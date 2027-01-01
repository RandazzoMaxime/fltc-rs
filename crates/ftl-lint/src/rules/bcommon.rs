//! What the families of the files that start with `b` share: blocks, constants and equal code.

use std::collections::HashMap;

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{IDENT, NUMBER, TEXT};
use ftl_types::tree::{E, Id, Stmt, Tree};

use crate::{Cx, Rule, syntax};

pub static RULES: &[Rule] = &[];

/// The value of a block that has nothing else; with `stmts`, a single statement counts, too.
pub fn peel(tree: &Tree, mut x: Id, stmts: bool) -> Id {
    loop {
        x = match &tree.exprs[x as usize].e {
            E::Never(y) => *y,
            E::Block(s, Some(y)) if s.is_empty() => *y,
            E::Block(s, None) if stmts && s.len() == 1 => match s[0] {
                Stmt::Expr(y) => y,
                _ => return x,
            },
            _ => return x,
        }
    }
}

/// The node that an expression was written as.
pub fn node(cx: &Cx, tree: &Tree, x: Id) -> (u32, ftl_syntax::ast::Node) {
    let (a, n) = tree.spans[x as usize];
    (a, cx.ast(a).nodes[n as usize])
}

/// `true` or `false` as written.
pub fn literal_bool(cx: &Cx, tree: &Tree, x: Id) -> Option<bool> {
    let E::Int(n) = tree.exprs[x as usize].e else { return None };
    (tree.exprs[x as usize].ty == ftl_types::ty::BOOL && node(cx, tree, x).1.kind == K::Literal).then(|| n.get() != 0)
}

/// The first and last token of a node.
pub fn span(cx: &Cx, a: u32, x: u32) -> (usize, usize) {
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let (mut first, mut last) = (u32::MAX, 0);
    syntax::walk(ast, x, &mut |x| {
        let tok = ast.nodes[x as usize].tok;
        (first, last) = (first.min(tok), last.max(tok));
        true
    });
    let mut k = first as usize;
    while k <= last as usize {
        if matches!(t.kind[k], b'(' | b'[' | b'{') {
            last = last.max(t.data[k]);
        }
        k += 1;
    }
    (first as usize, last as usize)
}

/// The text from one token to the start of another.
pub fn between<'a>(cx: &Cx<'_, 'a>, a: u32, from: usize, to: usize) -> &'a str {
    let s = cx.low.c.r.s;
    let t = &cx.ast(a).tokens;
    s.text.get(t.start[from] as usize..t.start[to] as usize).unwrap_or("//")
}

/// Comments and `cfg` say that two parts are not as equal as they look. An attribute in front counts, too.
pub fn commented(cx: &Cx, a: u32, x: u32) -> bool {
    let (first, last) = span(cx, a, x);
    let text = between(cx, a, first, last);
    let cfg = first > 0 && cx.ast(a).tokens.kind[first - 1] == b']';
    cfg || text.contains("//") || text.contains("/*") || text.contains("cfg")
}

/// The tokens of a node, without spaces and comments: what is equal here does the same in the same place.
pub fn tokens<'a>(cx: &Cx<'_, 'a>, a: u32, x: u32) -> Vec<(u8, &'a str)> {
    let s = cx.low.c.r.s;
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let (first, last) = span(cx, a, x);
    let mut out = vec![];
    for k in first..=last {
        let text = match t.kind[k] {
            IDENT => cx.text(a, k as u32),
            NUMBER | TEXT => {
                let end = t.start.get(k + 1).map_or(s.text.len(), |&e| e as usize);
                let all = s.text.get(t.start[k] as usize..end).unwrap_or("").trim_end();
                match t.kind[k] {
                    NUMBER => all.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).next().unwrap_or(""),
                    _ => all,
                }
            }
            _ => "",
        };
        out.push((t.kind[k], text));
    }
    out
}

/// The nodes of a definition with the one that each is directly in.
pub fn upward(cx: &Cx, a: u32, root: u32) -> HashMap<u32, u32> {
    let ast = cx.ast(a);
    let mut up = HashMap::new();
    syntax::walk(ast, root, &mut |x| {
        syntax::children(ast, x, &mut |y| _ = up.insert(y, x));
        true
    });
    up
}

/// Whether `x` is `root` or in it, by `parents` of a tree.
pub fn within(up: &[Id], mut x: Id, root: Id) -> bool {
    while x != Id::MAX {
        if x == root {
            return true;
        }
        x = up[x as usize];
    }
    false
}

/// The nodes of the body of a function, constant or static, without items in it.
pub fn body_nodes(cx: &Cx) -> Option<(u32, Vec<u32>)> {
    let def = cx.def(cx.d);
    let at = match def.kind {
        K::Fn => 4,
        K::Const => 3,
        K::Static => 2,
        _ => return None,
    };
    let body = cx.parts(cx.d)[at];
    if body == 0 || cx.from_macro(def.ast) {
        return None;
    }
    let ast = cx.ast(def.ast);
    let mut out = vec![];
    syntax::walk(ast, body, &mut |x| {
        out.push(x);
        !matches!(ast.nodes[x as usize].kind, K::Fn | K::Struct | K::Enum | K::Impl | K::Mod | K::Trait | K::Const | K::Static)
    });
    Some((def.ast, out))
}

/// Whether a constructor of the library, such as `None` or `Ok`, is what a function type stands for.
pub fn variant_of<'a>(cx: &Cx<'_, 'a>, d: u32) -> Option<(&'a str, &'a str)> {
    let def = cx.def(d);
    if def.kind != K::Variant || !matches!(cx.crate_of(d), "core" | "std") {
        return None;
    }
    Some((cx.name(def.parent), cx.name(d)))
}

/// `None`, `Some(x)`, `Ok(x)` and `Err(x)`: the name of the variant and its values.
pub fn std_variant<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, Vec<Id>)> {
    let (d, args) = match &tree.exprs[x as usize].e {
        E::Adt(d, fields, None) => (*d, fields.iter().map(|f| f.1).collect()),
        E::Call(f, args) => (cx.called(tree, *f)?, args.to_vec()),
        _ => return None,
    };
    let (of, name) = variant_of(cx, d)?;
    matches!(of, "Option" | "Result").then_some((name, args))
}

/// The local that an expression is, or is a field of, through references and auto-deref: the number of
/// the local and the fields from it.
pub fn place(tree: &Tree, mut x: Id) -> Option<(u32, Vec<u32>)> {
    let mut fields = vec![];
    loop {
        x = match tree.exprs[x as usize].e {
            E::Local(l) => return Some((l, fields)),
            E::Field(y, f) => {
                fields.push(f);
                y
            }
            E::Ref(_, y) | E::Deref(y) | E::OverDeref(y) => y,
            _ => return None,
        }
    }
}

/// The place of the `let` whose keyword is the token: the statement, so that its attributes count.
pub fn let_at(cx: &Cx, a: u32, tok: u32) -> (u32, u32) {
    let found = body_nodes(cx).filter(|b| b.0 == a).and_then(|(_, nodes)| {
        let ast = cx.ast(a);
        nodes.into_iter().find(|&x| ast.nodes[x as usize].kind == K::Let && ast.nodes[x as usize].tok == tok)
    });
    found.map_or_else(|| (u32::MAX, cx.low.c.r.s.token_at(a, tok)), |x| (a, x))
}
