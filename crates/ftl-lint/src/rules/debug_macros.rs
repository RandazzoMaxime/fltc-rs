//! Macros that are left behind while writing, and those that stop the program.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::Tree;

use crate::macros::{self, Call};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static DBG: Lint = lint("clippy::dbg_macro", Group::Restriction);
static PANIC: Lint = lint("clippy::panic", Group::Restriction);
static TODO: Lint = lint("clippy::todo", Group::Restriction);
static UNIMPLEMENTED: Lint = lint("clippy::unimplemented", Group::Restriction);
static UNREACHABLE: Lint = lint("clippy::unreachable", Group::Restriction);
static IN_RESULT: Lint = lint("clippy::panic_in_result_fn", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&DBG, &PANIC, &TODO, &UNIMPLEMENTED, &UNREACHABLE, &IN_RESULT], pass: Pass::Body(left) }];

fn panics(c: &Call) -> bool {
    c.std("panic") || c.std("panic_2015") || c.std("panic_2021")
}

fn left(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let calls = macros::calls(cx, tree);
    if calls.is_empty() {
        return;
    }
    let mut test = None;
    let constant = matches!(cx.def(cx.d).kind, K::Const | K::Static);
    let mut stops = vec![];
    for c in &calls {
        if c.std("dbg") {
            if !(cx.settings.dbg_in_tests && *test.get_or_insert_with(|| cx.in_test())) {
                cx.emit(&DBG, c.at, "the `dbg!` macro is intended as a debugging tool", vec![(NOWHERE, "help: remove the invocation before committing it to a version control system".into())]);
            }
            continue;
        }
        if !c.outer {
            continue;
        }
        if panics(c) {
            if !constant && !(cx.settings.panic_in_tests && *test.get_or_insert_with(|| cx.in_test())) {
                cx.emit(&PANIC, c.at, "`panic` should not be present in production code", vec![]);
            }
        } else if c.std("todo") {
            cx.emit(&TODO, c.at, "`todo` should not be present in production code", vec![]);
        } else if c.std("unimplemented") {
            cx.emit(&UNIMPLEMENTED, c.at, "`unimplemented` should not be present in production code", vec![]);
        } else if c.std("unreachable") {
            cx.emit(&UNREACHABLE, c.at, "usage of the `unreachable!` macro", vec![]);
        }
        if !constant && (panics(c) || c.std("assert") || c.std("assert_eq") || c.std("assert_ne")) {
            stops.push(c.at);
        }
    }
    in_result(cx, tree, stops);
}

fn in_result(cx: &mut Cx, tree: &Tree, stops: Vec<(u32, u32)>) {
    let def = cx.def(cx.d);
    if stops.is_empty() || def.kind != K::Fn || cx.parts(cx.d)[5] & qual::ASYNC != 0 || !matches!(cx.adt(tree.ret), Some(("Result", "core"))) {
        return;
    }
    let parts = cx.parts(cx.d);
    let at = (def.ast, if parts[0] != 0 { parts[0] } else { def.node });
    let mut notes = vec![(
        NOWHERE,
        "help: `panic!()` or assertions should not be used in a function that returns `Result` as `Result` is expected to return an error instead of crashing".into(),
    )];
    notes.extend(stops.into_iter().map(|at| (at, "note: return Err() instead of panicking".into())));
    cx.emit(&IN_RESULT, at, "used `panic!()` or assertion in a function that returns `Result`", notes);
}
