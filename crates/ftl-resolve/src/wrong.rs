//! The codes of rustc for names that are not found, or are not what they have to be.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{IDENT, kw};

use crate::walk::Rib;
use crate::{Res, Resolver, TYPE, To, VALUE};

/// An error with its place, for `ftl-check`.
#[derive(Clone)]
pub struct Wrong {
    pub krate: u32,
    pub ast: u32,
    pub tok: u32,
    /// Empty if it is not sure that rustc would say the same.
    pub code: &'static str,
    pub what: String,
}

/// What a path has to be where it is written.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Expect {
    #[default]
    Any,
    Trait,
    Struct,
    TupleStruct,
}

impl Resolver<'_> {
    pub(crate) fn error(&mut self, a: u32, tok: u32, code: &'static str, what: &str) {
        let (place, from) = self.s.place(a, tok);
        // A path may start with `::` or `<`.
        let kinds = &self.ast(a).tokens.kind;
        let tok = (tok as usize..kinds.len()).find(|&k| kinds[k] == IDENT).map_or(tok, |k| k as u32);
        let name = self.s.names.get(self.ast(a).tokens.data[tok as usize]);
        // Names are not brought to the normal form of Unicode, so one with letters that have more than one way to
        // be written may be there all the same.
        let forms = |c| matches!(c, '\u{c0}'..='\u{36f}' | '\u{1e00}'..='\u{1fff}' | '\u{2126}'..='\u{212b}');
        if what == "cannot find" && name.chars().any(forms) {
            return;
        }
        let what = format!("{what} `{name}`");
        self.errors.push(format!("{place}: {what}{from}"));
        let krate = self.scopes[self.scope as usize].krate;
        self.wrong.push(Wrong { krate, ast: a, tok, code, what });
    }
    /// For a path of one segment that is not found.
    pub(crate) fn why(&mut self, name: u32, space: u8, expect: Expect, ctx: u32) -> &'static str {
        if name == kw::Self_ {
            return "E0411";
        }
        if space == VALUE {
            return match expect {
                Expect::TupleStruct if self.name(name, TYPE, ctx) != Res::NONE => "E0532",
                Expect::TupleStruct => "E0531",
                _ => self.why_value(name, ctx),
            };
        }
        let value = self.name(name, VALUE, ctx) != Res::NONE;
        match expect {
            Expect::Trait => "E0405",
            Expect::Struct if value => "E0574",
            Expect::Struct => "E0422",
            _ if value => "E0573",
            _ => "E0425",
        }
    }
    pub(crate) fn why_value(&mut self, name: u32, ctx: u32) -> &'static str {
        if name == kw::self_ {
            return "E0424";
        }
        // A local or a parameter of an item around.
        for rib in self.ribs.iter().rev() {
            match *rib {
                Rib::Local(m, _, _) if m == name => return "E0434",
                Rib::Param(m, _, _) if m == name => return "E0401",
                _ => {}
            }
        }
        if self.name(name, TYPE, ctx) != Res::NONE { "E0423" } else { "E0425" }
    }
    /// For a last segment that a module or type does not have.
    pub(crate) fn why_member(&mut self, scope: u32, name: u32, space: u8, expect: Expect) -> &'static str {
        if self.member(scope, name, space, 0) != Res::NONE {
            return "E0603";
        }
        match expect {
            Expect::Trait => "E0405",
            Expect::Struct => "E0422",
            Expect::TupleStruct => "E0531",
            Expect::Any if space == VALUE => "E0425",
            Expect::Any => "E0425",
        }
    }
    /// Tells if a path that is found is not of the kind that it has to be.
    pub(crate) fn fits(&mut self, a: u32, tok: u32, r: Res, expect: Expect, space: u8) {
        let kind = match r.to() {
            To::Def(d) => self.defs[d as usize].kind,
            _ => return,
        };
        let is_trait = matches!(kind, K::Trait | K::TypeAlias);
        match expect {
            Expect::Trait if !is_trait => self.error(a, tok, "E0404", "expected a trait, found"),
            Expect::Any if space == TYPE && kind == K::Variant => self.error(a, tok, "E0573", "expected a type, found variant"),
            Expect::Any if space == VALUE && matches!(kind, K::Trait | K::Mod) => self.error(a, tok, "E0423", "expected a value, found"),
            _ => {}
        }
    }
}
