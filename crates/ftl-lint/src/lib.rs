//! `cargo ftlr clippy`: the lints of clippy and rustc that we have, by an analysis of our own.
//!
//! A family of rules is a file in `src/rules` with a `RULES`; see `docs/clippy.md`. Rules read the trees and
//! change nothing. A rule that is not sure says nothing.
//!
//! What a run finds is kept by definition, as the errors of `check` are: after a change of a body only that body
//! is looked at again. What needs the whole crate (such as unused code) is in two steps: each definition leaves
//! facts, and `finish` reads those of all definitions of a crate.

pub mod attrs;
pub mod config;
mod cx;
pub mod docs;
pub mod exports;
pub mod expr;
pub mod exprs;
pub mod help;
mod levels;
pub mod macros;
pub mod syntax;

pub mod rules {
    include!(concat!(env!("OUT_DIR"), "/rules.rs"));
}

pub use config::{Config, Settings};
pub use cx::{Cx, Finding};

pub use levels::Level;

use ftl_lower::Low;
use ftl_types::tree::Tree;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Style,
    Complexity,
    Perf,
    Correctness,
    Suspicious,
    Pedantic,
    Restriction,
    Nursery,
    /// A lint of rustc, without `clippy::`.
    Rustc,
}

pub struct Lint {
    /// As in messages: `clippy::too_many_arguments`, `dead_code`.
    pub name: &'static str,
    pub group: Group,
    pub level: Level,
}

pub const fn lint(name: &'static str, group: Group) -> Lint {
    let level = match group {
        Group::Pedantic | Group::Restriction | Group::Nursery => Level::Allow,
        Group::Correctness => Level::Deny,
        _ => Level::Warn,
    };
    Lint { name, group, level }
}

/// What a rule looks at.
pub enum Pass {
    /// Each definition of the crate, with or without a body: signatures, types, attributes, syntax.
    Item(fn(&mut Cx)),
    /// The typed body of a function, constant or static.
    Body(fn(&mut Cx, &Tree)),
    /// The whole crate, from the facts that the others left.
    Finish(fn(&mut Cx, &[cx::Fact])),
}

pub struct Rule {
    pub lints: &'static [&'static Lint],
    pub pass: Pass,
}

fn all() -> impl Iterator<Item = &'static Rule> {
    rules::ALL.iter().flat_map(|r| r.iter())
}

/// All lints that we have, some of them more than once.
pub fn lints() -> impl Iterator<Item = &'static Lint> {
    all().flat_map(|r| r.lints).copied()
}

/// The lint of this name, if we have it.
pub fn known(name: &str) -> Option<&'static Lint> {
    all().flat_map(|r| r.lints).copied().find(|l| l.name == name)
}

/// Looks at a definition: its item passes, and with `tree` the passes over its body.
pub fn item(low: &mut Low, d: u32, settings: &Settings, out: &mut Vec<Finding>) {
    let mut cx = Cx::new(low, d, settings, out);
    for r in all() {
        if let Pass::Item(f) = r.pass {
            f(&mut cx);
        }
    }
}

pub fn body(low: &mut Low, d: u32, settings: &Settings, out: &mut Vec<Finding>) {
    let tree = low.c.tree(d);
    // Where a type is not known, what follows is noise.
    if !tree.problems.is_empty() || tree.spans.len() != tree.exprs.len() {
        // What is read there is not known.
        Cx::new(low, d, settings, out).fact("untyped".into());
        return;
    }
    let mut cx = Cx::new(low, d, settings, out);
    for r in all() {
        if let Pass::Body(f) = r.pass {
            f(&mut cx, &tree);
        }
    }
}

/// What needs all of a crate; `facts` are those of its definitions.
pub fn finish(low: &mut Low, krate: u32, facts: &[cx::Fact], settings: &Settings, out: &mut Vec<Finding>) {
    let root = low.c.r.roots[krate as usize];
    {
        let mut cx = Cx::new(low, root, settings, out);
        for r in all() {
            if let Pass::Finish(f) = r.pass {
                f(&mut cx, facts);
            }
        }
    }
    unfulfilled(low, root, facts, out);
}

/// `#[expect]` of a lint that we have, at which nothing was found.
fn unfulfilled(low: &mut Low, root: u32, facts: &[cx::Fact], out: &mut Vec<Finding>) {
    let of_finish: Vec<String> = out.iter().filter(|f| f.code == FACT).map(|f| f.text.clone()).collect();
    let fulfilled: std::collections::HashSet<&str> =
        facts.iter().map(|f| f.text.as_str()).chain(of_finish.iter().map(String::as_str)).filter_map(|t| t.strip_prefix("fulfilled ")).collect();
    let mut seen = std::collections::HashSet::new();
    for f in facts {
        let Some(place) = f.text.strip_prefix("expect ") else { continue };
        let Some((a, tok)) = place.split_once(' ').and_then(|(a, t)| Some((a.parse::<u32>().ok()?, t.parse::<u32>().ok()?))) else { continue };
        if !fulfilled.contains(place) && seen.insert((a, tok)) {
            out.push(Finding {
                code: "unfulfilled_lint_expectations",
                level: Level::Warn,
                at: (u32::MAX, low.c.r.s.token_at(a, tok)),
                text: "this lint expectation is unfulfilled".into(),
                notes: vec![(NOWHERE, "note: `#[warn(unfulfilled_lint_expectations)]` on by default".into())],
            });
        }
    }
    let _ = root;
}
pub use cx::{At, FACT, Fact, MethodOf, NOWHERE, around, parents};
