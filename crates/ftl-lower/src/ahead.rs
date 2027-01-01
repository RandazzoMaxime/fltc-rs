//! Tells the threads that optimize ahead what the symbols of a program stand for, as `reach` gets to
//! know it. They get copies, and nothing comes back before they end.

use ftl_ir::{Def, Linkage, Module, Packed, Sym};
use ftl_opt::{Early, Seen};

use crate::Stayed;

pub(crate) struct Ahead {
    early: Early,
    /// By symbol: what was told of those from earlier builds.
    told: Vec<bool>,
}

impl Ahead {
    pub fn start(threads: usize, stays: bool) -> Option<Ahead> {
        Some(Ahead { early: Early::start(threads, stays)?, told: vec![] })
    }
    pub fn function(&mut self, s: Sym, p: &Packed) {
        self.early.send(s, Seen::New(Box::new(p.clone())));
    }
    /// A symbol that was just made, or that has nothing to make.
    pub fn symbol(&mut self, m: &Module, s: Sym) {
        let x = &m.syms[s.idx()];
        let name = || if x.linkage == Linkage::Local { String::new() } else { x.name.clone() };
        match &x.def {
            Def::Packed(p) => self.function(s, p),
            Def::Data(_) | Def::None => self.early.send(s, Seen::Other(x.def.clone(), x.linkage, name())),
            Def::Func(_) | Def::Same(_) => {}
        }
    }
    /// A symbol of an earlier build, and all that it refers to. One that stands for another one is
    /// told as that one.
    pub fn stayed(&mut self, m: &Module, stayed: &Stayed, s: Sym) {
        let mut work = vec![s];
        while let Some(s) = work.pop() {
            if self.told.len() <= s.idx() {
                self.told.resize(m.syms.len().max(s.idx() + 1), false);
            }
            if !stayed.has(s) || std::mem::replace(&mut self.told[s.idx()], true) {
                continue;
            }
            let real = m.real(s);
            match (&m.syms[real.idx()].def, stayed.sizes.get(real.idx()).copied().flatten()) {
                (Def::Packed(p), Some(size)) => self.early.send(s, Seen::Done(p.clone(), size)),
                (Def::Packed(_) | Def::Func(_), _) => {}
                _ => self.symbol(m, s),
            }
            work.extend_from_slice(stayed.refs(s));
        }
    }
    pub fn end(self) -> ftl_opt::Specs {
        self.early.end()
    }
}
