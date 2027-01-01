//! Literals and constants as patterns, and numbers in their order.

use std::rc::Rc;

use ftl_lower::Item;
use ftl_syntax::Kind as K;
use ftl_types::items::Cx;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::*;

use super::{Check, Ctor, Pat};

const SIGN: u128 = 1 << 127;

fn signed(p: u8) -> bool {
    (3..=8).contains(&p)
}
fn bits(p: u8) -> u32 {
    // i8 i16 i32 i64 i128 isize, and the same without sign.
    [8, 16, 32, 64, 128, 64][(p as usize - 3) % 6]
}

/// A value of this type in an order where the least comes first.
pub fn key(p: u8, v: u128) -> u128 {
    if signed(p) { v ^ SIGN } else { v }
}

/// The least and the greatest key of a number type.
pub fn ends(p: u8) -> (u128, u128) {
    let n = bits(p);
    if signed(p) {
        let half = 1u128 << (n - 1);
        (SIGN - half, SIGN + (half - 1))
    } else {
        (0, u128::MAX >> (128 - n))
    }
}

/// The least and the greatest key that a pattern can mean. `isize` and `usize` have no known ends for rustc:
/// only a range without an end covers what is one further.
fn reach(p: u8) -> (u128, u128) {
    let (least, most) = ends(p);
    match p {
        8 => (least - 1, most + 1),
        14 => (least, most + 1),
        _ => (least, most),
    }
}

/// All keys of a type whose values can be named.
pub fn domain(c: &Cx, t: Ty) -> Option<Vec<(u128, u128)>> {
    let Kind::Prim(p) = c.t.kind(t) else { return None };
    Some(match p {
        0 => vec![(0, 1)],
        1 => vec![(0, 0xd7ff), (0xe000, 0x10ffff)],
        3..=14 => vec![reach(p)],
        _ => return None,
    })
}

impl Check<'_, '_> {
    fn prim(&self, t: Ty) -> Option<u8> {
        match self.low.c.t.kind(t) {
            Kind::Prim(p) if p <= 1 || is_int(p) => Some(p),
            _ => None,
        }
    }
    fn number(&self, p: u8, t: Ty, v: u128) -> Pat {
        let k = key(p, v);
        Pat::Ctor(Ctor::Int(k, k), t, Rc::new([]))
    }

    pub(super) fn range(&mut self, a: Option<Id>, b: Option<Id>, closed: bool, t: Ty) -> Pat {
        let Some(p) = self.prim(t) else { return Pat::Wild };
        let tree = self.tree;
        let (mut lo, mut hi) = match p {
            0 => (0, 1),
            1 => (0, 0x10ffff),
            _ => reach(p),
        };
        for (x, k) in [(a, 0), (b, 1)] {
            let Some(x) = x else { continue };
            let Pat::Ctor(Ctor::Int(v, _), ..) = self.constant(tree, x, t, 0) else { return Pat::Wild };
            if k == 0 {
                lo = v;
            } else if closed {
                hi = v;
            } else if v > lo {
                hi = v - 1;
            } else {
                return Pat::Wild;
            }
        }
        Pat::Ctor(Ctor::Int(lo, hi), t, Rc::new([]))
    }

