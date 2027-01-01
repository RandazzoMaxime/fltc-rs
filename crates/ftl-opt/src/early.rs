//! Optimizing ahead: while functions are still made, other threads optimize copies of those whose
//! callees are finished. Nothing of it goes into the module by itself. The optimizer goes its own way,
//! over the module in its own order, and takes such a result only where it would have come to the same
//! (`ahead.rs`), so the output depends neither on threads nor on what was ready in time.

use crate::inline::{self, Info, Notes, Unpacked};
use ftl_ir::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

/// What a symbol stands for, as far as it matters for those that refer to it.
pub enum Seen {
    /// A function as the optimizer will get it.
    New(Box<Packed>),
    /// A function that is optimized already, with its size as `optimize_library` gave it.
    Done(Box<Packed>, u32),
    /// Data, or what is defined elsewhere. Local symbols without a definition hold their callers back.
    Other(Def, Linkage, String),
}

/// What was made of one function.
#[derive(Clone)]
pub(crate) struct Spec {
    /// `Packed::key` of what it was made from.
    pub input: u128,
    pub def: Packed,
    pub calm: bool,
    /// What was read of others, and whose bodies are in it.
    pub notes: Notes,
    pub inlined: Box<[u32]>,
}

/// The results, by symbol, and which symbols stood for another one here.
#[derive(Clone, Default)]
pub struct Specs {
    pub(crate) made: Vec<Option<Box<Spec>>>,
    pub(crate) same: std::collections::HashMap<u32, u32>,
}

impl Specs {
    pub(crate) fn real(&self, mut s: Sym) -> Sym {
        while let Some(&t) = self.same.get(&s.0) {
            s = Sym(t);
        }
        s
    }
}

/// How many symbols are sent at once.
const BATCH: usize = 256;
/// How many functions the threads share before new symbols are looked at.
const ROUND: usize = 1024;

pub struct Early {
    now: Vec<(Sym, Seen)>,
    to: Sender<Vec<(Sym, Seen)>>,
    thread: JoinHandle<Specs>,
}

impl Early {
    /// With `stays` the memory goes into an image later, so that what is not used any more is freed for others
    /// to use; without, that would only take time.
    pub fn start(threads: usize, stays: bool) -> Option<Early> {
        let (to, from) = channel();
        let thread = std::thread::Builder::new().stack_size(1 << 27).spawn(move || {
            let (specs, mirror) = run(from, threads);
            if stays {
                drop(mirror);
                ftl_alloc::depart();
            } else {
                // Not dropped, as the process ends or gives all of it back at once.
                std::mem::forget(mirror);
            }
            specs
        });
        let thread = thread.ok()?;
        Some(Early { now: Vec::with_capacity(BATCH), to, thread })
    }
    /// Each symbol at most once.
    pub fn send(&mut self, s: Sym, x: Seen) {
        self.now.push((s, x));
        if self.now.len() == BATCH {
            // It fails only if the thread panicked, which `end` passes on.
            let _ = self.to.send(std::mem::replace(&mut self.now, Vec::with_capacity(BATCH)));
        }
    }
    /// Ends the threads, after the round that they are in.
    pub fn end(self) -> Specs {
        drop(self.to);
        self.thread.join().unwrap_or_else(|what| std::panic::resume_unwind(what))
    }
}

#[derive(Default)]
struct Mirror {
    m: Module,
    info: Vec<Option<Info>>,
    /// Per symbol: whether it can be used, how many calls there are to it, and whether it is used
    /// in another way.
    finished: Vec<bool>,
    calls: Vec<u32>,
    other: Vec<bool>,
    /// Per function how many symbols it waits for, and per symbol who waits.
    missing: Vec<u32>,
    waiting: std::collections::HashMap<u32, Vec<u32>>,
    ready: Vec<u32>,
    /// As the optimizer merges what is the same: data, functions before they are optimized, and after.
    known: [std::collections::HashMap<u128, u32>; 3],
    out: Specs,
}

