//! Where each local is still needed: before a use of its value, or before a destructor that looks at it.

use super::super::flow::{Block, Callee, End, Flow, Op, Place, Step, Value};
use super::facts::Facts;

#[derive(Clone, PartialEq, Default)]
pub struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Self {
        Bits(vec![0; n.div_ceil(64)])
    }
    pub fn has(&self, k: u32) -> bool {
        self.0.get(k as usize / 64).is_some_and(|w| w >> (k % 64) & 1 != 0)
    }
    fn set(&mut self, k: u32, on: bool) {
        if on {
            self.0[k as usize / 64] |= 1 << (k % 64);
        } else {
            self.0[k as usize / 64] &= !(1 << (k % 64));
        }
    }
    fn add(&mut self, other: &Bits) {
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a |= b);
    }
    pub fn meets(&self, other: &Bits) -> bool {
        self.0.iter().zip(&other.0).any(|(a, b)| a & b != 0)
    }
}

/// One point is a step or the end of a block.
pub struct Live {
    /// The point of the first step of each block.
    pub base: Vec<u32>,
    /// The locals whose value is needed at or after each point.
    pub used: Vec<Bits>,
    pub dropped: Vec<Bits>,
    words: usize,
}

/// What a step does to a set of needed locals, going backwards.
struct Effect {
    defines: Option<u32>,
    uses: Vec<u32>,
    drops: Option<u32>,
}

fn read(o: &Op, out: &mut Vec<u32>) {
    if let Op::Copy(p) | Op::Move(p) = o {
        out.push(p.local);
    }
}
fn write(p: &Place, e: &mut Effect) {
    if p.path.is_empty() {
        e.defines = Some(p.local);
    } else {
        e.uses.push(p.local);
    }
}

fn effect(block: &Block, k: usize) -> Effect {
    let mut e = Effect { defines: None, uses: vec![], drops: None };
    match block.steps.get(k) {
        Some((Step::Assign(to, v), _)) => {
            write(to, &mut e);
            match v {
                Value::Use(o) | Value::Cast(o, _) => read(o, &mut e.uses),
                Value::Ref(_, p) | Value::Raw(_, p) | Value::Look(p) => e.uses.push(p.local),
                Value::Made(_, ops) => ops.iter().for_each(|x| read(&x.1, &mut e.uses)),
                Value::Computed(ops) => ops.iter().for_each(|x| read(x, &mut e.uses)),
            }
        }
        Some((Step::Live(l) | Step::Dead(l), _)) => e.defines = Some(*l),
        Some((Step::Touch(p), _)) => e.uses.push(p.local),
        None => match &block.end {
            Some((End::Branch(Some(o), _), _)) => read(o, &mut e.uses),
            Some((End::Call { callee, args, to, .. }, _)) => {
                write(to, &mut e);
                if let Callee::Value(o) = callee {
                    read(o, &mut e.uses);
                }
                args.iter().for_each(|o| read(o, &mut e.uses));
            }
            Some((End::Drop(p, _), _)) => e.drops = Some(p.local),
            Some((End::Return, _)) => e.uses.push(0),
            _ => {}
        },
    }
    e
}

pub fn next(block: &Block) -> Vec<u32> {
    match &block.end {
        Some((End::Goto(b) | End::Drop(_, b) | End::Suspend(b), _)) => vec![*b],
        Some((End::Branch(_, all), _)) => all.clone(),
        Some((End::Call { next: Some(b), .. }, _)) => vec![*b],
        _ => vec![],
    }
}

impl Live {
    pub fn of(f: &Flow, facts: &Facts) -> Live {
        let n = f.locals.len();
        let mut base = vec![0];
        for b in &f.blocks {
            base.push(base.last().unwrap() + b.steps.len() as u32 + 1);
        }
        // A value that was moved away is not destroyed; where that is, nothing is assumed.
        let mut moved = Bits::new(n);
        for block in &f.blocks {
            let mut ops: Vec<&Op> = vec![];
            for (s, _) in &block.steps {
                match s {
                    Step::Assign(_, Value::Use(o) | Value::Cast(o, _)) => ops.push(o),
                    Step::Assign(_, Value::Made(_, l)) => ops.extend(l.iter().map(|x| &x.1)),
                    _ => {}
                }
            }
            if let Some((End::Call { args, .. }, _)) = &block.end {
                ops.extend(args);
            }
            for o in ops {
                if let Op::Move(p) = o {
                    moved.set(p.local, true);
                }
            }
        }
        let words = n.div_ceil(64);
        let mut live = Live { base, used: vec![], dropped: vec![], words };
        let count = *live.base.last().unwrap() as usize;
        live.used = vec![Bits::new(n); count];
        live.dropped = vec![Bits::new(n); count];
        let mut effects: Vec<Vec<Effect>> = f.blocks.iter().map(|b| (0..=b.steps.len()).map(|k| effect(b, k)).collect()).collect();
        // Right after it got its value, a variable of `let` is read once.
        for (b, block) in f.blocks.iter().enumerate() {
            for (k, (step, _)) in block.steps.iter().enumerate() {
                if let Step::Assign(to, _) = step
                    && to.path.is_empty()
                    && facts.lets.contains(&to.local)
                    // Only what is destroyed there can be in its way: what the next statement does comes after.
                    && !matches!(block.steps.get(k + 1), Some((Step::Assign(..), _)))
                {
                    effects[b][k + 1].uses.push(to.local);
                }
            }
        }
        loop {
            let mut changed = false;
            for (b, block) in f.blocks.iter().enumerate().rev() {
                if block.unwinds {
                    continue;
                }
                let (mut used, mut dropped) = (Bits(vec![0; live.words]), Bits(vec![0; live.words]));
                for s in next(block) {
                    let p = live.base[s as usize] as usize;
                    used.add(&live.used[p]);
                    dropped.add(&live.dropped[p]);
                }
                for (k, e) in effects[b].iter().enumerate().rev() {
                    let p = live.base[b] as usize + k;
                    if let Some(l) = e.defines {
                        used.set(l, false);
                        dropped.set(l, false);
                    }
                    e.uses.iter().for_each(|&l| used.set(l, true));
                    if let Some(l) = e.drops
                        && !moved.has(l)
                        && !facts.dropped[l as usize].is_empty()
                    {
                        dropped.set(l, true);
                    }
                    if live.used[p] != used || live.dropped[p] != dropped {
                        live.used[p] = used.clone();
                        live.dropped[p] = dropped.clone();
                        changed = true;
                    }
                }
            }
            if !changed {
                return live;
            }
        }
    }

    pub fn set(&self, locals: impl Iterator<Item = u32>) -> Bits {
        let mut b = Bits(vec![0; self.words]);
        locals.for_each(|l| b.set(l, true));
        b
    }
}
