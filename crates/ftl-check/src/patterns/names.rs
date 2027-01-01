//! A name that is bound twice by one pattern, or by the parameters of a function.

use ftl_types::tree::{E, P, Pid, Stmt};

use super::Check;
use crate::Problem;

/// A name, and which macro wrote it.
type Name = (u32, u32);

impl Check<'_, '_> {
    pub(super) fn twice(&mut self, out: &mut Vec<Problem>) {
        let tree = self.tree;
        let params: Vec<Pid> = tree.params.iter().map(|p| p.0).collect();
        self.together(&params, "E0415", out);
        for x in &tree.exprs {
            match &x.e {
                E::Match(_, arms) => arms.iter().for_each(|a| self.together(&[a.0], "E0416", out)),
                E::Block(stmts, _) => {
                    for s in stmts {
                        if let Stmt::Let(p, ..) = s {
                            self.together(&[*p], "E0416", out);
                        }
                    }
                }
                E::Let(p, _) | E::For(_, p, ..) => self.together(&[*p], "E0416", out),
                E::Closure(n) => {
                    let pats = self.low.c.closures[*n as usize].pats.clone();
                    self.together(&pats, "E0415", out);
                }
                _ => {}
            }
        }
    }

    fn together(&mut self, all: &[Pid], code: &'static str, out: &mut Vec<Problem>) {
        let mut seen = vec![];
        for &p in all {
            self.bound(p, &mut seen, code, out);
        }
    }

    fn bound(&mut self, p: Pid, seen: &mut Vec<Name>, code: &'static str, out: &mut Vec<Problem>) {
        let tree = self.tree;
        match &tree.pats[p as usize].p {
            P::Bind(local, _, sub) => {
                let r = &self.low.c.r;
                // Those of destructuring assignments have no names of their own.
                let Some(&(a, tok)) = r.locals.get(*local as usize) else { return };
                let tokens = &r.ast(a).tokens;
                let name = (tokens.data[tok as usize], tokens.from(tok));
                if seen.contains(&name)
                    && let Some(&at) = tree.pat_spans.get(p as usize)
                {
                    let written = r.s.names.get(name.0);
                    let text = if code == "E0415" {
                        format!("identifier `{written}` is bound more than once in this parameter list")
                    } else {
                        format!("identifier `{written}` is bound more than once in the same pattern")
                    };
                    out.push(Problem::new(code, at, text));
                }
                seen.push(name);
                if let Some(s) = sub {
                    self.bound(*s, seen, code, out);
                }
            }
            P::Deref(s) => self.bound(*s, seen, code, out),
            P::Tuple(l) | P::Adt(_, l) => l.iter().for_each(|f| self.bound(f.1, seen, code, out)),
            P::Slice(a, rest, b) => a.iter().chain(rest).chain(b).for_each(|&s| self.bound(s, seen, code, out)),
            // Each alternative binds the same names.
            P::Or(l) => {
                let mut all = vec![];
                for &s in l {
                    let mut one = seen.clone();
                    self.bound(s, &mut one, code, out);
                    all.extend(one.into_iter().skip(seen.len()).filter(|n| !seen.contains(n)));
                }
                all.sort_unstable();
                all.dedup();
                seen.extend(all);
            }
            _ => {}
        }
    }
}
