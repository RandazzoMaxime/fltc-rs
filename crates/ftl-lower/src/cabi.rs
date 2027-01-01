//! Where the rules of C differ between systems: Linux has those of System V, Windows its own, except
//! for functions that are `"sysv64"`.

use ftl_ir::{Target, Ty as I};
use ftl_types::ty::*;

use crate::body::F;
use crate::{Abi, Low};

impl Low<'_> {
    /// Whether the rules of C for `d` are those of Windows.
    pub fn win64(&self, d: u32) -> bool {
        Target::get().is_windows() && !self.c.is_sysv64(d)
    }
}

impl F<'_, '_> {
    /// Whether the call that is being made goes by the rules of Windows.
    pub fn call_win64(&self) -> bool {
        Target::get().is_windows() && !self.sysv
    }
    /// Whether C gets a value as a struct: it is one, or for Windows it has two parts, which there
    /// go together.
    pub fn by_c(&mut self, t: Ty, win64: bool) -> bool {
        self.l.is_record(t) || win64 && matches!(self.layout(t).abi, Abi::Two(..))
    }
    /// The registers for a struct by the rules of Windows: one of 1, 2, 4 or 8 bytes is a number.
    /// 128-bit integers and vectors are passed by address and returned in a vector register; all
    /// else is passed by address and written where the caller says.
    pub fn win_classes(&mut self, t: Ty) -> Option<Vec<I>> {
        let l = self.layout(t);
        let wide = matches!(l.abi, Abi::One(I::V128)) || matches!(self.kind(t), Kind::Prim(7 | 13));
        match l.size {
            16 if wide => Some(vec![I::V128]),
            1 | 2 | 4 | 8 => Some(vec![I::I64]),
            _ => None,
        }
    }
}
