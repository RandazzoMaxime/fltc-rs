//! Reads types in the source next to the same types of `ftl-types`, to see which lifetime is where.

use ftl_resolve::To;
use ftl_syntax::Kind as K;
use ftl_syntax::lex::{EOF, LIFETIME};
use ftl_types::infer::{Answer, Because};
use ftl_types::items::Cx;
use ftl_types::ty::{Kind, List, Ty};

mod bind;

use super::{Constraints, Regions, Rv, STATIC, Typed, V, generics_node, lifetime_names};

/// What a signature says for one use of a function, or for its own body.
pub struct Sig {
    pub params: Vec<Typed>,
    pub ret: Typed,
    /// The lifetimes that the signature names or leaves out, and what `impl Trait` as a result captures.
    pub universal: Vec<Rv>,
    pub wheres: Vec<Where>,
    /// The named lifetimes.
    pub lives: Vec<(u32, Rv)>,
    /// What is known to be well formed beside the parameters and the result: the type of the impl around.
    pub around: Vec<Typed>,
    /// What the type parameters were given.
    pub args: Vec<Typed>,
}

/// `.0: .1`.
pub type Where = (Rv, Rv);

/// What lifetimes without a name are.
#[derive(Clone, Copy)]
enum Elided {
    /// Each one is another, as in parameters.
    Fresh,
    /// All are this one, as in results.
    Is(Rv),
    /// Nothing is known.
    Free,
}

#[derive(Default)]
struct Env {
    lives: Vec<(u32, Rv)>,
    /// The type arguments of the item, by their number.
    params: Vec<Option<Typed>>,
    /// The arguments themselves.
    args: Vec<Ty>,
    universal: Vec<Rv>,
    /// The lifetimes of the parameters of a function, which those of the result may be.
    inputs: Vec<Rv>,
    self_type: Option<Typed>,
    captures: Vec<Where>,
}

struct Reader<'a, 's> {
    regions: &'a mut Regions,
    c: &'a mut Cx<'s>,
    cons: &'a mut Constraints,
    env: Env,
    elided: Elided,
    /// The lifetime of a trait object that says none.
    object: Rv,
    /// In a body, a trait object that names no lifetime has one that is inferred.
    in_body: bool,
    /// The item whose signature or field this is.
    owner: u32,
    depth: u32,
    at: crate::At,
}

impl Regions {
    /// The signature of the function `d` with the arguments `args`, with a region for each of its lifetimes.
    pub fn signature(&mut self, c: &mut Cx<'_>, cons: &mut Constraints, d: u32, args: List, at: crate::At) -> Sig {
        let args = c.t.get(args).to_vec();
        let env = Env { args, ..Env::default() };
        let mut r = Reader { regions: self, c, cons, env, elided: Elided::Fresh, object: STATIC, in_body: false, owner: d, depth: 0, at };
        r.signature(d)
    }

    /// A type that is written in a body of `d`, as `let x: &'a str`.
    pub fn written(&mut self, c: &mut Cx<'_>, cons: &mut Constraints, d: u32, lives: &[(u32, Rv)], node: (u32, u32), ty: Ty) -> Typed {
        let env = Env { lives: lives.to_vec(), ..Env::default() };
        let object = cons.fresh();
        let mut r = Reader { regions: self, c, cons, env, elided: Elided::Free, object, in_body: true, owner: d, depth: 0, at: node };
        let regs = r.bind(node.0, node.1, ty, ty);
        Typed { ty, regs }
    }

    /// The field `k` of the struct or variant `v`, of which `t` is the type.
    pub fn field(&mut self, c: &mut Cx<'_>, t: &Typed, v: u32, k: usize) -> Option<Typed> {
        let Kind::Adt(d, args) = c.t.kind(t.ty) else { return None };
        let gen_ty = c.fields(v).get(k)?.ty;
        let ty = c.instantiate(gen_ty, args);
        if self.count(c, ty) == 0 {
            return Some(Typed { ty, regs: vec![] });
        }
        let def = c.r.defs[v as usize];
        let ast = c.r.ast(def.ast);
        let n = ast.nodes[def.node as usize];
        let body = if def.kind == K::Variant { n.a } else { ast.list(n.a)[2] };
        let node = if body == 0 { None } else { ast.list(ast.nodes[body as usize].a).iter().filter_map(|&f| c.r.strip(def.ast, f)).nth(k) };
        let node = node.map(|f| ast.nodes[f as usize].b)?;
        let names = lifetime_names(c, d);
        let lives = names.iter().copied().zip(t.regs.iter().copied()).collect();
        let params = (0..c.t.get(args).len()).map(|j| self.part(c, t, j)).collect();
        let env = Env { lives, params, args: c.t.get(args).to_vec(), self_type: Some(t.clone()), ..Env::default() };
        let mut cons = Constraints { count: u32::MAX / 2, list: vec![] };
        let mut r = Reader { regions: self, c, cons: &mut cons, env, elided: Elided::Free, object: STATIC, in_body: false, owner: v, depth: 0, at: (0, 0) };
        let regs = r.bind(def.ast, node, gen_ty, ty);
        // What could not be read has a number that no constraint knows.
        Some(Typed { ty, regs })
    }
}

