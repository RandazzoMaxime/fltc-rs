//! The lifetimes in types and signatures, which the types of `ftl-types` leave out.
//!
//! A type with regions is a `Ty` and a flat list with one region variable for each place where a lifetime
//! could be written: first those of the type itself, then those of its parts in order (`Regions::shape`).
//! Where something is not understood there is no constraint, so an error may be missed but none is made up.

mod sig;

use std::collections::HashMap;
use std::hash::BuildHasherDefault;

use ftl_resolve::{Fx, To};
use ftl_syntax::Kind as K;
use ftl_types::items::Cx;
use ftl_types::ty::{Kind, Ty};

use crate::At;
pub use sig::Sig;

/// A region variable.
pub type Rv = u32;
/// The region that outlives all others.
pub const STATIC: Rv = 0;

/// A type and its regions.
#[derive(Clone, Debug)]
pub struct Typed {
    pub ty: Ty,
    pub regs: Vec<Rv>,
}

/// How a part of a type may change when the type is used as another.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum V {
    Co,
    Contra,
    Inv,
    /// Nothing is known or it does not matter: no constraint.
    Bi,
}

impl V {
    fn under(self, inner: V) -> V {
        match (self, inner) {
            (V::Bi, _) | (_, V::Bi) => V::Bi,
            (V::Inv, _) | (_, V::Inv) => V::Inv,
            (a, b) if a == b => V::Co,
            _ => V::Contra,
        }
    }
    fn join(self, other: V) -> V {
        match (self, other) {
            (V::Bi, x) | (x, V::Bi) => x,
            (a, b) if a == b => a,
            _ => V::Inv,
        }
    }
}

/// The variables and what one has to outlive another, with where that comes from.
pub struct Constraints {
    pub count: Rv,
    /// `.0` outlives `.1`.
    pub list: Vec<(Rv, Rv, At)>,
}

impl Default for Constraints {
    fn default() -> Self {
        Constraints { count: 1, list: vec![] }
    }
}

impl Constraints {
    pub fn fresh(&mut self) -> Rv {
        self.count += 1;
        self.count - 1
    }
    pub fn vars(&mut self, n: usize) -> Vec<Rv> {
        (0..n).map(|_| self.fresh()).collect()
    }
    pub fn outlives(&mut self, long: Rv, short: Rv, at: At) {
        if long != short && long != STATIC {
            self.list.push((long, short, at));
        }
    }
    /// A region in what is given (`sub`) and the one where it goes (`sup`).
    fn relate_one(&mut self, sub: Rv, sup: Rv, v: V, at: At) {
        if matches!(v, V::Co | V::Inv) {
            self.outlives(sub, sup, at);
        }
        if matches!(v, V::Contra | V::Inv) {
            self.outlives(sup, sub, at);
        }
    }
}

/// The regions of the type itself and its parts, each with its variance.
pub struct Shape {
    pub own: Vec<V>,
    pub parts: Vec<(Ty, V)>,
}

#[derive(Clone, Default)]
struct Variance {
    lives: Vec<V>,
    params: Vec<V>,
}

type Map<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// What is known about types, for all bodies of a run.
#[derive(Default)]
pub struct Regions {
    counts: Map<Ty, usize>,
    destructors: Map<u32, Option<bool>>,
    /// How often a written type could not be read next to the type that it is.
    pub lost: u32,
    variances: Map<u32, Variance>,
}

impl Regions {
    /// How many lifetimes a struct, enum, union or trait declares.
    pub fn lifetimes(&self, c: &Cx, d: u32) -> usize {
        lifetime_names(c, d).len()
    }

