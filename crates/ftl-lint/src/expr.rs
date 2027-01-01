//! Questions about typed expressions that several rules ask.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id as Node;
use ftl_syntax::parse::qual;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::{Cx, MethodOf, syntax};

/// The expressions that are directly in `x`; a closure is followed into.
pub fn each_child(cx: &Cx, tree: &Tree, x: Id, f: &mut dyn FnMut(Id)) {
    let mut one = |y: Id| f(y);
    match &tree.exprs[x as usize].e {
        E::Adt(_, fields, base) => {
            fields.iter().for_each(|x| one(x.1));
            base.iter().for_each(|&y| one(y));
        }
        E::Tuple(l) | E::Array(l) => l.iter().for_each(|&y| one(y)),
        E::Call(g, args) | E::CallTrait(_, g, args) => std::iter::once(g).chain(args.iter()).for_each(|&y| one(y)),
        E::Block(stmts, end) => {
            for s in stmts {
                match s {
                    Stmt::Let(p, v, other) => {
                        pattern_values(tree, *p, &mut one);
                        v.iter().chain(other).for_each(|&y| one(y));
                    }
                    Stmt::Super(_, v) => v.iter().for_each(|&y| one(y)),
                    Stmt::Expr(y) => one(*y),
                }
            }
            end.iter().for_each(|&y| one(y));
        }
        E::Match(y, arms) => {
            one(*y);
            for a in arms {
                pattern_values(tree, a.0, &mut one);
                a.1.iter().chain([&a.2]).for_each(|&y| one(y));
            }
        }
        E::Index(a, b) | E::OverIndex(a, b) | E::Bin(_, a, b) | E::And(a, b) | E::Or(a, b) | E::Assign(a, b) | E::AssignOp(_, a, b) | E::While(_, a, b) => {
            one(*a);
            one(*b);
        }
        E::If(a, b, c) => {
            one(*a);
            one(*b);
            c.iter().for_each(|&y| one(y));
        }
        E::For(_, _, a, _, b) => {
            one(*a);
            one(*b);
        }
        E::Await(y)
        | E::Repeat(y)
        | E::Field(y, _)
        | E::Deref(y)
        | E::OverDeref(y)
        | E::Ref(_, y)
        | E::Raw(_, y)
        | E::Neg(y)
        | E::Not(y)
        | E::Let(_, y)
        | E::Cast(y)
        | E::Coerce(y)
        | E::Never(y)
        | E::Ahead(y)
        | E::Loop(_, y)
        | E::Labeled(_, y)
        | E::Try(y, ..) => one(*y),
        E::Break(_, y) | E::Return(y) | E::Panic(y) => y.iter().for_each(|&y| one(y)),
        E::Closure(n) => one(cx.low.c.closures[*n as usize].body),
        E::Format(x) => x.args.iter().for_each(|&y| one(y)),
        E::Asm(_, ops) => ops.iter().flat_map(|o| o.input.iter().chain(o.output.iter())).for_each(|&y| one(y)),
        _ => {}
    }
}

fn pattern_values(tree: &Tree, p: Pid, f: &mut dyn FnMut(Id)) {
    match &tree.pats[p as usize].p {
        P::Value(x) => f(*x),
        P::Range(a, b, _) => a.iter().chain(b).for_each(|&x| f(x)),
        P::Bind(_, _, Some(q)) | P::Deref(q) => pattern_values(tree, *q, f),
        P::Adt(_, l) | P::Tuple(l) => l.iter().for_each(|x| pattern_values(tree, x.1, f)),
        P::Or(l) => l.iter().for_each(|&q| pattern_values(tree, q, f)),
        P::Slice(a, m, b) => a.iter().chain(m).chain(b).for_each(|&q| pattern_values(tree, q, f)),
        _ => {}
    }
}

/// The expressions that are in the body, outer ones first, and what each is directly in. What the checker made
/// and left aside is not among them.
pub struct Walk {
    pub order: Vec<Id>,
    pub up: Vec<Id>,
}

impl Walk {
    pub fn parent(&self, x: Id) -> Option<Id> {
        Some(self.up[x as usize]).filter(|&p| p != Id::MAX)
    }
}

pub fn walk(cx: &Cx, tree: &Tree) -> Walk {
    let mut out = Walk { order: vec![], up: vec![Id::MAX; tree.exprs.len()] };
    let mut left = vec![tree.root];
    while let Some(x) = left.pop() {
        out.order.push(x);
        let at = left.len();
        each_child(cx, tree, x, &mut |y| left.push(y));
        for &y in &left[at..] {
            out.up[y as usize] = x;
        }
        left[at..].reverse();
    }
    out
}

