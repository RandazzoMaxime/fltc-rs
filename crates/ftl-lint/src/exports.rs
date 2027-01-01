//! Which items other crates can see: those that they can name (`Resolver::exported`), and their methods,
//! variants and members.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ftl_syntax::Kind as K;

use crate::{Cx, Fact};

pub struct Exports {
    named: Rc<HashSet<u32>>,
    /// A program exports nothing.
    program: bool,
    known: HashMap<u32, bool>,
}

impl Exports {
    pub fn new(cx: &mut Cx, _facts: &[Fact]) -> Exports {
        let root = cx.low.c.r.roots[cx.krate() as usize];
        let program = cx.defs().any(|d| cx.def(d).parent == root && cx.def(d).kind == K::Fn && cx.name(d) == "main");
        let named = cx.low.c.r.exported(cx.krate());
        Exports { named, program, known: HashMap::new() }
    }

    /// As if a program exported what is `pub`, which clippy judges some lints by.
    pub fn as_library(mut self) -> Exports {
        self.program = false;
        self
    }

    pub fn program(&self) -> bool {
        self.program
    }

    /// The node of the visibility of an item, where it has one.
    pub fn visibility(cx: &Cx, d: u32) -> u32 {
        let def = cx.def(d);
        match def.kind {
            K::Fn | K::Struct | K::Union | K::Enum | K::Trait | K::TypeAlias | K::Const | K::Static | K::Mod => cx.parts(d)[0],
            _ => 0,
        }
    }

    /// Plain `pub`, or what takes the visibility of what it is in.
    pub fn is_public(cx: &Cx, d: u32) -> bool {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        if def.kind == K::Variant || parent.kind == K::Trait {
            return true;
        }
        let v = Exports::visibility(cx, d);
        v != 0 && cx.ast(def.ast).nodes[v as usize].a == 0
    }

    /// `pub` all the way to the root, without looking for `pub use`: it may miss some, never the reverse.
    pub fn by_path(cx: &mut Cx, mut d: u32) -> bool {
        let root = cx.low.c.r.roots[cx.def(d).krate as usize];
        while d != root {
            let def = cx.def(d);
            let parent = cx.def(def.parent);
            let in_impl = parent.kind == K::Impl;
            if !(in_impl && cx.parts(def.parent)[1] != 0 || Exports::is_public(cx, d)) {
                return false;
            }
            d = if in_impl {
                let this = cx.low.c.implementation(def.parent).this;
                match cx.kind(cx.peel(this)) {
                    ftl_types::ty::Kind::Adt(t, _) if cx.def(t).krate == def.krate => t,
                    _ => return true,
                }
            } else {
                def.parent
            };
        }
        true
    }

    pub fn has(&mut self, cx: &mut Cx, d: u32) -> bool {
        if self.program {
            return false;
        }
        if cx.low.c.r.roots[cx.def(d).krate as usize] == d {
            return true;
        }
        if let Some(&known) = self.known.get(&d) {
            return known;
        }
        self.known.insert(d, false);
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        let found = if parent.kind == K::Impl {
            // A method of a type that is exported; those of a trait come with the trait.
            let of = cx.low.c.implementation(def.parent);
            let (this, of_trait) = (of.this, of.of.map(|t| t.0));
            let public = match of_trait {
                Some(t) => cx.def(t).krate != def.krate || self.has(cx, t),
                None => Exports::is_public(cx, d),
            };
            public
                && match cx.kind(cx.peel(this)) {
                    ftl_types::ty::Kind::Adt(t, _) if cx.def(t).krate == def.krate => self.has(cx, t),
                    _ => true,
                }
        } else if matches!(parent.kind, K::Trait | K::Enum) {
            self.has(cx, def.parent)
        } else {
            self.named.contains(&d)
        };
        self.known.insert(d, found);
        found
    }
}