    pub fn shape(&mut self, c: &mut Cx, t: Ty) -> Shape {
        let mut s = Shape { own: vec![], parts: vec![] };
        let inv = |m: bool| if m { V::Inv } else { V::Co };
        match c.t.kind(t) {
            Kind::Ref(m, x) => (s.own, s.parts) = (vec![V::Co], vec![(x, inv(m))]),
            Kind::Ptr(m, x) => s.parts = vec![(x, inv(m))],
            Kind::Slice(x) | Kind::Array(x, _) | Kind::Pat(x, _) => s.parts = vec![(x, V::Co)],
            Kind::Tuple(l) => s.parts = c.t.get(l).iter().map(|&x| (x, V::Co)).collect(),
            Kind::Adt(d, l) => {
                let v = self.variance(c, d);
                let args = c.t.get(l);
                s.parts = args.iter().enumerate().map(|(k, &x)| (x, v.params.get(k).copied().unwrap_or(V::Bi))).collect();
                s.own = v.lives;
            }
            Kind::Dyn(_, own, flat, _) => {
                s.own = vec![V::Co];
                s.parts = c.t.get(own).iter().chain(c.t.get(flat).iter().skip(1).step_by(2)).map(|&x| (x, V::Inv)).collect();
            }
            Kind::Closure(n, l) => s.parts = c.captured_types(n, l).unwrap_or_default().into_iter().map(|x| (x, V::Co)).collect(),
            // One region for all that it captures.
            Kind::Opaque(_, l) => (s.own, s.parts) = (vec![V::Co], c.t.get(l).iter().map(|&x| (x, V::Inv)).collect()),
            // A type parameter stands for any lifetimes: one region for them.
            Kind::Param(_, id) if !c.is_const_param(id) => s.own = vec![V::Co],
            _ => {}
        }
        s
    }

    /// How many regions a type has.
    pub fn count(&mut self, c: &mut Cx, t: Ty) -> usize {
        if let Some(&n) = self.counts.get(&t) {
            return n;
        }
        // For a closure that holds itself.
        self.counts.insert(t, 0);
        let s = self.shape(c, t);
        let n = s.own.len() + s.parts.iter().map(|p| self.count(c, p.0)).sum::<usize>();
        self.counts.insert(t, n);
        n
    }

    pub fn fresh(&mut self, c: &mut Cx, cons: &mut Constraints, ty: Ty) -> Typed {
        let n = self.count(c, ty);
        Typed { ty, regs: cons.vars(n) }
    }

    /// The `k`-th part of a typed type.
    pub fn part(&mut self, c: &mut Cx, t: &Typed, k: usize) -> Option<Typed> {
        let s = self.shape(c, t.ty);
        let mut from = s.own.len();
        for p in s.parts.get(..k)? {
            from += self.count(c, p.0);
        }
        let ty = s.parts.get(k)?.0;
        let n = self.count(c, ty);
        Some(Typed { ty, regs: t.regs.get(from..from + n)?.to_vec() })
    }

    /// What is given (`a`) goes where `b` is expected.
    pub fn relate(&mut self, c: &mut Cx, cons: &mut Constraints, a: &Typed, b: &Typed, v: V, at: At) {
        if a.regs.is_empty() || b.regs.is_empty() {
            return;
        }
        let same = match (c.t.kind(a.ty), c.t.kind(b.ty)) {
            (Kind::Ref(..), Kind::Ref(..)) | (Kind::Ptr(..), Kind::Ptr(..)) => true,
            (Kind::Slice(_) | Kind::Array(..), Kind::Slice(_) | Kind::Array(..)) => true,
            (Kind::Tuple(x), Kind::Tuple(y)) => x.1 == y.1,
            (Kind::Adt(x, _), Kind::Adt(y, _)) => x == y,
            (Kind::Dyn(..), Kind::Dyn(..)) => true,
            (Kind::Closure(x, _), Kind::Closure(y, _)) => x == y,
            (Kind::Opaque(x, _), Kind::Opaque(y, _)) => x == y,
            (Kind::Param(..), Kind::Param(..)) => a.ty == b.ty,
            // A coercion to a trait object or to `impl Trait`: all of it has to outlive what that says.
            (_, Kind::Dyn(..) | Kind::Opaque(..)) => {
                let v = if v == V::Inv { V::Co } else { v };
                a.regs.iter().for_each(|&r| cons.relate_one(r, b.regs[0], v, at));
                false
            }
            _ => false,
        };
        if !same {
            return;
        }
        let s = self.shape(c, b.ty);
        let object = matches!(c.t.kind(b.ty), Kind::Dyn(..));
        for (k, &own) in s.own.iter().enumerate() {
            if let (Some(&x), Some(&y)) = (a.regs.get(k), b.regs.get(k)) {
                // A trait object may be made shorter even behind `&mut`.
                let v = if object && v == V::Inv { V::Co } else { v.under(own) };
                cons.relate_one(x, y, v, at);
            }
        }
        for (k, &(_, w)) in s.parts.iter().enumerate() {
            let (Some(x), Some(y)) = (self.part(c, a, k), self.part(c, b, k)) else { continue };
            self.relate(c, cons, &x, &y, v.under(w), at);
        }
    }