/// An expression and all that is in it, outer ones first.
pub fn subtree(cx: &Cx, tree: &Tree, x: Id) -> Vec<Id> {
    let mut out = vec![];
    let mut left = vec![x];
    while let Some(x) = left.pop() {
        out.push(x);
        let at = left.len();
        each_child(cx, tree, x, &mut |y| left.push(y));
        left[at..].reverse();
    }
    out
}

/// Whether a local is read or written in an expression.
pub fn uses(cx: &Cx, tree: &Tree, x: Id, local: u32) -> bool {
    subtree(cx, tree, x).into_iter().any(|y| matches!(tree.exprs[y as usize].e, E::Local(l) if l == local))
}

/// What a `for` goes over, without the call of `into_iter` around it.
pub fn for_over(cx: &Cx, tree: &Tree, it: Id) -> Id {
    if let E::Call(f, ref args) = tree.exprs[it as usize].e
        && args.len() == 1
        && cx.called(tree, f).is_some_and(|d| d == cx.low.c.lang.into_iter)
        && tree.spans[f as usize] == tree.spans[it as usize]
    {
        return args[0];
    }
    it
}

/// Without the references that matching goes through by itself.
pub fn without_deref(tree: &Tree, mut p: Pid) -> Pid {
    while let P::Deref(q) = tree.pats[p as usize].p {
        p = q;
    }
    p
}

/// A pattern that nothing fails to match.
pub fn irrefutable(cx: &mut Cx, tree: &Tree, p: Pid) -> bool {
    match &tree.pats[p as usize].p {
        P::Wild => true,
        P::Bind(_, _, sub) => sub.is_none_or(|q| irrefutable(cx, tree, q)),
        P::Tuple(l) => l.iter().all(|x| irrefutable(cx, tree, x.1)),
        P::Deref(q) => irrefutable(cx, tree, *q),
        P::Adt(d, l) => cx.def(*d).kind == K::Struct && l.iter().all(|x| irrefutable(cx, tree, x.1)),
        _ => false,
    }
}

/// The tree and node of an expression.
pub fn at(tree: &Tree, x: Id) -> (u32, u32) {
    tree.spans[x as usize]
}

/// The kind of the node of an expression.
pub fn node(cx: &Cx, tree: &Tree, x: Id) -> K {
    let (a, n) = tree.spans[x as usize];
    cx.ast(a).nodes[n as usize].kind
}

/// Written in the source, and not by a macro.
pub fn written(cx: &Cx, tree: &Tree, x: Id) -> bool {
    !cx.from_macro(tree.spans[x as usize].0)
}

pub fn snippet<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> &'a str {
    let (a, n) = tree.spans[x as usize];
    syntax::snippet(cx.low.c.r.s, a, n)
}

pub fn ty(tree: &Tree, x: Id) -> Ty {
    tree.exprs[x as usize].ty
}

/// What the checker added around an expression without it being written: references, dereferences and coercions.
pub fn unadjusted(tree: &Tree, mut x: Id) -> Id {
    loop {
        let y = match tree.exprs[x as usize].e {
            E::Coerce(y) | E::Deref(y) | E::OverDeref(y) | E::Ref(_, y) | E::Never(y) => y,
            _ => return x,
        };
        if tree.spans[x as usize] != tree.spans[y as usize] {
            return x;
        }
        x = y;
    }
}

/// Without blocks that only wrap an expression, and without what was added around it.
pub fn peel_blocks(tree: &Tree, mut x: Id) -> Id {
    loop {
        x = unadjusted(tree, x);
        match tree.exprs[x as usize].e {
            E::Block(ref stmts, Some(y)) if stmts.is_empty() => x = y,
            // A reference that becomes a pointer.
            E::Raw(_, y) if tree.spans[x as usize] == tree.spans[y as usize] => match tree.exprs[y as usize].e {
                E::Deref(z) => x = z,
                _ => return x,
            },
            _ => return x,
        }
    }
}

