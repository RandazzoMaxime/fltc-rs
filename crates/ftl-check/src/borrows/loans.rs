//! Uses of what is borrowed, and borrows that outlive what they are of: the borrow check of rustc (NLL).
//!
//! `facts` reads from the graph which region has to outlive which and what is borrowed, `live` where each
//! variable is still needed. A borrow lasts from where it is made while a variable that may hold it is needed,
//! and nothing may happen to what is borrowed meanwhile.

mod facts;
mod live;
mod report;
mod source;

use ftl_lower::Low;

use super::flow::Flow;
use crate::Problem;

pub fn check(low: &mut Low, f: &Flow, all: &[Flow], out: &mut Vec<Problem>) {
    // Constants have rules of their own about how long temporaries live.
    if low.c.r.defs[f.owner as usize].kind != ftl_syntax::Kind::Fn {
        return;
    }
    let facts = facts::Facts::of(low, f, all);
    let live = live::Live::of(f, &facts);
    report::check(low, f, &facts, &live, out);
}
