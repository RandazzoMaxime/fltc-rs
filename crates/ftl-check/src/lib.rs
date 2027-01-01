//! What rustc refuses and code generation does not have to know: `cargo ftlr check`.
//!
//! Each check is a module with one function for a body, or for the items of a crate. They read the trees of
//! `ftl-types` and change nothing. The codes are those of rustc, whose own tests of errors tell how much is found
//! (`tools/check_ui.py`). A check that does not understand something says nothing: a correct program is never refused.

pub mod arity;
pub mod borrows;
pub mod items;
pub mod patterns;
pub mod privacy;
pub mod safety;
pub mod types;

use std::rc::Rc;

use ftl_lower::Low;
use ftl_types::tree::Tree;

/// Where something was written: tree and node, or `u32::MAX` and a place in the text.
pub type At = (u32, u32);

#[derive(Clone, Debug)]
pub struct Problem {
    /// As in `E0382`; empty for an error that has none.
    pub code: &'static str,
    pub at: At,
    pub text: String,
    /// Other places that have to do with it, and what is there.
    pub notes: Vec<(At, String)>,
}

impl Problem {
    pub fn new(code: &'static str, at: At, text: impl Into<String>) -> Problem {
        Problem { code, at, text: text.into(), notes: vec![] }
    }
    pub fn note(mut self, at: At, text: impl Into<String>) -> Problem {
        self.notes.push((at, text.into()));
        self
    }
}

/// Checks the body of a function, constant or static. `Cx::spans` has to be set since before it was typed.
pub fn body(low: &mut Low, d: u32, out: &mut Vec<Problem>) {
    // Answers about traits are kept, and hold for what this crate sees.
    (low.c.i.krate, low.c.i.made) = (low.c.r.defs[d as usize].krate, 0);
    let tree: Rc<Tree> = low.c.tree(d);
    let before = out.len();
    types::body(low, d, &tree, out);
    if !tree.problems.is_empty() {
        // Where a type is not known, the others would only see what follows from it.
        return;
    }
    patterns::body(low, d, &tree, out);
    privacy::body(low, d, &tree, out);
    safety::body(low, d, &tree, out);
    if out.len() == before {
        borrows::body(low, d, &tree, out);
    }
}

/// Checks what is outside of bodies in a crate.
pub fn items(low: &mut Low, krate: u32, out: &mut Vec<Problem>) {
    (low.c.i.krate, low.c.i.made) = (krate, 0);
    types::names(low, krate, out);
    arity::krate(low, krate, out);
    items::krate(low, krate, out);
    privacy::krate(low, krate, out);
}