/// A binary operator as written, whether it is built in or a method of a trait: operator and operands.
pub fn binary(cx: &Cx, tree: &Tree, x: Id) -> Option<(K, Id, Id)> {
    let kind = node(cx, tree, x);
    if !matches!(
        kind,
        K::Mul
            | K::Div
            | K::Rem
            | K::Add
            | K::Sub
            | K::Shl
            | K::Shr
            | K::BitAnd
            | K::BitXor
            | K::BitOr
            | K::Eq
            | K::Ne
            | K::Lt
            | K::Gt
            | K::Le
            | K::Ge
            | K::And
            | K::LogicOr
    ) {
        return None;
    }
    match &tree.exprs[x as usize].e {
        E::Bin(k, a, b) => Some((*k, unadjusted(tree, *a), unadjusted(tree, *b))),
        E::And(a, b) => Some((K::And, *a, *b)),
        E::Or(a, b) => Some((K::LogicOr, *a, *b)),
        // A comparison of a trait takes references that are not written.
        E::Call(_, args) if args.len() == 2 => {
            let compares = matches!(kind, K::Eq | K::Ne | K::Lt | K::Gt | K::Le | K::Ge);
            let of = |x: Id| match tree.exprs[x as usize].e {
                E::Ref(false, y) if compares => unadjusted(tree, y),
                _ => unadjusted(tree, x),
            };
            Some((kind, of(args[0]), of(args[1])))
        }
        _ => None,
    }
}

/// `a op= b` as written: operator and operands.
pub fn assign_op(cx: &Cx, tree: &Tree, x: Id) -> Option<(K, Id, Id)> {
    if node(cx, tree, x) != K::AssignOp {
        return None;
    }
    match &tree.exprs[x as usize].e {
        E::AssignOp(k, a, b) => Some((*k, unadjusted(tree, *a), unadjusted(tree, *b))),
        E::Call(f, args) if args.len() == 2 => {
            let d = cx.called(tree, *f)?;
            let name = cx.name(d);
            let k = match name {
                "add_assign" => K::Add,
                "sub_assign" => K::Sub,
                "mul_assign" => K::Mul,
                "div_assign" => K::Div,
                "rem_assign" => K::Rem,
                "shl_assign" => K::Shl,
                "shr_assign" => K::Shr,
                "bitand_assign" => K::BitAnd,
                "bitor_assign" => K::BitOr,
                "bitxor_assign" => K::BitXor,
                _ => return None,
            };
            let left = match tree.exprs[args[0] as usize].e {
                E::Ref(true, y) => y,
                _ => args[0],
            };
            Some((k, unadjusted(tree, left), unadjusted(tree, args[1])))
        }
        _ => None,
    }
}

/// The symbol of an operator.
pub fn symbol(k: K) -> &'static str {
    match k {
        K::Mul => "*",
        K::Div => "/",
        K::Rem => "%",
        K::Add => "+",
        K::Sub => "-",
        K::Shl => "<<",
        K::Shr => ">>",
        K::BitAnd => "&",
        K::BitXor => "^",
        K::BitOr => "|",
        K::Eq => "==",
        K::Ne => "!=",
        K::Lt => "<",
        K::Gt => ">",
        K::Le => "<=",
        K::Ge => ">=",
        K::And => "&&",
        K::LogicOr => "||",
        _ => "?",
    }
}

pub fn prim_name(cx: &Cx, t: Ty) -> Option<&'static str> {
    match cx.kind(t) {
        Kind::Prim(p) => Some(ftl_resolve::PRIMITIVES[p as usize]),
        _ => None,
    }
}

pub fn is_integer(cx: &Cx, t: Ty) -> bool {
    matches!(cx.kind(t), Kind::Prim(p) if ftl_types::ty::is_int(p))
}

pub fn is_float(cx: &Cx, t: Ty) -> bool {
    matches!(cx.kind(t), Kind::Prim(p) if ftl_types::ty::is_float(p))
}

pub fn is_signed(cx: &Cx, t: Ty) -> bool {
    prim_name(cx, t).is_some_and(|n| n.starts_with('i'))
}

/// The number of bits of an integer type; pointers are taken to be 64 bits wide.
pub fn bits(cx: &Cx, t: Ty) -> Option<u32> {
    let name = prim_name(cx, t)?;
    if name.ends_with("size") {
        return Some(64);
    }
    name.get(1..)?.parse().ok()
}

/// The value of an integer expression that is known when the program is built. A constant is followed if it
/// is of the current crate, as clippy does.
pub fn int(cx: &mut Cx, tree: &Tree, x: Id) -> Option<i128> {
    value(cx, tree, x, 0, true)
}

/// The same without looking into constants.
pub fn written_int(cx: &mut Cx, tree: &Tree, x: Id) -> Option<i128> {
    value(cx, tree, x, 0, false)
}

