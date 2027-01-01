//! The attributes of a definition and of what is in it that is no definition of its own.

use ftl_syntax::ast::Id;
use ftl_syntax::lex::{DOC, IDENT};
use ftl_syntax::{Kind as K, ast};

use crate::{At, Cx, around, syntax};

/// One attribute as it is written, with `cfg_attr` not looked into.
#[derive(Clone, Copy)]
pub struct Attr {
    pub ast: u32,
    /// The `[`, or the token of a documentation comment.
    pub open: u32,
    /// The list that it is in.
    pub list: u32,
    /// What it is on, without other attributes; the root of the file for inner ones of a file.
    pub on: Id,
    /// Whether what it is on stays in the program: most lints look at nothing else.
    pub live: bool,
}

impl Attr {
    pub fn is_doc(&self, cx: &Cx) -> bool {
        cx.ast(self.ast).tokens.kind[self.open as usize] == DOC
    }
    /// The first word of its path.
    pub fn name<'a>(&self, cx: &Cx<'_, 'a>) -> &'a str {
        if self.is_doc(cx) { "doc" } else { cx.text_or(self.ast, self.open + 1) }
    }
    pub fn inner(&self, cx: &Cx) -> bool {
        let t = &cx.ast(self.ast).tokens;
        if self.is_doc(cx) { t.data[self.open as usize] == 1 } else { self.open > 0 && t.kind[self.open as usize - 1] == b'!' }
    }
    /// The place of its `#`, or of the comment.
    pub fn start(&self, cx: &Cx) -> At {
        let mut tok = self.open;
        if !self.is_doc(cx) {
            tok -= 1 + u32::from(self.inner(cx));
        }
        (u32::MAX, cx.low.c.r.s.token_at(self.ast, tok))
    }
    /// Where the level of a lint is looked for.
    pub fn at(&self) -> At {
        (self.ast, self.on)
    }
}

/// Whether the node is one that is looked at by itself.
fn is_definition(kind: K) -> bool {
    matches!(kind, K::Fn | K::Struct | K::Union | K::Enum | K::Trait | K::Impl | K::TypeAlias | K::Const | K::Static | K::Mod | K::Variant)
}

pub fn unwrap(a: &ast::Ast, mut x: Id) -> Id {
    while a.nodes[x as usize].kind == K::With {
        x = a.nodes[x as usize].b;
    }
    x
}

fn push(cx: &Cx, out: &mut Vec<Attr>, ast: u32, list: u32, on: Id, live: bool) {
    let a = cx.ast(ast);
    out.extend(a.list(list).iter().map(|&x| Attr { ast, open: a.nodes[x as usize].tok, list, on, live }));
}

/// Those of the current definition. None for what a macro wrote.
pub fn of(cx: &Cx) -> Vec<Attr> {
    let def = cx.def(cx.d);
    let mut out = vec![];
    if cx.from_macro(def.ast) {
        return out;
    }
    let mut roots = vec![];
    let file = |cx: &Cx, out: &mut Vec<Attr>, f: u32| {
        let root = cx.ast(f).root;
        let n = cx.ast(f).nodes[root as usize];
        if n.kind == K::With {
            push(cx, out, f, n.a, unwrap(cx.ast(f), root), true);
        }
    };
    if def.kind == K::File {
        file(cx, &mut out, def.ast);
        roots.push((def.ast, cx.ast(def.ast).root));
    } else if def.node != 0 {
        for list in around(cx, def.ast, def.node) {
            push(cx, &mut out, def.ast, list, def.node, true);
        }
        match cx.low.c.r.s.inside.get(&(def.ast, def.node)) {
            Some(&f) if def.kind == K::Mod && !cx.from_macro(f) => {
                file(cx, &mut out, f);
                roots.push((f, cx.ast(f).root));
            }
            _ => roots.push((def.ast, def.node)),
        }
    }
    for (f, root) in roots {
        let a = cx.ast(f);
        let start = unwrap(a, root);
        let mut removed = vec![];
        syntax::walk(a, start, &mut |x| {
            let n = a.nodes[x as usize];
            if n.kind != K::With {
                return x == start || !is_definition(n.kind);
            }
            let on = unwrap(a, x);
            // What `cfg` removes is no definition, and is only seen from here.
            let live = cx.low.c.r.strip(f, x).is_some() && !removed.contains(&on);
            if !live {
                removed.push(on);
            }
            if live && is_definition(a.nodes[on as usize].kind) || on == start {
                return false;
            }
            push(cx, &mut out, f, n.a, on, live);
            true
        });
    }
    out
}

/// The name tokens of the attributes of the list that hold, those in `cfg_attr` included.
pub fn holding(cx: &Cx, ast: u32, list: u32) -> Vec<u32> {
    let mut out = vec![];
    cx.low.c.r.s.attributes(cx.krate() as usize, cx.ast(ast), list, |at| {
        if cx.ast(ast).tokens.kind[at] == IDENT {
            out.push(at as u32);
        }
    });
    out
}
