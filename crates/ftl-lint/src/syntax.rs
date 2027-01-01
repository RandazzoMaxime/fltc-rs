//! Walking a syntax tree: what is in a node, see `ftl_syntax::Kind`.

use ftl_syntax::ast::Id;
use ftl_syntax::{Ast, Kind as K};

/// Calls `f` with the nodes that are directly in `x`.
pub fn children(ast: &Ast, x: Id, f: &mut dyn FnMut(Id)) {
    let n = ast.nodes[x as usize];
    let mut one = |y: u32| {
        if y != 0 {
            f(y)
        }
    };
    let list = |at: u32| if at == 0 { &[][..] } else { ast.list(at) };
    // The parts of an item or other fixed list, without the places that are numbers.
    let mut parts = |skip: &[usize]| {
        for (k, &y) in list(n.a).iter().enumerate() {
            if !skip.contains(&k) {
                one(y);
            }
        }
    };
    match n.kind {
        K::File
        | K::Fields
        | K::Tuple
        | K::TupleType
        | K::TupleExpr
        | K::ArrayExpr
        | K::Or
        | K::TuplePat
        | K::SlicePat
        | K::Dyn
        | K::ImplTrait
        | K::LifetimeParam => list(n.a).iter().for_each(|&y| one(y)),
        K::Fn => {
            // The last two are the body and the qualifiers.
            let l = list(n.a);
            [l[0], l[1]].into_iter().for_each(&mut one);
            list(l[2]).iter().for_each(|&y| one(y));
            one(l[3]);
            one(l[4]);
        }
        K::Struct | K::Union => parts(&[]),
        K::Enum => {
            let l = list(n.a);
            one(l[0]);
            one(l[1]);
            list(l[2]).iter().for_each(|&y| one(y));
        }
        K::Trait => {
            let l = list(n.a);
            one(l[0]);
            one(l[1]);
            list(l[2]).iter().chain(list(l[3])).for_each(|&y| one(y));
        }
        K::Impl => {
            let l = list(n.a);
            [l[0], l[1], l[2]].into_iter().for_each(&mut one);
            list(l[3]).iter().for_each(|&y| one(y));
            one(l[5]);
        }
        K::TypeAlias => {
            let l = list(n.a);
            one(l[0]);
            one(l[1]);
            list(l[2]).iter().for_each(|&y| one(y));
            one(l[3]);
        }
        K::Const => parts(&[]),
        K::Static => parts(&[3]),
        K::Mod => {
            let l = list(n.a);
            one(l[0]);
            list(l[1]).iter().for_each(|&y| one(y));
        }
        K::Closure => {
            let l = list(n.a);
            list(l[0]).iter().for_each(|&y| one(y));
            one(l[1]);
            one(l[2]);
        }
        K::Use | K::Let | K::If | K::Arm => parts(&[]),
        K::While => parts(&[2]),
        K::For => parts(&[3]),
        K::Loop => one(n.a),
        K::Block => list(n.a).iter().for_each(|&y| one(y)),
        K::Generics => list(n.a).iter().chain(list(n.b)).for_each(|&y| one(y)),
        K::Path => {
            list(n.a).iter().for_each(|&y| one(y));
            one(n.b);
        }
        K::Segment => {
            list(n.a).iter().for_each(|&y| one(y));
            one(n.b);
        }
        K::Call | K::CallPat | K::StructPat | K::StructExpr | K::Match | K::UseTree => {
            one(n.a);
            list(n.b).iter().for_each(|&y| one(y));
        }
        K::Method => {
            one(n.a);
            if let [segment, args] = list(n.b)[..] {
                one(segment);
                list(args).iter().for_each(|&y| one(y));
            }
        }
        K::With => {
            list(n.a).iter().for_each(|&y| one(y));
            one(n.b);
        }
        K::FnPtr => {
            list(n.a).iter().for_each(|&y| one(y));
            one(n.b);
        }
        K::Where => {
            one(n.a);
            list(n.b).iter().for_each(|&y| one(y));
        }
        K::TypeParam => {
            list(n.a).iter().for_each(|&y| one(y));
            one(n.b);
        }
        K::ForAll => {
            list(n.a).iter().for_each(|&y| one(y));
            one(n.b);
        }
        K::Assoc => {
            list(n.a).iter().for_each(|&y| one(y));
            list(n.b).iter().for_each(|&y| one(y));
        }
        K::Ref | K::RefMut | K::SelfParam => one(if n.kind == K::SelfParam { n.b } else { n.a }),
        K::Param
        | K::Array
        | K::ConstParam
        | K::Variant
        | K::Field
        | K::Index
        | K::Repeat
        | K::LetCond
        | K::Range
        | K::RangeInclusive
        | K::Assign
        | K::AssignOp
        | K::Cast
        | K::Mul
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
        | K::LogicOr => {
            one(n.a);
            one(n.b);
        }
        K::Slice
        | K::Bound
        | K::PtrConst
        | K::PtrMut
        | K::FieldOf
        | K::Try
        | K::Await
        | K::Neg
        | K::Not
        | K::Deref
        | K::RawConst
        | K::RawMut
        | K::Paren
        | K::Semi
        | K::Return
        | K::Break
        | K::FieldInit
        | K::Base
        | K::Bind
        | K::FieldPat
        | K::RefPat
        | K::RefMutPat
        | K::BoxPat
        | K::MacroCall
        | K::Yield
        | K::Become
        | K::Yeet => one(n.a),
        _ => {}
    }
}

/// `x` and all that is in it, until `f` says not to look into a node.
pub fn walk(ast: &Ast, x: Id, f: &mut dyn FnMut(Id) -> bool) {
    let mut left = vec![x];
    while let Some(x) = left.pop() {
        if f(x) {
            let at = left.len();
            children(ast, x, &mut |y| left.push(y));
            // In the order of the source.
            left[at..].reverse();
        }
    }
}

/// The text of a node as it is written, from its first to its last token.
pub fn snippet(s: &ftl_expand::Session, a: u32, x: Id) -> &str {
    let ast = &s.asts[a as usize];
    let (mut first, mut last) = (u32::MAX, 0);
    walk(ast, x, &mut |x| {
        let tok = ast.nodes[x as usize].tok;
        (first, last) = (first.min(tok), last.max(tok));
        true
    });
    let t = &ast.tokens;
    // Brackets that open in it close in it.
    let mut k = first as usize;
    while k <= last as usize {
        if matches!(t.kind[k], b'(' | b'[' | b'{') {
            last = last.max(t.data[k]);
        }
        k += 1;
    }
    // The brackets of a call of a method without arguments hold no node.
    if ast.nodes[x as usize].kind == ftl_syntax::Kind::Method && t.kind.get(last as usize + 1) == Some(&b'(') {
        last = t.data[last as usize + 1];
    }
    let end = t.start.get(last as usize + 1).map_or(s.text.len(), |&e| e as usize);
    s.text.get(t.start[first as usize] as usize..end).unwrap_or("").trim_end()
}

/// The token that a node begins with: of an operator, `tok` is in the middle.
pub fn first_token(ast: &Ast, x: Id) -> u32 {
    let mut first = u32::MAX;
    walk(ast, x, &mut |x| {
        first = first.min(ast.nodes[x as usize].tok);
        true
    });
    first
}