impl Mirror {
    fn room(&mut self, s: Sym) {
        let n = s.idx() + 1;
        if n > self.m.syms.len() {
            let none = || Symbol { name: String::new(), linkage: Linkage::Local, section: None, def: Def::None };
            self.m.syms.resize_with(n, none);
            self.info.resize_with(n, || None);
            self.finished.resize(n, false);
            self.calls.resize(n, 0);
            self.other.resize(n, false);
            self.missing.resize(n, 0);
        }
    }
    /// The guess is what is so far.
    fn guess(&mut self, s: Sym) {
        let only = self.m.syms[s.idx()].linkage == Linkage::Local && self.calls[s.idx()] == 1 && !self.other[s.idx()];
        if let Some(i) = &mut self.info[s.idx()] {
            i.only_calls = only.then_some(1);
        }
    }
    fn take(&mut self, s: Sym, x: Seen) {
        self.room(s);
        match x {
            Seen::New(p) => {
                let refs: Vec<(Sym, u32, bool)> = p.refs().collect();
                self.info[s.idx()] = Some(Info { calm: false, size: p.size, only_calls: None });
                self.m.syms[s.idx()].def = Def::Packed(p);
                self.guess(s);
                let mut missing = 0;
                for (t, calls, other) in refs {
                    self.room(t);
                    self.calls[t.idx()] += calls;
                    self.other[t.idx()] |= other;
                    self.guess(t);
                    if t != s && !self.finished[t.idx()] {
                        self.waiting.entry(t.0).or_default().push(s.0);
                        missing += 1;
                    }
                }
                self.missing[s.idx()] = missing;
                if missing == 0 {
                    self.ready.push(s.0);
                }
            }
            Seen::Done(p, size) => {
                let calm = crate::is_calm(size);
                self.info[s.idx()] = Some(Info { calm, size: size & !crate::CALM, only_calls: None });
                self.m.syms[s.idx()].def = Def::Packed(p);
                self.finish(s);
            }
            Seen::Other(def, linkage, name) => {
                let known = !matches!(def, Def::None) || matches!(linkage, Linkage::Import | Linkage::ImportWeak);
                if let Def::Data(d) = &def {
                    for r in &d.relocs {
                        self.room(r.sym);
                        self.other[r.sym.idx()] = true;
                        self.guess(r.sym);
                    }
                }
                let sym = &mut self.m.syms[s.idx()];
                (sym.def, sym.linkage, sym.name) = (def, linkage, name);
                let key = match &self.m.syms[s.idx()].def {
                    Def::Data(d) if linkage == Linkage::Local && !d.writable && !d.tls && !d.bytes.is_empty() => Some(d.key(|t| self.m.real(t))),
                    _ => None,
                };
                if let Some(key) = key {
                    self.merge(0, s, key);
                }
                if known {
                    self.finish(s);
                }
            }
        }
    }
    /// Lets `s` stand for an earlier symbol with the same key if there is one. It never matters
    /// whether this is right: what was made of it is only taken where the optimizer agrees.
    fn merge(&mut self, which: usize, s: Sym, key: u128) -> bool {
        let first = *self.known[which].entry(key).or_insert(s.0);
        let first = self.m.real(Sym(first));
        if first == s {
            return false;
        }
        self.m.syms[s.idx()].def = Def::Same(first);
        self.out.same.insert(s.0, first.0);
        true
    }
    /// See `keys_of`.
    fn key(&self, s: Sym) -> Option<u128> {
        match &self.m.syms[s.idx()].def {
            Def::Packed(p) if self.m.syms[s.idx()].linkage == Linkage::Local => Some(p.key(s, |t| self.m.real(t))),
            _ => None,
        }
    }
    fn finish(&mut self, s: Sym) {
        self.finished[s.idx()] = true;
        for k in self.waiting.remove(&s.0).unwrap_or_default() {
            self.missing[k as usize] -= 1;
            if self.missing[k as usize] == 0 {
                self.ready.push(k);
            }
        }
    }
}

