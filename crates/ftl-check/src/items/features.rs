//! What is only there with `#![feature(..)]`. A crate that has any is left alone.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;

use super::Items;

impl Items<'_, '_> {
    /// Whether the crate asks for no feature at all.
    fn is_plain_crate(&self) -> bool {
        let s = self.low.c.r.s;
        !s.has_attribute(self.krate as usize, "feature")
    }

    /// Syntax and items that are experimental.
    pub(super) fn gated(&mut self, d: u32) {
        if !self.is_plain_crate() {
            return;
        }
        let def = self.low.c.r.defs[d as usize];
        let around = self.low.c.r.defs[def.parent as usize].kind;
        self.gated_attributes(d);
        let what = match def.kind {
            K::Trait => {
                let parts = self.parts(d);
                if parts[4] & qual::AUTO != 0 {
                    "auto traits are experimental and possibly buggy"
                } else if parts[3] == 0 {
                    "trait aliases are experimental"
                } else {
                    return;
                }
            }
            K::Impl if self.parts(d)[4] & qual::NEGATIVE != 0 => "negative impls are experimental",
            K::Fn if self.parts(d)[5] & qual::DEFAULT != 0 => "specialization is unstable",
            K::MacroDef => {
                let ast = self.low.c.r.ast(def.ast);
                let k = ast.nodes[def.node as usize].tok as usize;
                // `macro name`, not `macro_rules! name`.
                if k == 0 || ast.tokens.data[k - 1] != ftl_syntax::lex::kw::macro_ {
                    return;
                }
                "`macro` is experimental"
            }
            K::Const if self.generics_node(d) != 0 => "generic const items are experimental",
            K::TypeAlias => {
                let value = self.parts(d)[3];
                let ast = self.low.c.r.ast(def.ast);
                let is_impl_trait = value != 0 && ast.nodes[value as usize].kind == K::ImplTrait;
                let inherent = around == K::Impl && self.parts(def.parent)[1] == 0;
                if inherent {
                    "inherent associated types are unstable"
                } else if is_impl_trait {
                    "`impl Trait` in type aliases is unstable"
                } else if around == K::Trait && value != 0 {
                    "associated type defaults are unstable"
                } else if self.low.c.r.extern_blocks.iter().any(|b| (b.0..b.1).contains(&d)) {
                    "extern types are experimental"
                } else {
                    return;
                }
            }
            _ => return,
        };
        self.report("E0658", d, what);
    }

    /// Attributes that are for the compiler and its library.
    fn gated_attributes(&mut self, d: u32) {
        let def = self.low.c.r.defs[d as usize];
        if def.attrs == 0 {
            return;
        }
        let ast = self.low.c.r.ast(def.ast);
        for &x in ast.list(def.attrs) {
            let k = ast.nodes[x as usize].tok as usize + 1;
            if ast.tokens.kind[k] != ftl_syntax::lex::IDENT {
                continue;
            }
            let name = self.low.c.r.s.names.get(ast.tokens.data[k]);
            let internal = name.starts_with("rustc_") && !matches!(name, "rustc_on_unimplemented");
            let library = matches!(name, "lang" | "stable" | "unstable" | "linkage" | "fundamental" | "thread_local" | "marker" | "may_dangle");
            // What a macro of the library wrote may have these.
            if (internal || library) && self.is_written((def.ast, x)) {
                let text = format!("the `{name}` attribute is an experimental feature");
                self.problem("E0658", (def.ast, x), text);
            }
        }
    }

    /// Whether a place is in a file of the crate, not in what a macro made.
    fn is_written(&self, (a, _): (u32, u32)) -> bool {
        let s = self.low.c.r.s;
        s.crates[self.krate as usize].asts.start <= a && !s.inside.values().any(|&b| b == a)
    }

    /// Items of other crates, as named in signatures, that are unstable.
    pub(super) fn unstable(&mut self, at: crate::At, d: u32) {
        if self.is_plain_crate() && !self.low.c.is_stable(d, self.krate) && self.is_written(at) {
            let text = format!("use of unstable library feature for `{}`", self.name(d));
            self.problem("E0658", at, text);
        }
    }
}