impl Reader<'_, '_> {
    fn signature(&mut self, d: u32) -> Sig {
        let def = self.c.r.defs[d as usize];
        let around = self.c.around(d);
        for of in [around, d] {
            if of != 0 {
                for name in lifetime_names(self.c, of) {
                    let r = self.cons.fresh();
                    self.env.lives.push((name, r));
                    self.env.universal.push(r);
                }
            }
        }
        let list = self.c.t.list(&self.env.args);
        if matches!(def.kind, K::Struct | K::Variant) {
            // The constructor.
            let ret_ty = self.c.sig(d).ret;
            let ty = self.c.instantiate(ret_ty, list);
            let ret = self.regions.fresh(self.c, self.cons, ty);
            let n = self.c.fields(d).len();
            let params = (0..n).filter_map(|k| self.regions.field(self.c, &ret, d, k)).collect();
            return Sig { params, ret, universal: vec![], wheres: vec![], lives: vec![], around: vec![], args: vec![] };
        }
        let sig = self.c.sig(d);
        let ast = self.c.r.ast(def.ast);
        let l = ast.list(ast.nodes[def.node as usize].a).to_vec();
        let mut nodes = vec![];
        if def.kind == K::Fn {
            for &p in ast.list(l[2]) {
                let Some(p) = self.c.r.strip(def.ast, p) else { continue };
                let n = ast.nodes[p as usize];
                if n.kind != K::Variadic && ast.nodes[n.b as usize].kind != K::Variadic {
                    nodes.push(n);
                }
            }
        }
        let mut params = vec![];
        let mut by_self = None;
        let mut lost_self = false;
        for (k, &gen_ty) in sig.params.iter().enumerate() {
            let ty = self.c.instantiate(gen_ty, list);
            let Some(&n) = nodes.get(k) else {
                params.push(self.regions.fresh(self.c, self.cons, ty));
                continue;
            };
            let regs = if n.kind == K::SelfParam && n.b == 0 {
                match (n.a & 1 != 0, self.c.t.kind(gen_ty), self.c.t.kind(ty)) {
                    (true, Kind::Ref(_, g), Kind::Ref(_, a)) => {
                        // `&'a mut self`: the token is `self`.
                        let life = if n.a & 4 != 0 { n.tok - 1 - (n.a >> 1 & 1) } else { 0 };
                        let r = self.life(def.ast, life);
                        by_self = Some(r);
                        let mut regs = vec![r];
                        regs.extend(self.self_type(g, a));
                        regs
                    }
                    _ => self.self_type(gen_ty, ty),
                }
            } else {
                let regs = self.bind(def.ast, n.b, gen_ty, ty);
                // `self: &Self`
                if n.kind == K::SelfParam && matches!(self.c.t.kind(ty), Kind::Ref(..)) {
                    // Through an alias of the type, rustc does not see that this is `self`.
                    let written = ast.nodes[n.b as usize];
                    let is_self = matches!(written.kind, K::Ref | K::RefMut) && matches!(self.c.r.at(def.ast, written.a).to(), To::SelfType(_));
                    by_self = regs.first().copied().filter(|_| is_self);
                    lost_self = !is_self;
                }
                regs
            };
            params.push(Typed { ty, regs });
        }
        self.impl_bounds(def.ast, &nodes, &sig.params);
        let mut inputs = self.env.inputs.clone();
        inputs.sort_unstable();
        inputs.dedup();
        self.elided = match (by_self, &inputs[..]) {
            (Some(r), _) => Elided::Is(r),
            (None, &[r]) if !lost_self => Elided::Is(r),
            _ => Elided::Free,
        };
        let is_async = def.kind == K::Fn && l[5] & ftl_syntax::parse::qual::ASYNC != 0;
        let ty = self.c.instantiate(sig.ret, list);
        let ret = if is_async {
            // The future holds the parameters.
            let regs: Vec<Rv> = params.iter().flat_map(|p| p.regs.iter().copied()).collect();
            let mut t = self.regions.fresh(self.c, self.cons, ty);
            if t.regs.len() == regs.len() {
                t.regs = regs;
            }
            t
        } else if def.kind == K::Fn && l[3] != 0 {
            Typed { ty, regs: self.bind(def.ast, l[3], sig.ret, ty) }
        } else {
            self.regions.fresh(self.c, self.cons, ty)
        };
        let mut wheres = std::mem::take(&mut self.env.captures);
        for of in [around, d] {
            if of != 0 {
                self.wheres(of, &mut wheres);
            }
        }
        self.bounds(d);
        let mut header = vec![];
        if around != 0 && self.c.r.defs[around as usize].kind == K::Impl {
            let this = self.c.self_ty(around);
            let ty = self.c.instantiate(this, list);
            let regs = self.self_type(this, ty);
            header.push(Typed { ty, regs });
        }
        let lives = std::mem::take(&mut self.env.lives);
        let args = self.env.params.iter().flatten().cloned().collect();
        Sig { params, ret, universal: std::mem::take(&mut self.env.universal), wheres, lives, around: header, args }
    }