fn value(cx: &mut Cx, tree: &Tree, x: Id, depth: u32, follow: bool) -> Option<i128> {
    if depth > 8 {
        return None;
    }
    let t = ty(tree, x);
    match tree.exprs[x as usize].e {
        E::Int(n) if is_integer(cx, t) => i128::try_from(n.get()).ok().map(|v| wrap(cx, t, v)),
        E::Neg(y) => value(cx, tree, y, depth + 1, follow)?.checked_neg(),
        E::Not(y) if is_integer(cx, t) => value(cx, tree, y, depth + 1, follow).map(|v| wrap(cx, t, !v)),
        E::Cast(y) if is_integer(cx, t) => value(cx, tree, y, depth + 1, follow).map(|v| wrap(cx, t, v)),
        E::Coerce(y) | E::Never(y) | E::Ahead(y) => value(cx, tree, y, depth + 1, follow),
        E::Block(ref stmts, Some(y)) if stmts.is_empty() => value(cx, tree, y, depth + 1, follow),
        E::Bin(op, a, b) => {
            if !is_integer(cx, t) {
                return None;
            }
            let (a, b) = (value(cx, tree, a, depth + 1, follow)?, value(cx, tree, b, depth + 1, follow)?);
            let v = match op {
                K::Add => a.checked_add(b),
                K::Sub => a.checked_sub(b),
                K::Mul => a.checked_mul(b),
                K::Div => a.checked_div(b),
                K::Rem => a.checked_rem(b),
                K::Shl => a.checked_shl(u32::try_from(b).ok()?),
                K::Shr => a.checked_shr(u32::try_from(b).ok()?),
                K::BitAnd => Some(a & b),
                K::BitOr => Some(a | b),
                K::BitXor => Some(a ^ b),
                _ => None,
            }?;
            Some(wrap(cx, t, v))
        }
        // `u32::MAX` and the like, which the library says how to compute.
        E::Const(d, _) if follow && is_integer(cx, t) && cx.crate_of(d) == "core" && matches!(cx.name(d), "MAX" | "MIN") => {
            let n = bits(cx, t)?;
            let max = cx.name(d) == "MAX";
            match (is_signed(cx, t), n) {
                (true, 128) => Some(if max { i128::MAX } else { i128::MIN }),
                (true, _) => Some(if max { (1i128 << (n - 1)) - 1 } else { -(1i128 << (n - 1)) }),
                (false, 0..127) => Some(if max { (1i128 << n) - 1 } else { 0 }),
                _ => (!max).then_some(0),
            }
        }
        E::Const(d, _) if follow && cx.def(d).krate == cx.krate() && cx.def(d).kind == K::Const => {
            let inner = cx.low.c.tree(d);
            if !inner.problems.is_empty() || inner.spans.len() != inner.exprs.len() {
                return None;
            }
            value(cx, &inner, inner.root, depth + 1, follow)
        }
        _ => None,
    }
}

/// The value as the type holds it.
pub fn wrap(cx: &Cx, t: Ty, v: i128) -> i128 {
    match bits(cx, t) {
        Some(n) if n < 128 => {
            let v = v as u128 & ((1u128 << n) - 1);
            if is_signed(cx, t) && v >> (n - 1) != 0 { v as i128 - (1i128 << n) } else { v as i128 }
        }
        _ => v,
    }
}

/// A number, `char` or `bool` that is known when the program is built.
#[derive(Clone, Copy, PartialEq)]
pub enum Value {
    Int(i128),
    Float(f64),
}

impl Value {
    pub fn compared(self, other: Value) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Value::Int(a), Value::Int(b)) => Some(a.cmp(&b)),
            (Value::Float(a), Value::Float(b)) => a.partial_cmp(&b),
            _ => None,
        }
    }
}

pub fn constant(cx: &mut Cx, tree: &Tree, x: Id) -> Option<Value> {
    let t = ty(tree, x);
    match tree.exprs[x as usize].e {
        E::Float(ref digits) => {
            let text: String = digits.chars().filter(|&c| c != '_').collect();
            text.trim_end_matches("f32").trim_end_matches("f64").parse().ok().map(Value::Float)
        }
        E::Int(n) if t == ftl_types::ty::BOOL || t == ftl_types::ty::CHAR => Some(Value::Int(n.get() as i128)),
        E::Neg(y) if is_float(cx, t) => match constant(cx, tree, y)? {
            Value::Float(v) => Some(Value::Float(-v)),
            v => Some(v),
        },
        _ => int(cx, tree, x).map(Value::Int),
    }
}