    /// The regions that have to live until a value of this type is destroyed.
    pub fn dropped(&mut self, c: &mut Cx, t: &Typed, out: &mut Vec<Rv>, seen: &mut Vec<Ty>) {
        if t.regs.is_empty() || seen.len() > 20 || seen.contains(&t.ty) {
            return;
        }
        match c.t.kind(t.ty) {
            Kind::Array(_, n) if matches!(c.t.kind(n), Kind::Const(0)) => return,
            Kind::Tuple(_) | Kind::Array(..) | Kind::Slice(_) | Kind::Closure(..) => {}
            // What is behind `impl Trait` mostly has no destructor.
            Kind::Dyn(..) => return out.extend(&t.regs),
            Kind::Adt(d, _) if d == c.lang.manually_drop => return,
            Kind::Adt(d, _) => match *self.destructors.entry(d).or_insert_with(|| may_dangle(c, d)) {
                Some(true) => {}
                // It has a destructor that may look at all of it.
                Some(false) => return out.extend(&t.regs),
                None => {
                    seen.push(t.ty);
                    for f in self.fields(c, t) {
                        self.dropped(c, &f, out, seen);
                    }
                    seen.pop();
                    return;
                }
            },
            _ => return,
        }
        let n = self.shape(c, t.ty).parts.len();
        for k in 0..n {
            if let Some(p) = self.part(c, t, k) {
                self.dropped(c, &p, out, seen);
            }
        }
    }

    /// The fields of all variants.
    fn fields(&mut self, c: &mut Cx, t: &Typed) -> Vec<Typed> {
        let Kind::Adt(d, _) = c.t.kind(t.ty) else { return vec![] };
        let mut out = vec![];
        for v in variants(c, d) {
            let n = c.fields(v).len();
            out.extend((0..n).filter_map(|k| self.field(c, t, v, k)));
        }
        out
    }

    fn variance(&mut self, c: &mut Cx, d: u32) -> Variance {
        if let Some(v) = self.variances.get(&d) {
            return v.clone();
        }
        let lives = lifetime_names(c, d).len();
        let kind = c.r.defs[d as usize].kind;
        if !matches!(kind, K::Struct | K::Union | K::Enum) {
            return Variance { lives: vec![V::Inv; lives], params: vec![] };
        }
        let identity = c.generics(d).identity.clone();
        let mut out = Variance { lives: vec![V::Bi; lives], params: vec![V::Bi; identity.len()] };
        // Parts that come back to this type say nothing.
        self.variances.insert(d, out.clone());
        if d == c.lang.unsafe_cell {
            out.params.iter_mut().for_each(|v| *v = V::Inv);
        } else if d == c.lang.phantom_data {
            out.params.iter_mut().for_each(|v| *v = V::Co);
        } else {
            let args = c.t.list(&identity);
            let this = c.t.make(Kind::Adt(d, args));
            // Regions 1.. stand for the lifetimes of the type.
            let t = Typed { ty: this, regs: (1..=lives as Rv).collect() };
            let fields = self.fields(c, &t);
            for f in fields {
                self.walk_variance(c, f.ty, &f.regs, V::Co, &mut out);
            }
        }
        self.variances.insert(d, out.clone());
        // What was counted while this was not known yet.
        self.counts.clear();
        out
    }