    /// `impl Trait + 'a` as the type of a parameter says `T: 'a` of the parameter that it stands for.
    fn impl_bounds(&mut self, a: u32, nodes: &[ftl_syntax::ast::Node], params: &[Ty]) {
        let ast = self.c.r.ast(a);
        for (n, &gen_ty) in nodes.iter().zip(params) {
            let Kind::Param(k, _) = self.c.t.kind(gen_ty) else { continue };
            if n.b == 0 || ast.nodes[n.b as usize].kind != K::ImplTrait {
                continue;
            }
            for &b in ast.list(ast.nodes[n.b as usize].a) {
                let b = ast.nodes[b as usize];
                if b.kind == K::Lifetime
                    && let Some(&ty) = self.env.args.get(k as usize)
                {
                    let short = self.named(a, b.tok);
                    let held = self.param(k as usize, ty);
                    self.env.captures.extend(held.into_iter().map(|r| (r, short)));
                }
            }
        }
    }

    /// What `'a: 'b` and `T: 'a` in the generics of an item say.
    fn wheres(&mut self, d: u32, out: &mut Vec<Where>) {
        let def = self.c.r.defs[d as usize];
        let x = generics_node(self.c, d);
        if x == 0 {
            return;
        }
        let ast = self.c.r.ast(def.ast);
        let n = ast.nodes[x as usize];
        // The subject, as a lifetime or the number of a parameter, and its bounds.
        let mut all: Vec<(Option<u32>, Option<usize>, u32)> = vec![];
        // `I::Target: 'static` is not about `I`.
        let param = |c: &Cx, x: u32| match c.r.at(def.ast, x).to() {
            _ if c.r.at(def.ast, x).rest() != 0 => None,
            To::Param(id) => match c.t.kind(*c.params.get(id as usize)?) {
                Kind::Param(k, _) => Some(k as usize),
                _ => None,
            },
            To::SelfType(t) if c.r.defs[t as usize].kind == K::Trait => Some(0),
            // `where Self::Name: 'a`
            _ => None,
        };
        for &p in ast.list(n.a) {
            let Some(p) = self.c.r.strip(def.ast, p) else { continue };
            let m = ast.nodes[p as usize];
            match m.kind {
                K::LifetimeParam if m.a != 0 => all.push((Some(m.tok), None, m.a)),
                K::TypeParam if m.a != 0 => all.push((None, param(self.c, p), m.a)),
                _ => {}
            }
        }
        for &w in ast.list(n.b) {
            let Some(w) = self.c.r.strip(def.ast, w) else { continue };
            let m = ast.nodes[w as usize];
            if m.kind != K::Where {
                continue;
            }
            let on = ast.nodes[m.a as usize];
            if on.kind == K::Lifetime {
                all.push((Some(on.tok), None, m.b));
            } else {
                all.push((None, param(self.c, m.a), m.b));
            }
        }
        for (life, k, bounds) in all {
            for &b in ast.list(bounds) {
                let b = ast.nodes[b as usize];
                if b.kind != K::Lifetime {
                    continue;
                }
                let short = self.life(def.ast, b.tok);
                if let Some(t) = life {
                    out.push((self.life(def.ast, t), short));
                } else if let Some(k) = k
                    && let Some(&ty) = self.env.args.get(k)
                {
                    out.extend(self.param(k, ty).into_iter().map(|r| (r, short)));
                }
            }
        }
    }

