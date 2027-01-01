//! `derivable_impls`: an `impl Default` that gives each field its own default.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::DOC;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static DERIVABLE_IMPLS: Lint = lint("clippy::derivable_impls", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&DERIVABLE_IMPLS], pass: Pass::Body(derivable) }];

/// The value without the blocks around it that do nothing else.
fn peel(tree: &Tree, mut x: Id) -> Id {
    while let E::Block(stmts, Some(end)) = &tree.exprs[x as usize].e
        && stmts.is_empty()
    {
        x = *end;
    }
    x
}

/// Whether an expression is what `Default::default()` of its type gives.
fn is_default(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let x = peel(tree, x);
    let e = &tree.exprs[x as usize];
    match &e.e {
        E::Int(n) => n.get() == 0 && !matches!(cx.kind(e.ty), Kind::Prim(1)),
        E::Str(s) => s.is_empty(),
        E::Tuple(l) => l.clone().iter().all(|&y| is_default(cx, tree, y)),
        E::Array(l) => l.len() <= 32 && l.clone().iter().all(|&y| is_default(cx, tree, y)),
        E::Repeat(v) => {
            let short = matches!(cx.kind(e.ty), Kind::Array(_, n) if matches!(cx.kind(n), Kind::Const(n) if n <= 32));
            short && is_default(cx, tree, *v)
        }
        E::Adt(v, fields, None) => fields.is_empty() && cx.name(*v) == "None" && cx.crate_of(*v) == "core",
        E::Call(f, args) if args.is_empty() => {
            let Some(d) = cx.called(tree, *f) else { return false };
            let name = cx.name(d);
            match cx.method_of(d) {
                Some(crate::MethodOf::Trait("Default", "core")) => name == "default",
                Some(crate::MethodOf::Type(t)) if name == "new" => {
                    cx.adt(t).is_some_and(|(n, c)| matches!(c, "alloc" | "std") && matches!(n, "Vec" | "VecDeque" | "String" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "PathBuf" | "OsString"))
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn derivable(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    let parent = def.parent;
    let block = cx.def(parent);
    if block.kind != K::Impl || cx.name(cx.d) != "default" || cx.from_macro(def.ast) || block.node == 0 {
        return;
    }
    let implementation = cx.low.c.implementation(parent);
    let Some((tr, _)) = implementation.of else { return };
    let Kind::Adt(this, args) = cx.kind(implementation.this) else { return };
    if cx.name(tr) != "Default" || cx.crate_of(tr) != "core" || !cx.low.c.t.get(args).is_empty() {
        return;
    }
    // Documentation on the impl, and anything on the function, would be lost.
    let ast = cx.ast(block.ast);
    let documented = crate::around(cx, block.ast, block.node).into_iter().any(|l| {
        ast.list(l).iter().any(|&a| {
            let tok = ast.nodes[a as usize].tok;
            ast.tokens.kind[tok as usize] == DOC || cx.text_or(block.ast, tok + 1) == "doc"
        })
    });
    // A `const impl` asks for `derive_const`, which is not stable.
    let constant = (1..4).any(|k| block.node != 0 && cx.text_or(block.ast, ast.nodes[block.node as usize].tok.saturating_sub(k)) == "const");
    if constant || documented || !crate::around(cx, def.ast, def.node).is_empty() {
        return;
    }
    let value = peel(tree, tree.root);
    let (a, node) = tree.spans[value as usize];
    if node == 0 || cx.from_macro(a) {
        return;
    }
    let written = cx.ast(a).nodes[node as usize].kind;
    let derivable = match (&tree.exprs[value as usize].e, cx.def(this).kind) {
        (E::Adt(_, fields, None), K::Struct) if matches!(written, K::StructExpr) => fields.clone().iter().all(|f| is_default(cx, tree, f.1)),
        (E::Call(f, values), K::Struct) if written == K::Call => {
            let constructor = cx.called(tree, *f).is_some_and(|d| d == this || cx.def(d).parent == this);
            let values = values.clone();
            constructor && values.iter().all(|&y| is_default(cx, tree, y))
        }
        // A variant without fields, which `#[default]` marks.
        (E::Adt(v, fields, None), K::Enum) => written == K::Path
            && fields.is_empty()
            && cx.ast(cx.def(*v).ast).nodes[cx.def(*v).node as usize].a == 0
            && super::must_use::has_attribute(cx, *v, "non_exhaustive").is_none(),
        _ => false,
    };
    if derivable {
        let tok = syntax::first_token(cx.ast(block.ast), block.node).min(cx.ast(block.ast).nodes[block.node as usize].tok);
        let at = (block.ast, block.node);
        cx.emit_of(parent, &DERIVABLE_IMPLS, at, tok, "this `impl` can be derived", vec![]);
    }
}
