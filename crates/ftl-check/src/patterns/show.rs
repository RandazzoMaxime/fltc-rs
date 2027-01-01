//! Missing values as rustc writes them.

use ftl_syntax::Kind as K;
use ftl_types::ty::*;

use super::{Check, Ctor, Witness, values};

impl Check<'_, '_> {
    /// Each witness of one column, as in `` `A`, `B` and `C` ``.
    pub(super) fn listed(&mut self, all: &[Vec<Witness>]) -> String {
        let all: Vec<String> = all.iter().map(|w| format!("`{}`", self.written(&w[0]))).collect();
        match all.as_slice() {
            [one] => one.clone(),
            [some @ .., last] if all.len() <= 3 => format!("{} and {last}", some.join(", ")),
            _ => format!("{} and {} more", all[..3].join(", "), all.len() - 3),
        }
    }
    fn name(&self, d: u32) -> String {
        self.low.c.r.s.names.get(self.low.c.r.defs[d as usize].name).to_string()
    }
    /// `E::B`, but `None`.
    fn path(&self, variant: u32) -> String {
        let parent = self.low.c.r.defs[variant as usize].parent;
        let of = self.name(parent);
        let core = &*self.low.c.r.s.crates[self.low.c.r.defs[parent as usize].krate as usize].unit.name == "core";
        if core && (of == "Option" || of == "Result") { self.name(variant) } else { format!("{of}::{}", self.name(variant)) }
    }
    fn written(&mut self, w: &Witness) -> String {
        let Witness::Ctor(ctor, t, fields) = w else { return "_".into() };
        let all: Vec<String> = fields.iter().map(|w| self.written(w)).collect();
        match *ctor {
            Ctor::Single => match self.low.c.t.kind(*t) {
                Kind::Ref(m, _) => format!("&{}{}", if m { "mut " } else { "" }, all.concat()),
                Kind::Adt(d, _) => self.built(d, self.name(d), &all),
                _ if all.len() == 1 => format!("({},)", all[0]),
                _ => format!("({})", all.join(", ")),
            },
            Ctor::Variant(v) => self.built(v, self.path(v), &all),
            Ctor::Int(a, b) => self.range_written(a, b, *t),
            Ctor::Slice(before, _, more) => {
                let mut all = all;
                if more {
                    all.insert(before as usize, "..".into());
                }
                format!("[{}]", all.join(", "))
            }
            Ctor::Opaque => "_".into(),
        }
    }
    fn built(&mut self, d: u32, path: String, all: &[String]) -> String {
        match self.low.c.body_kind(d) {
            K::Tuple => format!("{path}({})", all.join(", ")),
            K::Fields => {
                let fields = self.low.c.fields(d);
                let mut shown: Vec<String> =
                    fields.iter().zip(all).filter(|(_, v)| *v != "_").map(|(f, v)| format!("{}: {v}", self.low.c.r.s.names.get(f.name))).collect();
                if shown.len() < all.len() {
                    shown.push("..".into());
                }
                format!("{path} {{ {} }}", shown.join(", "))
            }
            _ => path,
        }
    }
    fn range_written(&self, a: u128, b: u128, t: Ty) -> String {
        let Kind::Prim(p) = self.low.c.t.kind(t) else { return "_".into() };
        let text = |k: u128| match p {
            0 => (k == 1).to_string(),
            1 => format!("{:?}", char::from_u32(k as u32).unwrap_or('?')),
            _ => {
                let name = ftl_resolve::PRIMITIVES[p as usize];
                let (least, most) = values::ends(p);
                let signed = least != 0;
                if k > most {
                    format!("{name}::MAX..")
                } else if k < least {
                    format!("..{name}::MIN")
                } else if k == most {
                    format!("{name}::MAX")
                } else if signed && k == least {
                    format!("{name}::MIN")
                } else if signed {
                    // `key` undoes itself.
                    format!("{}_{name}", values::key(p, k) as i128)
                } else {
                    format!("{k}_{name}")
                }
            }
        };
        if a == b { text(a) } else { format!("{}..={}", text(a), text(b)) }
    }
}
