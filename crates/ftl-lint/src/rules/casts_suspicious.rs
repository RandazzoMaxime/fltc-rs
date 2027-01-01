//! Casts that do something else than they seem to.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static CHAR_AS_U8: Lint = lint("clippy::char_lit_as_u8", Group::Complexity);
static FN_CAST: Lint = lint("clippy::fn_to_numeric_cast", Group::Style);
static FN_TRUNCATES: Lint = lint("clippy::fn_to_numeric_cast_with_truncation", Group::Style);
static CONFUSING: Lint = lint("clippy::confusing_method_to_numeric_cast", Group::Suspicious);
static ZERO_PTR: Lint = lint("clippy::zero_ptr", Group::Style);
static DANGLING: Lint = lint("clippy::manual_dangling_ptr", Group::Style);
static ABS: Lint = lint("clippy::cast_abs_to_unsigned", Group::Suspicious);
static CONSTRUCTOR: Lint = lint("clippy::cast_enum_constructor", Group::Suspicious);
static NAN: Lint = lint("clippy::cast_nan_to_int", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&CHAR_AS_U8, &FN_CAST, &FN_TRUNCATES, &CONFUSING, &ZERO_PTR, &DANGLING, &ABS, &CONSTRUCTOR, &NAN],
    pass: Pass::Body(casts),
}];

struct Cast<'a> {
    /// What is cast.
    inner: Id,
    from: Ty,
    to: Ty,
    at: (u32, u32),
    /// The written type.
    written: &'a str,
    written_node: u32,
}

fn casts(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let E::Cast(inner) = tree.exprs[k as usize].e else { continue };
        if !written(cx, tree, k) || expr::node(cx, tree, k) != K::Cast {
            continue;
        }
        let at = expr::at(tree, k);
        let n = cx.ast(at.0).nodes[at.1 as usize];
        let c = Cast {
            inner: expr::unadjusted(tree, inner),
            from: ty(tree, expr::unadjusted(tree, inner)),
            to: ty(tree, k),
            at,
            written: syntax::snippet(cx.low.c.r.s, at.0, n.b),
            written_node: n.b,
        };
        char_as_u8(cx, tree, &c);
        functions(cx, tree, &c);
        pointers(cx, tree, &c);
        numbers(cx, tree, &c);

    }
}

fn char_as_u8(cx: &mut Cx, tree: &Tree, c: &Cast) {
    let text = expr::snippet(cx, tree, c.inner);
    if c.to == ftl_types::ty::U8 && expr::node(cx, tree, c.inner) == K::Literal && text.starts_with('\'') {
        let mut notes = vec![(NOWHERE, "note: `char` is four bytes wide, but `u8` is a single byte".to_string())];
        if text.is_ascii() {
            notes.push((NOWHERE, format!("help: use a byte literal instead: `b{text}`")));
        }
        cx.emit(&CHAR_AS_U8, c.at, "casting a character literal to `u8` truncates", notes);
    }
}

/// The integer types that a function can be told apart from by its name.
fn constant_of(cx: &mut Cx, tree: &Tree, x: Id) -> Option<(&'static str, String)> {
    let Kind::FnDef(d, args) = cx.kind(ty(tree, x)) else { return None };
    let name = cx.name(d);
    let constant = match name {
        "max" | "maximum" | "max_value" => "MAX",
        "min" | "minimum" | "min_value" => "MIN",
        _ => return None,
    };
    if cx.crate_of(d) != "core" {
        return None;
    }
    let of = match cx.method_of(d)? {
        crate::MethodOf::Type(t) => t,
        crate::MethodOf::Trait("Ord", _) => *cx.low.c.t.get(args).first()?,
        _ => return None,
    };
    expr::prim_name(cx, of).filter(|n| n.starts_with(['i', 'u', 'f'])).map(|n| (constant, n.to_string()))
}

fn functions(cx: &mut Cx, tree: &Tree, c: &Cast) {
    if !matches!(cx.kind(c.from), Kind::FnDef(..) | Kind::FnPtr(..)) {
        return;
    }
    if matches!(cx.kind(c.to), Kind::FnDef(..) | Kind::FnPtr(..)) {
        return;
    }
    let from = expr::snippet(cx, tree, c.inner);
    if let Some((constant, of)) = constant_of(cx, tree, c.inner) {
        let help = format!("help: did you mean to use the associated constant?: `{of}::{constant} as {}`", c.written);
        cx.emit(&CONFUSING, c.at, format!("casting function pointer `{from}` to `{}`", c.written), vec![(NOWHERE, help)]);
        return;
    }
    let Some(bits) = expr::bits(cx, c.to) else { return };
    let to = expr::prim_name(cx, c.to).unwrap_or("?");
    let help = vec![(NOWHERE, format!("help: try: `{from} as usize`"))];
    if bits < 64 {
        cx.emit(&FN_TRUNCATES, c.at, format!("casting function pointer `{from}` to `{to}`, which truncates the value"), help);
    } else if to != "usize" {
        cx.emit(&FN_CAST, c.at, format!("casting function pointer `{from}` to `{to}`"), help);
    }
}