    /// The trait bounds of a function connect its arguments: `collect` gives what the items are only
    /// because there is an impl of `FromIterator`.
    fn bounds(&mut self, d: u32) {
        let bounds = self.c.bounds(d);
        let skip = [self.c.lang.sized, self.c.lang.copy, self.c.lang.fn_once, self.c.lang.call, self.c.lang.call_mut];
        for &(tr, list) in &bounds.traits {
            if skip.contains(&tr) || self.c.autos[tr as usize] {
                continue;
            }
            let gen_args = self.c.t.get(list).to_vec();
            let args = self.c.t.list(&self.env.args);
            let actual: Vec<Ty> = gen_args.iter().map(|&t| self.c.instantiate(t, args)).collect();
            if actual.iter().all(|&t| self.regions.count(self.c, t) == 0) {
                continue;
            }
            let typed: Vec<Typed> = gen_args.iter().zip(&actual).map(|(&g, &a)| Typed { ty: a, regs: self.unknown(g, a) }).collect();
            self.header(tr, &typed);
        }
    }

    /// Finds the impl of a trait for these types and connects its lifetimes with theirs. Returns it, with
    /// what is known inside of it.
    fn header(&mut self, tr: u32, args: &[Typed]) -> Option<(u32, Env)> {
        let tys: Vec<Ty> = args.iter().map(|a| a.ty).collect();
        let list = self.c.t.list(&tys);
        let Answer::Yes(Because::Impl(i, own)) = self.c.select(tr, list, 0, &mut vec![]) else { return None };
        let def = self.c.r.defs[i as usize];
        let ast = self.c.r.ast(def.ast);
        let l = ast.list(ast.nodes[def.node as usize].a);
        let (of_node, this_node) = (l[1], l[2]);
        let header = self.c.implementation(i);
        let mut env = Env { args: self.c.t.get(own).to_vec(), ..Env::default() };
        for name in lifetime_names(self.c, i) {
            env.lives.push((name, self.cons.fresh()));
        }
        let outer = std::mem::replace(&mut self.env, env);
        let elided = std::mem::replace(&mut self.elided, Elided::Free);
        let this = Typed { ty: args[0].ty, regs: self.bind(def.ast, this_node, header.this, args[0].ty) };
        self.regions.relate(self.c, self.cons, &this, &args[0], V::Inv, self.at);
        self.env.self_type = Some(this);
        if let Some((_, of)) = header.of {
            let of = self.c.t.get(of).to_vec();
            let written = self.type_args(def.ast, of_node);
            for (k, (&gen_ty, a)) in of.iter().zip(args).enumerate().skip(1) {
                let node = written.get(k - 1).copied().unwrap_or(0);
                let t = Typed { ty: a.ty, regs: self.bind(def.ast, node, gen_ty, a.ty) };
                self.regions.relate(self.c, self.cons, &t, a, V::Inv, self.at);
            }
        }
        let inner = std::mem::replace(&mut self.env, outer);
        self.elided = elided;
        Some((i, inner))
    }

    /// The type arguments that a path has at its end.
    fn type_args(&self, a: u32, x: u32) -> Vec<u32> {
        let ast = self.c.r.ast(a);
        if x == 0 || ast.nodes[x as usize].kind != K::Path {
            return vec![];
        }
        let Some(&seg) = ast.list(ast.nodes[x as usize].a).last() else { return vec![] };
        let seg = ast.nodes[seg as usize];
        let all = if seg.a == 0 { &[][..] } else { ast.list(seg.a) };
        all.iter().copied().filter(|&y| !matches!(ast.nodes[y as usize].kind, K::Lifetime | K::Assoc)).collect()
    }

    /// Whether a trait says `'static`, as `Any` does: then a trait object of it says so, too.
    fn is_static(&mut self, tr: u32, depth: u32) -> bool {
        self.regions.is_static(self.c, tr, depth)
    }
}

impl Regions {
    /// Whether the generics of a struct or enum ask for `'static`, as in `struct S<T: 'static>`.
    pub fn asks_static(&mut self, c: &mut Cx<'_>, d: u32) -> bool {
        says_static(c, d) || c.bounds(d).traits.clone().iter().any(|x| self.is_static(c, x.0, 0))
    }
    /// Whether a trait says `'static`, as `Any` does.
    pub fn is_static(&mut self, c: &mut Cx<'_>, tr: u32, depth: u32) -> bool {
        if c.r.defs[tr as usize].kind != K::Trait || depth > 4 {
            return false;
        }
        says_static(c, tr) || c.supertraits(tr).iter().any(|x| self.is_static(c, x.0, depth + 1))
    }
}

/// Whether the header of an item has `: 'static`, after its name or in its `where`.
fn says_static(c: &Cx<'_>, d: u32) -> bool {
    let def = c.r.defs[d as usize];
    let ast = c.r.ast(def.ast);
    let t = &ast.tokens;
    let from = ast.nodes[def.node as usize].tok as usize;
    (from + 1..t.len())
        .take_while(|&k| !matches!(t.kind[k], b'{' | b';' | EOF))
        .any(|k| t.kind[k] == LIFETIME && matches!(t.kind[k - 1], b':' | b'+') && c.r.s.names.get(t.data[k]) == "'static")
}
