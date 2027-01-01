//! Loops over the places of something.

use ftl_syntax::ast::Id;
use ftl_syntax::{Ast, Kind as K};
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static NEEDLESS_RANGE_LOOP: Lint = lint("clippy::needless_range_loop", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&NEEDLESS_RANGE_LOOP], pass: Pass::Body(range_loop) }];

/// What a `for` over `a..b` does with its variable.
#[derive(Default)]
struct Uses {
    /// The indexed expressions, as text, with their root, the tree, and their first place in it.
    indexed: Vec<(String, u32, Id, Id, u32)>,
    /// The single names that are used outside of those.
    named: Vec<u32>,
    elsewhere: bool,
    other: bool,
}

fn single(ast: &Ast, x: Id) -> Option<u32> {
    let n = ast.nodes[x as usize];
    let segments = (n.kind == K::Path && n.b == 0).then(|| ast.list(n.a))?;
    match segments {
        &[s] => Some(ast.tokens.data[ast.nodes[s as usize].tok as usize]),
        _ => None,
    }
}

fn mentions(ast: &Ast, x: Id, name: u32) -> bool {
    let mut found = false;
    syntax::walk(ast, x, &mut |y| {
        found |= single(ast, y) == Some(name);
        !found
    });
    found
}

/// Whether a pattern in `x` binds one of the names anew.
fn binds(ast: &Ast, x: Id, names: [u32; 2]) -> bool {
    let mut found = false;
    syntax::walk(ast, x, &mut |y| {
        let n = ast.nodes[y as usize];
        found |= n.kind == K::Bind && names.contains(&ast.tokens.data[n.tok as usize]);
        !found
    });
    found
}

fn look(cx: &Cx, a: u32, x: Id, var: u32, u: &mut Uses) {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    if n.kind == K::Index && mentions(ast, n.b, var) {
        // Through `v[i]` and `v.field` to the name.
        let mut base = n.a;
        while ast.nodes[base as usize].kind == K::Index && mentions(ast, ast.nodes[base as usize].b, var) {
            u.elsewhere = true;
            base = ast.nodes[base as usize].a;
        }
        let mut root = base;
        while matches!(ast.nodes[root as usize].kind, K::Index | K::FieldOf) {
            root = ast.nodes[root as usize].a;
        }
        if let Some(name) = single(ast, root) {
            if single(ast, n.b) == Some(var) {
                u.indexed.push((syntax::snippet(cx.low.c.r.s, a, base).to_string(), name, base, x, a));
                return;
            }
            u.other = true;
        } else if matches!(ast.nodes[root as usize].kind, K::ArrayExpr | K::Repeat) {
            u.other = true;
        }
    }
    if let Some(name) = single(ast, x) {
        if name == var {
            u.elsewhere = true;
        } else {
            u.named.push(name);
        }
        return;
    }
    // Inline arguments of a format string name variables, too.
    syntax::children(ast, x, &mut |y| look(cx, a, y, var, u));
    if n.kind == K::MacroCall
        && let Some(&inside) = cx.low.c.r.s.inside.get(&(a, x))
    {
        look(cx, inside, cx.ast(inside).root, var, u);
    }
}

fn range_loop(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        if !matches!(x.e, E::For(..)) {
            continue;
        }
        let (a, node) = tree.spans[k];
        let ast = cx.ast(a);
        let n = ast.nodes[node as usize];
        if n.kind != K::For || cx.from_macro(a) {
            continue;
        }
        let parts = ast.list(n.a);
        let (pat, mut range, block) = (parts[0], parts[1], parts[2]);
        while ast.nodes[range as usize].kind == K::Paren {
            range = ast.nodes[range as usize].a;
        }
        let r = ast.nodes[range as usize];
        if !matches!(r.kind, K::Range | K::RangeInclusive) || r.a == 0 {
            continue;
        }
        let p = ast.nodes[pat as usize];
        let var = match p.kind {
            K::Path => single(ast, pat),
            K::Bind if p.a == 0 => Some(ast.tokens.data[p.tok as usize]),
            _ => None,
        };
        let Some(var) = var else { continue };
        let mut u = Uses::default();
        look(cx, a, block, var, &mut u);
        let Some((text, root, base, first, inside)) = u.indexed.first().cloned() else { continue };
        if u.other || u.indexed.iter().any(|i| i.0 != text) || u.named.contains(&root) || binds(ast, block, [var, root]) {
            continue;
        }
        // A range that is reckoned from what is indexed stays as it is; up to its length is what `iter` does.
        let end_is_length = r.b != 0 && syntax::snippet(cx.low.c.r.s, a, r.b).trim_end_matches("()") == format!("{text}.len");
        if mentions(ast, r.a, root) || r.b != 0 && mentions(ast, r.b, root) && !end_is_length {
            continue;
        }
        // It has to be something with `iter`. A field may share its place with what is dereferenced to get it.
        let has_iter = |k: usize| {
            let ty = cx.peel(tree.exprs[k].ty);
            matches!(cx.kind(ty), Kind::Array(..) | Kind::Slice(_)) || matches!(cx.adt(ty), Some(("Vec" | "VecDeque", "alloc")))
        };
        if !tree.spans.iter().enumerate().any(|(k, &s)| s == (inside, base) && has_iter(k)) {
            continue;
        }
        let only = if u.elsewhere { "" } else { "only " };
        let name = cx.low.c.r.s.names.get(var);
        let message = format!("the loop variable `{name}` is {only}used to index `{text}`");
        cx.emit(&NEEDLESS_RANGE_LOOP, (a, r.a), message, vec![((inside, first), "note: for this index operation".into())]);
    }
}

