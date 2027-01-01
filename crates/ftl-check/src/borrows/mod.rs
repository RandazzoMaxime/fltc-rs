//! Moves, borrows and lifetimes: what the borrow checker of rustc finds.
//!
//! - `flow` is a body as a graph of simple steps on places, like the MIR of rustc.
//! - `build` makes it from the tree of a body.
//! - `moves` finds uses of what is not there (any more), and changes of what may not change.
//! - `regions` gives the lifetimes in types, which the types of `ftl-types` leave out.
//! - `loans` finds what is used in spite of a borrow, and borrows that do not live long enough (NLL).

pub mod build;
pub mod flow;
pub mod loans;
pub mod moves;
pub mod regions;

use std::rc::Rc;

use ftl_lower::Low;
use ftl_types::tree::Tree;

use crate::Problem;

pub fn body(low: &mut Low, d: u32, tree: &Rc<Tree>, out: &mut Vec<Problem>) {
    // One for the body, and one for each closure in it.
    let flows = build::flows(low, d, tree);
    for f in &flows {
        moves::check(low, f, out);
        loans::check(low, f, &flows, out);
    }
}
