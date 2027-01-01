//! Which `as` rustc takes: only for `Cx::spans`, as code is generated from correct programs.

use ftl_syntax::Kind as K;

use crate::infer::VarKind;
use crate::items::Cx;
use crate::ty::*;

/// What a type is to a cast.
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Bool,
    Char,
    U8,
    Int,
    Float,
    /// An enum of which no variant has fields.
    Tag,
    Function,
    Ref,
    /// Whether what it points to has a size.
    Ptr(bool),
    /// Anything else that is known.
    Other,
    Open,
}

impl Cx<'_> {
    fn sort(&mut self, t: Ty) -> Sort {
        match self.kind(t) {
            Kind::Prim(0) => Sort::Bool,
            Kind::Prim(1) => Sort::Char,
            _ if self.shallow(t) == U8 => Sort::U8,
            Kind::Prim(p) if is_int(p) => Sort::Int,
            Kind::Prim(p) if is_float(p) => Sort::Float,
            Kind::Prim(_) | Kind::Tuple(_) | Kind::Array(..) | Kind::Slice(_) => Sort::Other,
            Kind::Var(v) => match self.var_kind(v) {
                VarKind::Int => Sort::Int,
                VarKind::Float => Sort::Float,
                VarKind::Any => Sort::Open,
            },
            Kind::Adt(d, _) if self.r.defs[d as usize].kind == K::Enum => {
                let variants: Vec<u32> = self.items(d).filter(|&v| self.r.defs[v as usize].kind == K::Variant).collect();
                if variants.iter().all(|&v| self.fields(v).is_empty()) { Sort::Tag } else { Sort::Other }
            }
            Kind::Adt(..) => Sort::Other,
            Kind::FnDef(..) | Kind::FnPtr(..) | Kind::Closure(..) => Sort::Function,
            Kind::Ref(..) => Sort::Ref,
            Kind::Ptr(_, x) => match self.kind(x) {
                Kind::Slice(_) | Kind::Dyn(..) => Sort::Ptr(false),
                Kind::Prim(2) => Sort::Ptr(false),
                Kind::Prim(_) | Kind::Ref(..) | Kind::Ptr(..) | Kind::Array(..) => Sort::Ptr(true),
                _ => Sort::Open,
            },
            _ => Sort::Open,
        }
    }
    /// The code of rustc for `from as to`, if it is not allowed.
    pub(crate) fn wrong_cast(&mut self, from: Ty, to: Ty) -> Option<&'static str> {
        let (from, to) = (self.resolve(from), self.resolve(to));
        if from == to || self.probe(|s| s.coerce(from, to)) {
            return None;
        }
        if matches!(self.kind(to), Kind::Slice(_) | Kind::Dyn(..)) || to == STR {
            return Some("E0620");
        }
        let (f, t) = (self.sort(from), self.sort(to));
        if f == Sort::Open || t == Sort::Open {
            return None;
        }
        let number = matches!(f, Sort::U8 | Sort::Int | Sort::Float);
        let primitive = number || matches!(f, Sort::Bool | Sort::Char | Sort::Tag | Sort::Function | Sort::Ref | Sort::Ptr(_));
        match t {
            Sort::Bool if f != Sort::Bool => Some(if primitive { "E0054" } else { "E0605" }),
            Sort::Char if f != Sort::Char && f != Sort::U8 => Some(if primitive { "E0604" } else { "E0605" }),
            Sort::U8 | Sort::Int => match f {
                Sort::Ref | Sort::Ptr(false) => Some("E0606"),
                Sort::Other => Some("E0605"),
                _ => None,
            },
            Sort::Float => match f {
                _ if number => None,
                Sort::Other => Some("E0605"),
                _ => Some("E0606"),
            },
            Sort::Ptr(sized) => match f {
                Sort::Ptr(false) => None,
                // A thin pointer lacks what a fat one has to say.
                Sort::Ptr(true) if !sized => Some("E0607"),
                Sort::Int | Sort::U8 if !sized => Some("E0606"),
                // `&[T; N] as *const T`
                Sort::Ptr(true) | Sort::Int | Sort::U8 | Sort::Function | Sort::Ref => None,
                Sort::Other => Some("E0605"),
                _ => Some("E0606"),
            },
            Sort::Other | Sort::Ref if !matches!(self.kind(to), Kind::FnDef(..)) => Some("E0605"),
            _ => None,
        }
    }
}
