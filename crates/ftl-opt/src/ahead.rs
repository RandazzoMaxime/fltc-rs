//! Whether the optimizer would come to what was made ahead (`early.rs`): it would if the function is
//! the same and all that was read of others is the same. Symbols that stand for one another by now
//! are renamed, which changes nothing as long as no two of them became one.

use crate::early::Specs;
use crate::inline::Info;
use ftl_ir::*;

/// The function as optimizing it now would give it, with whether it is calm, its size, and whose
/// bodies are in it.
pub(crate) fn take(specs: &Specs, m: &Module, info: &[Option<Info>], k: usize) -> Option<(Packed, bool, u32, Vec<u32>)> {
    let spec = specs.made.get(k)?.as_deref()?;
    let Def::Packed(p) = &m.syms[k].def else { return None };
    let itself = Sym(k as u32);
    if p.key(itself, |s| s) != spec.input {
        return None;
    }
    // What was seen there for each symbol, and what is seen here: one must tell the other.
    let mut reals: Vec<(u32, u32)> = vec![];
    for (s, calls, _) in p.refs().chain(spec.def.refs()) {
        let t = m.real(s);
        let e = specs.real(s);
        // What was taken for the same there has to be the same.
        if m.real(e) != t {
            return None;
        }
        reals.push((t.0, e.0));
        // What a call depends on, and what `lend` looks at.
        if calls > 0 && s != itself && m.syms[t.idx()].def.is_function() {
            let i = info[t.idx()].as_ref()?;
            let lends = match &m.syms[t.idx()].def {
                Def::Packed(p) => p.lends,
                Def::Func(f) => f.lends,
                _ => return None,
            };
            // None for one that was optimized before this run, which is as it was.
            if let Some(Some(was)) = specs.made.get(e.idx())
                && (was.calm != i.calm || was.def.lends != lends || {
                    // Only what was refused for its size has to be refused still.
                    let refused = &spec.notes.refused;
                    refused.binary_search_by_key(&s.0, |x| x.0).is_ok_and(|at| i.size <= refused[at].1)
                })
            {
                return None;
            }
        }
    }
    let renamed = spec.def.refs().any(|r| m.real(r.0) != r.0);
    reals.sort_unstable();
    reals.dedup();
    if reals.windows(2).any(|w| w[0].0 == w[1].0) {
        return None;
    }
    for &s in &spec.notes.read {
        let t = m.real(Sym(s));
        let Some(Some(was)) = specs.made.get(s as usize) else { continue };
        let Def::Packed(is) = &m.syms[t.idx()].def else { return None };
        if was.def.key(Sym(s), |x| m.real(x)) != is.key(t, |x| m.real(x)) {
            return None;
        }
    }
    let one = |s: u32| info[m.real(Sym(s)).idx()].as_ref().is_some_and(|i| i.only_calls == Some(1));
    if spec.notes.asked.iter().any(|&(s, assumed)| one(s) != assumed) {
        return None;
    }
    let def = match renamed {
        true => Packed::new(&spec.def.unpack_with(|s| m.real(s)), spec.def.size),
        false => spec.def.clone(),
    };
    let inlined = spec.inlined.iter().map(|&s| m.real(Sym(s)).0).collect();
    Some((def, spec.calm, spec.def.size, inlined))
}
