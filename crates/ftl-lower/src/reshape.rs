//! Structs with other fields in an earlier build: what has to stay as it was, and which code was made
//! for the sizes and places of which structs.

use std::collections::HashSet;
use std::rc::Rc;

use ftl_types::infer::Tri;
use ftl_types::ty::*;

use crate::Low;
use crate::layout::Layout;

/// What code that does not name a struct may rely on.
#[derive(PartialEq, Default)]
struct Kept {
    /// The fields with parameters in their types, about which nothing is known here.
    open: Vec<Ty>,
    /// Whether all other fields have `Copy` and each auto trait, and whether one of them needs drop.
    all: Vec<bool>,
    drops: bool,
}

impl Low<'_> {
    /// Notes that the code being made depends on the layout of `t`, which was found before.
    pub(crate) fn uses_shape(&mut self, t: Ty) {
        if let Some(of) = self.shapes_of.get(&t) {
            self.shaped.extend_from_slice(of);
        }
    }

    /// Finds a layout, and notes which structs of crates that may change it depends on.
    pub(crate) fn shaped_layout(&mut self, t: Ty, find: impl FnOnce(&mut Self) -> Rc<Layout>) -> Rc<Layout> {
        if self.changeable.is_empty() {
            return find(self);
        }
        let around = std::mem::take(&mut self.shaped);
        let out = find(self);
        if let Kind::Adt(d, _) = self.c.t.kind(t)
            && self.changeable.get(self.c.r.defs[d as usize].krate as usize) == Some(&true)
        {
            self.shaped.push(d);
        }
        self.shaped.sort_unstable();
        self.shaped.dedup();
        if !self.shaped.is_empty() {
            self.shapes_of.insert(t, self.shaped.as_slice().into());
        }
        self.shaped.extend(around);
        out
    }

    fn has_parameter(&mut self, t: Ty) -> bool {
        if matches!(self.c.t.kind(t), Kind::Param(..)) {
            return true;
        }
        let mut parts = vec![];
        self.c.t.map_parts(t, &mut |_, x| {
            parts.push(x);
            x
        });
        parts.into_iter().any(|p| self.has_parameter(p))
    }

    fn has_part(&mut self, t: Ty, part: Ty) -> bool {
        if t == part {
            return true;
        }
        let mut parts = vec![];
        self.c.t.map_parts(t, &mut |_, x| {
            parts.push(x);
            x
        });
        parts.into_iter().any(|p| self.has_part(p, part))
    }

    /// Whether a value of `t` has one of struct `d` in it, not behind a pointer.
    fn has_inside(&mut self, t: Ty, d: u32, seen: &mut HashSet<Ty>) -> bool {
        if !seen.insert(t) {
            return false;
        }
        match self.c.t.kind(t) {
            Kind::Adt(x, args) => {
                x == d
                    || match self.c.r.defs[x as usize].kind {
                        ftl_syntax::Kind::Enum => {
                            self.variants(x).into_iter().any(|v| self.field_types(v, args).into_iter().any(|t| self.has_inside(t, d, seen)))
                        }
                        _ => self.field_types(x, args).into_iter().any(|t| self.has_inside(t, d, seen)),
                    }
            }
            Kind::Tuple(l) => self.c.t.get(l).to_vec().into_iter().any(|t| self.has_inside(t, d, seen)),
            Kind::Array(t, _) => self.has_inside(t, d, seen),
            _ => false,
        }
    }

    fn kept_of(&mut self, types: &[Ty]) -> Result<Kept, String> {
        let mut traits: Vec<u32> = (0..self.c.autos.len() as u32).filter(|&d| self.c.autos[d as usize]).collect();
        traits.push(self.c.lang.copy);
        let mut out = Kept { all: vec![true; traits.len()], ..Kept::default() };
        for &t in types {
            if self.has_parameter(t) {
                out.open.push(t);
                continue;
            }
            if self.meta(t).is_some() {
                return Err("a field without a size".into());
            }
            out.drops |= self.needs_drop(t);
            for (k, &d) in traits.iter().enumerate() {
                out.all[k] &= self.c.has_trait(d, &[t]) == Tri::Yes;
            }
        }
        out.open.sort_unstable();
        out.open.dedup();
        Ok(out)
    }

    /// Whether struct `d`, whose fields were at node `was`, may have other ones: what borrowing, dropping
    /// and trait bounds find about it must be the same.
    pub fn check_reshape(&mut self, d: u32, was: u32) -> Result<(), String> {
        self.discriminants.remove(&d);
        // For an enum, `was` is the list of its variants, and those of each of them count.
        let def = self.c.r.defs[d as usize];
        let of_enum = def.kind == ftl_syntax::Kind::Enum;
        let (before, now): (Vec<u32>, Vec<u32>) = if of_enum {
            let ast = self.c.r.ast(def.ast);
            let had = ast.list(was).iter().filter_map(|&x| self.c.r.strip(def.ast, x)).map(|v| ast.nodes[v as usize].a).collect();
            (had, self.variants(d))
        } else {
            (vec![was], vec![d])
        };
        let old: Vec<Ty> = before.into_iter().flat_map(|body| self.c.fields_in(d, d, body)).map(|f| f.ty).collect();
        let mut new = vec![];
        for x in now {
            let fields = self.c.fields(x);
            let mut names: Vec<u32> = fields.iter().map(|f| f.name).collect();
            names.sort_unstable();
            if names.windows(2).any(|w| w[0] == w[1]) {
                return Err("two fields have the same name".into());
            }
            new.extend(fields.iter().map(|f| f.ty));
        }
        let mut seen = HashSet::new();
        if new.iter().any(|&t| self.has_inside(t, d, &mut seen)) {
            return Err("a struct would have itself in it".into());
        }
        // A parameter that no field has any more would be an error.
        let identity = self.c.identity(d);
        for p in self.c.t.get(identity).to_vec() {
            let mut in_one = |all: &[Ty]| all.iter().any(|&t| self.has_part(t, p));
            if in_one(&old) && !in_one(&new) {
                return Err("a parameter of a struct is used no more".into());
            }
        }
        if self.kept_of(&old)? != self.kept_of(&new)? {
            let name = self.c.r.s.names.get(self.c.r.defs[d as usize].name);
            return Err(format!("`{name}` has other traits or needs drop now"));
        }
        Ok(())
    }
}