    /// The regions of the type parameters in a type, each with its parameter.
    pub fn parameters(&mut self, c: &mut Cx, t: &Typed, out: &mut Vec<(Ty, Rv)>, depth: u32) {
        if t.regs.is_empty() || depth > 8 {
            return;
        }
        if let Kind::Param(..) = c.t.kind(t.ty) {
            out.push((t.ty, t.regs[0]));
            return;
        }
        let n = self.shape(c, t.ty).parts.len();
        for k in 0..n {
            if let Some(p) = self.part(c, t, k) {
                self.parameters(c, &p, out, depth + 1);
            }
        }
    }

    fn walk_variance(&mut self, c: &mut Cx, t: Ty, regs: &[Rv], v: V, out: &mut Variance) {
        if let Kind::Param(k, _) = c.t.kind(t) {
            if let Some(x) = out.params.get_mut(k as usize) {
                *x = x.join(v);
            }
            return;
        }
        let s = self.shape(c, t);
        for (k, &own) in s.own.iter().enumerate() {
            let life = regs.get(k).and_then(|&r| out.lives.get_mut((r as usize).wrapping_sub(1)));
            if let Some(x) = life {
                *x = x.join(v.under(own));
            }
        }
        let mut from = s.own.len();
        for (p, w) in s.parts {
            let n = self.count(c, p);
            let part = regs.get(from..from + n).unwrap_or(&[]).to_vec();
            self.walk_variance(c, p, &part, v.under(w), out);
            from += n;
        }
    }
}

/// The struct or union itself, or the variants of an enum.
pub fn variants(c: &Cx, d: u32) -> Vec<u32> {
    if c.r.defs[d as usize].kind != K::Enum {
        return vec![d];
    }
    c.items(d).filter(|&v| c.r.defs[v as usize].kind == K::Variant).collect()
}

/// The node of the generic parameters of an item, or 0.
pub fn generics_node(c: &Cx, d: u32) -> u32 {
    let def = c.r.defs[d as usize];
    let ast = c.r.ast(def.ast);
    let n = ast.nodes[def.node as usize];
    match def.kind {
        K::Impl => ast.list(n.a)[0],
        K::Fn | K::Struct | K::Union | K::Enum | K::Trait | K::TypeAlias => ast.list(n.a)[1],
        _ => 0,
    }
}

/// The names of the lifetime parameters of an item.
pub fn lifetime_names(c: &Cx, d: u32) -> Vec<u32> {
    let def = c.r.defs[d as usize];
    let x = generics_node(c, d);
    if x == 0 {
        return vec![];
    }
    let ast = c.r.ast(def.ast);
    let all = ast.list(ast.nodes[x as usize].a).iter().filter_map(|&p| c.r.strip(def.ast, p));
    all.map(|p| ast.nodes[p as usize]).filter(|n| n.kind == K::LifetimeParam).map(|n| ast.tokens.data[n.tok as usize]).collect()
}

/// Whether the type has a destructor, and if so whether that one promises not to look at its arguments.
fn may_dangle(c: &mut Cx, d: u32) -> Option<bool> {
    let drop = c.lang.drop;
    let found = c.all_impls.get(&drop).into_iter().flatten().copied().find(|&i| {
        let def = c.r.defs[i as usize];
        let ast = c.r.ast(def.ast);
        let this = ast.list(ast.nodes[def.node as usize].a)[2];
        ast.nodes[this as usize].kind == K::Path && c.r.at(def.ast, this).to() == To::Def(d)
    })?;
    let def = c.r.defs[found as usize];
    let ast = c.r.ast(def.ast);
    let t = &ast.tokens;
    // `unsafe impl<#[may_dangle] T> Drop for ..`
    let from = ast.nodes[def.node as usize].tok as usize;
    let end = (from..t.len()).take(60).find(|&k| t.kind[k] == b'{').unwrap_or(from);
    Some((from..end).any(|k| t.kind[k] == ftl_syntax::lex::IDENT && c.r.s.names.get(t.data[k]) == "may_dangle"))
}