/// The local that a place is in: `x`, `x.a`, `x[i]`, `*x`.
pub fn root_local(tree: &Tree, mut x: Id) -> Option<u32> {
    loop {
        x = match tree.exprs[x as usize].e {
            E::Local(l) => return Some(l),
            E::Field(y, _) | E::Deref(y) | E::OverDeref(y) | E::Index(y, _) | E::OverIndex(y, _) | E::Coerce(y) => y,
            E::Ref(_, y) if tree.spans[x as usize] == tree.spans[y as usize] => y,
            _ => return None,
        };
    }
}

/// Whether something in the expression may change the local: assigned, borrowed to change, or a closure that uses it.
pub fn changes(cx: &Cx, tree: &Tree, x: Id, local: u32) -> bool {
    subtree(cx, tree, x).into_iter().any(|y| match tree.exprs[y as usize].e {
        E::Assign(a, _) | E::AssignOp(_, a, _) | E::Ref(true, a) | E::Raw(true, a) => root_local(tree, a) == Some(local),
        E::Closure(n) => uses(cx, tree, cx.low.c.closures[n as usize].body, local),
        _ => false,
    })
}

/// The `let` of each local that one binds by itself: its pattern and value.
pub fn let_of(tree: &Tree, local: u32) -> Option<(Pid, Option<Id>)> {
    tree.exprs.iter().find_map(|y| {
        let E::Block(ref stmts, _) = y.e else { return None };
        stmts.iter().find_map(|s| match s {
            Stmt::Let(p, v, _) if matches!(tree.pats[*p as usize].p, P::Bind(l, ..) if l == local) => Some((*p, *v)),
            _ => None,
        })
    })
}

/// `x.name()` of a method of the standard library on this type: the receiver.
pub fn call_of(cx: &mut Cx, tree: &Tree, x: Id, of: &str, name: &str, args: usize) -> Option<Id> {
    let E::Call(f, ref list) = tree.exprs[x as usize].e else { return None };
    if node(cx, tree, x) != K::Method || list.len() != args + 1 {
        return None;
    }
    let d = cx.called(tree, f)?;
    if cx.name(d) != name || !matches!(cx.crate_of(d), "core" | "alloc" | "std") {
        return None;
    }
    let Some(MethodOf::Type(this)) = cx.method_of(d) else { return None };
    (cx.adt(this).is_some_and(|a| a.0 == of)).then(|| unadjusted(tree, list[0]))
}

/// Whether the function is declared `unsafe`.
pub fn declared_unsafe(cx: &Cx, d: u32) -> bool {
    let def = cx.def(d);
    if def.node == 0 {
        return false;
    }
    let tok = cx.ast(def.ast).nodes[def.node as usize].tok;
    let near = tok.saturating_sub(4)..tok + 5;
    let Some(f) = near.clone().find(|&k| cx.text_or(def.ast, k) == "fn") else { return false };
    (f.saturating_sub(3)..f).any(|k| cx.text_or(def.ast, k) == "unsafe")
}

/// A `match` or `if let` as written: its node and, for each arm of the tree, its pattern, guard and body.
pub struct Written {
    pub at: (u32, Node),
    pub scrutinee: Node,
    pub arms: Vec<(Node, Node, Node)>,
}

/// The written `match` of an expression, if it has the arms that are written.
pub fn written_match(cx: &Cx, tree: &Tree, x: Id) -> Option<Written> {
    let E::Match(_, ref arms) = tree.exprs[x as usize].e else { return None };
    let (a, node) = at(tree, x);
    let ast = cx.ast(a);
    let n = ast.nodes[node as usize];
    if n.kind != K::Match || cx.from_macro(a) {
        return None;
    }
    let list = if n.b == 0 { &[][..] } else { ast.list(n.b) };
    let mut parts = vec![];
    for &arm in list {
        // With one that `cfg` leaves out, nothing is said of the whole.
        let arm = cx.low.c.r.strip(a, arm)?;
        let arm = ast.nodes[arm as usize];
        if arm.kind != K::Arm {
            return None;
        }
        let p = ast.list(arm.a);
        parts.push((p[0], p[1], p[2]));
    }
    (parts.len() == arms.len()).then_some(Written { at: (a, node), scrutinee: n.a, arms: parts })
}