fn run(from: Receiver<Vec<(Sym, Seen)>>, threads: usize) -> (Specs, Mirror) {
    let mut x = Mirror::default();
    let mut open: Vec<Unpacked> = (0..threads.max(1)).map(|_| Default::default()).collect();
    loop {
        if x.ready.is_empty() {
            let Ok(batch) = from.recv() else { break };
            batch.into_iter().for_each(|(s, seen)| x.take(s, seen));
        }
        loop {
            match from.try_recv() {
                Ok(batch) => batch.into_iter().for_each(|(s, seen)| x.take(s, seen)),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                // What is not begun is left to the optimizer, which does it on all cores.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return leave(x),
            }
        }
        // The last that became ready first, while what it needs is in a cache.
        let mut round = x.ready.split_off(x.ready.len().saturating_sub(ROUND));
        round.retain(|&k| {
            let s = Sym(k);
            let merged = x.key(s).is_some_and(|key| x.merge(1, s, key));
            if merged {
                x.finish(s);
            }
            !merged
        });
        let made = share(&x, &round, &mut open);
        for (&k, (spec, size)) in round.iter().zip(made) {
            let s = Sym(k);
            open.iter_mut().for_each(|o| o.forget(s));
            x.m.syms[s.idx()].def = Def::Packed(Box::new(spec.def.clone()));
            let i = x.info[s.idx()].as_mut().expect("a function has one");
            (i.calm, i.size) = (spec.calm, size);
            if x.out.made.len() <= s.idx() {
                x.out.made.resize_with(s.idx() + 1, || None);
            }
            x.out.made[s.idx()] = Some(Box::new(spec));
            if let Some(key) = x.key(s) {
                x.merge(2, s, key);
            }
            x.finish(s);
        }
    }
    leave(x)
}

fn leave(mut x: Mirror) -> (Specs, Mirror) {
    (std::mem::take(&mut x.out), x)
}

/// Like `in_order`, but its threads leave no free blocks to others: this memory may be given back
/// while the functions are copied elsewhere.
fn share(x: &Mirror, round: &[u32], open: &mut [Unpacked]) -> Vec<(Spec, u32)> {
    let next = AtomicUsize::new(0);
    let work = |open: &mut Unpacked| {
        ftl_alloc::arrive();
        let mut made = vec![];
        loop {
            let k = next.fetch_add(1, Relaxed);
            let Some(&s) = round.get(k) else { break };
            made.push((k, one(x, Sym(s), open)));
        }
        ftl_alloc::depart();
        made
    };
    let work = &work;
    let mut all: Vec<Option<(Spec, u32)>> = (0..round.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let start = |open| std::thread::Builder::new().stack_size(1 << 27).spawn_scoped(scope, move || work(open)).expect("a thread starts");
        let threads: Vec<_> = open.iter_mut().take(round.len().div_ceil(8)).map(start).collect();
        for t in threads {
            match t.join() {
                Ok(made) => made.into_iter().for_each(|(k, x)| all[k] = Some(x)),
                Err(what) => std::panic::resume_unwind(what),
            }
        }
    });
    all.into_iter().map(|x| x.expect("each has a result")).collect()
}

fn one(x: &Mirror, s: Sym, open: &mut Unpacked) -> (Spec, u32) {
    let Def::Packed(p) = &x.m.syms[s.idx()].def else { unreachable!("only functions wait") };
    let input = p.key(s, |s| s);
    let mut f = p.unpack_with(|t| x.m.real(t));
    let mut inlined = vec![];
    open.clear_notes();
    let calm = crate::one(&mut f, s, &x.m, &x.info, open, &mut inlined);
    let size = inline::size(&f);
    let notes = open.notes();
    inlined.sort_unstable();
    inlined.dedup();
    (Spec { input, def: Packed::new(&f, size), calm, notes, inlined: inlined.into() }, size)
}
