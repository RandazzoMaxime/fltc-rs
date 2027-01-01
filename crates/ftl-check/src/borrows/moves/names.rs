//! A place as it was written.

use super::super::flow::{Part, Place};
use super::Checker;

impl Checker<'_, '_> {
    fn word(&self, at: crate::At) -> String {
        let ast = self.low.c.r.ast(at.0);
        match ast.nodes.get((at.1 & !ftl_expand::BY_TOKEN) as usize) {
            Some(n) => self.low.c.r.s.names.get(ast.tokens.data[n.tok as usize]).to_string(),
            None => "_".into(),
        }
    }

    /// Where what a place is of was declared: for a capture, the variable.
    pub(super) fn declared(&self, p: &Place) -> crate::At {
        let f = self.f;
        let first = p.path.iter().find_map(|x| match x {
            Part::Field(k) => Some(*k as usize),
            _ => None,
        });
        match first.filter(|_| f.closure.is_some() && p.local == 1).and_then(|k| f.upvars.get(k)) {
            Some(u) => u.at,
            None => f.locals[p.local as usize].at,
        }
    }

    pub(super) fn name(&mut self, p: &Place) -> String {
        let f = self.f;
        let mut out = self.word(f.locals[p.local as usize].at);
        let closure = f.closure.is_some() && p.local == 1;
        let mut in_closure = closure;
        for (i, &part) in p.path.iter().enumerate() {
            match part {
                // The closure itself is not written.
                Part::Deref if in_closure => {}
                Part::Field(k) if in_closure => {
                    out = f.upvars.get(k as usize).map_or(out, |u| self.word(u.at));
                    in_closure = false;
                }
                // Before a field, the `*` is not written.
                Part::Deref if p.path.get(i + 1).is_some_and(|x| matches!(x, Part::Field(_))) => {}
                Part::Deref => out = format!("*{out}"),
                Part::Field(k) => out = format!("{out}.{k}"),
                Part::Variant(_) => {}
                Part::Index | Part::Element(..) | Part::Rest(..) => out += "[..]",
            }
        }
        out
    }
}