/// Whether destroying a value of the type does anything.
pub fn has_drop(cx: &mut Cx, t: Ty, depth: u32) -> bool {
    use ftl_types::infer::Tri;
    match cx.kind(t) {
        Kind::Dyn(..) | Kind::Opaque(..) | Kind::Param(..) => true,
        Kind::Slice(t) | Kind::Array(t, _) => has_drop(cx, t, depth),
        Kind::Tuple(l) => {
            let l = cx.low.c.t.get(l).to_vec();
            l.into_iter().any(|t| has_drop(cx, t, depth))
        }
        Kind::Adt(d, args) => {
            if d == cx.low.c.lang.manually_drop || d == cx.low.c.lang.phantom_data {
                return false;
            }
            if d == cx.low.c.lang.owned_box || cx.low.c.has_trait(cx.low.c.lang.drop, &[t]) == Tri::Yes || depth > 4 {
                return true;
            }
            let fields = if cx.def(d).kind == K::Enum {
                cx.low.variants(d).into_iter().flat_map(|v| cx.low.field_types(v, args)).collect()
            } else {
                cx.low.field_types(d, args)
            };
            fields.into_iter().any(|t| has_drop(cx, t, depth + 1))
        }
        _ => false,
    }
}

/// Whether two expressions are the same and give the same value however often they are evaluated: no calls,
/// assignments or other effects.
pub fn same(cx: &mut Cx, tree: &Tree, a: Id, b: Id) -> bool {
    let (a, b) = (unadjusted(tree, a), unadjusted(tree, b));
    if ty(tree, a) != ty(tree, b) {
        return false;
    }
    if node(cx, tree, a) == K::MacroCall || node(cx, tree, b) == K::MacroCall {
        return false;
    }
    if is_integer(cx, ty(tree, a))
        && let Some(x) = written_int(cx, tree, a)
    {
        return written_int(cx, tree, b) == Some(x);
    }
    let (x, y) = (tree.exprs[a as usize].e.clone(), tree.exprs[b as usize].e.clone());
    match (x, y) {
        (E::Int(x), E::Int(y)) => x == y,
        (E::Float(x), E::Float(y)) => x == y,
        (E::Str(x), E::Str(y)) | (E::Bytes(x), E::Bytes(y)) => x == y,
        (E::Local(x), E::Local(y)) => x == y,
        (E::Const(x, m), E::Const(y, n)) => x == y && m == n,
        (E::Static(x), E::Static(y)) => x == y,
        (E::Param(x), E::Param(y)) => x == y,
        (E::Fn, E::Fn) => true,
        (E::Field(x, m), E::Field(y, n)) => m == n && same(cx, tree, x, y),
        (E::Deref(x), E::Deref(y)) | (E::Neg(x), E::Neg(y)) | (E::Not(x), E::Not(y)) | (E::Cast(x), E::Cast(y)) => same(cx, tree, x, y),
        (E::Ref(m, x), E::Ref(n, y)) => m == n && !m && same(cx, tree, x, y),
        (E::Index(x, i), E::Index(y, j)) | (E::OverIndex(x, i), E::OverIndex(y, j)) => same(cx, tree, x, y) && same(cx, tree, i, j),
        (E::Bin(k, x, i), E::Bin(l, y, j)) => {
            if k == l && same(cx, tree, x, y) && same(cx, tree, i, j) {
                return true;
            }
            // `a + b` is `b + a`, and `a < b` is `b > a`.
            let swapped = match k {
                K::Add | K::Mul | K::Eq | K::Ne | K::BitAnd | K::BitOr | K::BitXor if is_integer(cx, ty(tree, x)) => k,
                K::Eq | K::Ne => k,
                K::Lt => K::Gt,
                K::Gt => K::Lt,
                K::Le => K::Ge,
                K::Ge => K::Le,
                _ => return false,
            };
            l == swapped && same(cx, tree, x, j) && same(cx, tree, i, y)
        }
        (E::And(x, i), E::And(y, j)) | (E::Or(x, i), E::Or(y, j)) => same(cx, tree, x, y) && same(cx, tree, i, j),
        (E::Tuple(x), E::Tuple(y)) | (E::Array(x), E::Array(y)) => x.len() == y.len() && x.iter().zip(y.iter()).all(|(&x, &y)| same(cx, tree, x, y)),
        _ => false,
    }
}

/// Whether the definition is a `const fn`, or a constant or static, or an expression is in one.
pub fn in_const(cx: &Cx) -> bool {
    let def = cx.def(cx.d);
    match def.kind {
        K::Const | K::Static => true,
        K::Fn => def.node != 0 && cx.parts(cx.d)[5] & qual::CONST != 0,
        _ => false,
    }
}