/// The alignment of a type that is known without its layout.
fn align(cx: &Cx, t: Ty) -> u128 {
    expr::bits(cx, t).map_or(1, |b| (b as u128 / 8).max(1))
}

fn pointers(cx: &mut Cx, tree: &Tree, c: &Cast) {
    let Kind::Ptr(mutable, pointee) = cx.kind(c.to) else { return };
    let ast = cx.ast(c.at.0);
    let inner_type = ast.nodes[c.written_node as usize];
    let pointee_text = match inner_type.kind {
        K::PtrConst | K::PtrMut => syntax::snippet(cx.low.c.r.s, c.at.0, inner_type.a),
        _ => return,
    };
    let generic = if pointee_text == "_" { "()".to_string() } else { format!("::<{pointee_text}>()") };
    let literal = |cx: &mut Cx, x: Id| match tree.exprs[x as usize].e {
        E::Int(n) if expr::node(cx, tree, x) == K::Literal => Some(n.get()),
        _ => None,
    };
    if literal(cx, c.inner) == Some(0) {
        if expr::in_const(cx) && !cx.msrv_is(1, 24) {
            return;
        }
        let (text, name) = if mutable { ("`0 as *mut _` detected", "null_mut") } else { ("`0 as *const _` detected", "null") };
        cx.emit(&ZERO_PTR, c.at, text, vec![(NOWHERE, format!("help: try: `std::ptr::{name}{generic}`"))]);
        return;
    }
    if !cx.low.c.is_sized(pointee) || matches!(cx.kind(pointee), Kind::Param(..) | Kind::Foreign(_)) {
        return;
    }
    // The value, or that of the `let` that binds it.
    let mut source = c.inner;
    if let E::Local(local) = tree.exprs[source as usize].e {
        let value = tree.exprs.iter().find_map(|x| {
            let E::Block(ref stmts, _) = x.e else { return None };
            stmts.iter().find_map(|s| match s {
                ftl_types::tree::Stmt::Let(p, v, _) if matches!(tree.pats[*p as usize].p, ftl_types::tree::P::Bind(l, ..) if l == local) => *v,
                _ => None,
            })
        });
        source = value.unwrap_or(source);
    }
    let aligned = match tree.exprs[source as usize].e {
        E::Int(n) if expr::node(cx, tree, source) == K::Literal => n.get() != 0 && n.get() <= align(cx, pointee),
        E::Call(f, _) => cx.called(tree, f).is_some_and(|d| {
            cx.name(d) == "align_of" && cx.crate_of(d) == "core" && matches!(cx.kind(ty(tree, f)), Kind::FnDef(_, l) if cx.low.c.t.get(l) == [pointee])
        }),
        _ => false,
    };
    if aligned {
        let name = if mutable { "dangling_mut" } else { "dangling" };
        cx.emit(&DANGLING, c.at, "manual creation of a dangling pointer", vec![(NOWHERE, format!("help: use: `std::ptr::{name}{generic}`"))]);
    }
}

fn is_nan(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    match tree.exprs[x as usize].e {
        E::Const(d, _) => cx.name(d) == "NAN" && cx.crate_of(d) == "core",
        E::Bin(K::Div, a, b) => {
            matches!((expr::constant(cx, tree, a), expr::constant(cx, tree, b)), (Some(expr::Value::Float(a)), Some(expr::Value::Float(b))) if a == 0.0 && b == 0.0)
        }
        _ => false,
    }
}

fn numbers(cx: &mut Cx, tree: &Tree, c: &Cast) {
    let to = expr::prim_name(cx, c.to).unwrap_or("");
    if expr::is_float(cx, c.from) && expr::is_integer(cx, c.to) && is_nan(cx, tree, c.inner) {
        cx.emit(&NAN, c.at, format!("casting a known NaN to {to}"), vec![(NOWHERE, "note: this always evaluates to 0".into())]);
    }
    if matches!(cx.kind(c.from), Kind::FnDef(..))
        && let E::Fn = tree.exprs[c.inner as usize].e
        && let Kind::FnDef(d, _) = cx.kind(c.from)
        && cx.def(d).kind == K::Variant
        && expr::is_integer(cx, c.to)
    {
        cx.emit(&CONSTRUCTOR, c.at, "cast of an enum tuple constructor to an integer", vec![]);
    }
    // `x.abs() as u32`
    if expr::is_signed(cx, c.from)
        && to.starts_with('u')
        && let E::Call(f, ref args) = tree.exprs[c.inner as usize].e
        && args.len() == 1
        && expr::node(cx, tree, c.inner) == K::Method
        && cx.called(tree, f).is_some_and(|d| cx.name(d) == "abs" && cx.crate_of(d) == "core")
        && cx.msrv_is(1, 51)
    {
        let at = if expr::bits(cx, c.from) == expr::bits(cx, c.to) { c.at } else { expr::at(tree, c.inner) };
        let from = expr::prim_name(cx, c.from).unwrap_or("?");
        let help = format!("help: replace with: `{}.unsigned_abs()`", expr::snippet(cx, tree, args[0]));
        cx.emit(&ABS, at, format!("casting the result of `{from}::abs()` to {to}"), vec![(NOWHERE, help)]);
    }
}