    /// The expression of a literal or constant, matched against a value of type `t`.
    pub(super) fn constant(&mut self, tree: &Tree, x: Id, t: Ty, depth: u32) -> Pat {
        if depth > 8 {
            return Pat::Wild;
        }
        let kind = self.low.c.t.kind(t);
        let e = &tree.exprs[x as usize];
        let one = |p: Pat| -> Rc<[Pat]> { Rc::new([p]) };
        match &e.e {
            E::Int(n) => match self.prim(t) {
                Some(p) => self.number(p, t, n.get()),
                None => Pat::Wild,
            },
            E::Neg(y) => match (self.prim(t), &tree.exprs[*y as usize].e) {
                (Some(p), E::Int(n)) => self.number(p, t, n.get().wrapping_neg()),
                _ => Pat::Wild,
            },
            // Text and floating-point numbers, of which no list is complete.
            E::Str(_) | E::Float(_) => match kind {
                Kind::Ref(_, u) => Pat::Ctor(Ctor::Single, t, one(Pat::Ctor(Ctor::Opaque, u, Rc::new([])))),
                _ => Pat::Ctor(Ctor::Opaque, t, Rc::new([])),
            },
            E::Bytes(b) => {
                let (slice, referred) = match kind {
                    Kind::Ref(_, u) => (u, true),
                    _ => (t, false),
                };
                let (Kind::Slice(u) | Kind::Array(u, _)) = self.low.c.t.kind(slice) else { return Pat::Wild };
                let Some(p) = self.prim(u) else { return Pat::Wild };
                let all = b.iter().map(|&v| self.number(p, u, v as u128)).collect();
                let all = Pat::Ctor(Ctor::Slice(b.len() as u32, 0, false), slice, all);
                if referred { Pat::Ctor(Ctor::Single, t, one(all)) } else { all }
            }
            E::Ref(_, y) => match kind {
                Kind::Ref(_, u) => {
                    let inner = self.constant(tree, *y, u, depth + 1);
                    Pat::Ctor(Ctor::Single, t, one(inner))
                }
                _ => Pat::Wild,
            },
            E::Coerce(y) => self.constant(tree, *y, t, depth + 1),
            E::Block(s, Some(y)) if s.is_empty() => self.constant(tree, *y, t, depth + 1),
            E::Tuple(l) => {
                let Kind::Tuple(types) = kind else { return Pat::Wild };
                let types = self.low.c.t.get(types).to_vec();
                let all = l.iter().zip(types).map(|(&y, t)| self.constant(tree, y, t, depth + 1)).collect();
                Pat::Ctor(Ctor::Single, t, all)
            }
            E::Array(l) => {
                let (Kind::Slice(u) | Kind::Array(u, _)) = kind else { return Pat::Wild };
                let all = l.iter().map(|&y| self.constant(tree, y, u, depth + 1)).collect();
                Pat::Ctor(Ctor::Slice(l.len() as u32, 0, false), t, all)
            }
            E::Adt(d, fields, None) => {
                let l: Vec<(u32, Id)> = fields.to_vec();
                self.adt(tree, *d, &l, t, depth)
            }
            E::Call(f, args) => match self.low.c.t.kind(tree.exprs[*f as usize].ty) {
                Kind::FnDef(d, _) if matches!(tree.exprs[*f as usize].e, E::Fn) => {
                    let l: Vec<(u32, Id)> = args.iter().enumerate().map(|(k, &y)| (k as u32, y)).collect();
                    self.adt(tree, d, &l, t, depth)
                }
                _ => Pat::Wild,
            },
            E::Const(d, args) => {
                let (d, args) = (*d, *args);
                let around = self.low.c.r.defs[d as usize].parent;
                // Which impl gives the value is not looked for.
                if self.low.c.r.defs[around as usize].kind == K::Trait || self.low.c.t.any(args, PARAM | ALIAS) || !self.low.has_body(d) {
                    return Pat::Wild;
                }
                let of = self.low.c.tree(d);
                if !of.problems.is_empty() {
                    return Pat::Wild;
                }
                match self.constant(&of, of.root, t, depth + 1) {
                    Pat::Wild => match self.prim(t).and_then(|p| Some((p, self.low.known_value(Item::Const(d, args))?))) {
                        Some((p, v)) => self.number(p, t, v),
                        None => Pat::Wild,
                    },
                    p => p,
                }
            }
            _ => Pat::Wild,
        }
    }
    /// A struct or variant in a constant.
    fn adt(&mut self, tree: &Tree, d: u32, fields: &[(u32, Id)], t: Ty, depth: u32) -> Pat {
        let ctor = match self.low.c.r.defs[d as usize].kind {
            K::Variant => Ctor::Variant(d),
            K::Struct => Ctor::Single,
            _ => return Pat::Wild,
        };
        let Kind::Adt(_, args) = self.low.c.t.kind(t) else { return Pat::Wild };
        let types = self.field_types(d, args);
        let mut all = vec![Pat::Wild; types.len()];
        for &(k, y) in fields {
            if let Some(&t) = types.get(k as usize) {
                all[k as usize] = self.constant(tree, y, t, depth + 1);
            }
        }
        Pat::Ctor(ctor, t, all.into())
    }
}
