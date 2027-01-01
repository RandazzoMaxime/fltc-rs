//! `useless_format`, `drop_non_drop`, `forget_non_drop`, `min_max`, `infinite_iter`, `maybe_infinite_iter`,
//! `init_numbered_fields`, `legacy_numeric_constants`: what has no effect, or
//! not the one that it looks to have.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Show, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::{At, Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint, parents};

static FORMAT: Lint = lint("clippy::useless_format", Group::Complexity);
static DROP: Lint = lint("clippy::drop_non_drop", Group::Suspicious);
static FORGET: Lint = lint("clippy::forget_non_drop", Group::Suspicious);
static MIN_MAX: Lint = lint("clippy::min_max", Group::Correctness);
static INFINITE: Lint = lint("clippy::infinite_iter", Group::Correctness);
static MAYBE: Lint = lint("clippy::maybe_infinite_iter", Group::Pedantic);
static NUMBERED: Lint = lint("clippy::init_numbered_fields", Group::Style);
static LEGACY: Lint = lint("clippy::legacy_numeric_constants", Group::Style);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&FORMAT, &DROP, &FORGET, &MIN_MAX, &INFINITE, &MAYBE, &NUMBERED, &LEGACY],
    pass: Pass::Body(pointless),
}];

fn pointless(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    let mut told = std::collections::HashSet::new();
    for k in 0..tree.exprs.len() as Id {
        match &tree.exprs[k as usize].e {
            E::Format(format) => useless_format(cx, tree, k, format, &mut told),
            E::Call(..) => {
                let Some(at) = help::at(cx, tree, k) else { continue };
                let Some(call) = help::std_call(cx, tree, k) else { continue };
                match (call.of, call.name) {
                    ("", "drop" | "forget") if call.args.len() == 1 && cx.name(cx.parent(call.def)) == "mem" => {
                        let up = up.get_or_insert_with(|| parents(tree));
                        dropped(cx, tree, k, at, call.name, call.args[0], up)
                    }
                    _ => {}
                }
                if matches!(call.name, "min" | "max") && call.args.len() == 2 {
                    min_max(cx, tree, k, at);
                }
                if call.of == "Iterator" && help::node_kind(cx, tree, k) == K::Method {
                    let (name, args) = (call.name, call.args);
                    let found = match (name, args.len() - 1) {
                        ("count" | "max" | "min" | "sum" | "product", 0) | ("fold", 2) | ("for_each" | "partition" | "max_by" | "max_by_key" | "min_by" | "min_by_key", 1) => {
                            infinite(cx, tree, args[0])
                        }
                        ("find" | "rfind" | "position" | "rposition" | "any" | "all", 1) => Finite::Maybe.and(infinite(cx, tree, args[0])),
                        ("collect", 0) if cx.adt(tree.exprs[k as usize].ty).is_some_and(|a| matches!(a.0, "BinaryHeap" | "BTreeMap" | "BTreeSet" | "HashMap" | "HashSet" | "LinkedList" | "Vec" | "VecDeque")) => {
                            infinite(cx, tree, args[0])
                        }
                        _ => Finite::Yes,
                    };
                    match found {
                        Finite::No => cx.emit(&INFINITE, at, "infinite iteration detected", vec![]),
                        Finite::Maybe => cx.emit(&MAYBE, at, "possible infinite iteration detected", vec![]),
                        Finite::Yes => {}
                    }
                }
                if matches!(call.name, "max_value" | "min_value") && call.args.is_empty() && help::node_kind(cx, tree, k) == K::Call && is_integer(call.of) && help::msrv(cx, 1, 43) {
                    let constant = if call.name == "max_value" { "MAX" } else { "MIN" };
                    let notes = vec![(NOWHERE, format!("help: use the associated constant instead: `{}::{constant}`", call.of))];
                    cx.emit(&LEGACY, at, "usage of a legacy numeric method", notes);
                }
            }
            E::Const(d, _) => {
                let d = *d;
                let parent = cx.parent(d);
                let module = cx.name(parent);
                if cx.def(parent).kind == K::Mod && cx.crate_of(d) == "core" && (is_integer(module) || matches!(module, "f32" | "f64")) {
                    let Some(at) = help::at(cx, tree, k) else { continue };
                    if help::node_kind(cx, tree, k) == K::Path && help::msrv(cx, 1, 43) {
                        let notes = vec![(NOWHERE, format!("help: use the associated constant instead: `{module}::{}`", cx.name(d)))];
                        cx.emit(&LEGACY, at, "usage of a legacy numeric constant", notes);
                    }
                }
            }
            E::Adt(d, fields, None) => {
                let d = *d;
                let Some(at) = help::at(cx, tree, k) else { continue };
                if help::node_kind(cx, tree, k) != K::StructExpr || fields.is_empty() {
                    continue;
                }
                let text = help::snippet(cx, at);
                let Some((path, body)) = text.split_once('{') else { continue };
                // Through an alias, the tuple syntax is not there.
                let written = path.trim().rsplit("::").next().unwrap_or("").split('<').next().unwrap_or("");
                if !body.trim_start().starts_with(|c: char| c.is_ascii_digit()) || written != cx.name(d) && written != "Self" {
                    continue;
                }
                let effects = fields.iter().any(|f| help::any(cx, tree, f.1, &mut |x| matches!(tree.exprs[x as usize].e, E::Call(..) | E::CallTrait(..) | E::Assign(..) | E::AssignOp(..))));
                let sorted = fields.windows(2).all(|w| w[0].0 <= w[1].0);
                if !effects || sorted {
                    cx.emit(&NUMBERED, at, "used a field initializer for a tuple struct", vec![(NOWHERE, "help: use tuple initialization".into())]);
                }
            }
            _ => {}
        }
    }
}

fn is_integer(name: &str) -> bool {
    matches!(name, "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize")
}

fn useless_format(cx: &mut Cx, tree: &Tree, k: Id, format: &ftl_types::tree::Format, told: &mut std::collections::HashSet<At>) {
    // The `format!` that it is from, which may be in the arguments of another macro.
    let Some(call) = help::from_call(cx, tree.spans[k as usize].0, "format") else { return };
    let Some((_, inside)) = help::call_text(cx, call).split_once('!') else { return };
    let inside = inside.trim_start_matches(['(', '[', '{', ' ', '\n']);
    let raw = inside.trim_start_matches('r').trim_start_matches('#');
    let Some(literal) = raw.strip_prefix('"').and_then(|t| t.split_once('"')).map(|t| t.0) else { return };
    let plain = literal.replace("{{", "").replace("}}", "");
    let instead = match format.args[..] {
        [] if !plain.contains('{') => {
            if literal.is_empty() { "String::new()" } else { "`.to_string()`" }
        }
        [value] if plain.starts_with('{') && plain.ends_with('}') && !plain.contains(':') && plain.matches('{').count() == 1 && literal == plain => {
            let t = cx.peel(tree.exprs[value as usize].ty);
            let text = matches!(cx.kind(t), Kind::Prim(2)) || help::is_std(cx, t, "String");
            if !text || !matches!(format.uses[..], [(_, Show::Display)]) {
                return;
            }
            "`.to_string()`"
        }
        _ => return,
    };
    if told.insert(call) {
        let notes = vec![(NOWHERE, format!("help: consider using {instead}"))];
        cx.emit(&FORMAT, call, "useless use of `format!`", notes);
    }
}

/// Whether there is a type parameter in `t`, which may or may not be dropped.
fn generic(cx: &Cx, t: Ty) -> bool {
    match cx.kind(t) {
        Kind::Param(..) | Kind::Assoc(..) | Kind::Opaque(..) | Kind::Dyn(..) | Kind::Closure(..) => true,
        Kind::Array(t, _) | Kind::Slice(t) => generic(cx, t),
        Kind::Tuple(l) | Kind::Adt(_, l) => cx.low.c.t.get(l).iter().any(|&t| generic(cx, t)),
        _ => false,
    }
}

fn dropped(cx: &mut Cx, tree: &Tree, k: Id, at: At, name: &str, arg: Id, up: &[Id]) {
    let t = tree.exprs[arg as usize].ty;
    if matches!(cx.kind(t), Kind::Ref(..)) || help::is_std(cx, t, "ManuallyDrop") || generic(cx, t) {
        return;
    }
    let copy = cx.low.c.lang.copy;
    let in_arm = name == "drop"
        && matches!(tree.exprs[arg as usize].e, E::Call(..))
        && up[k as usize] != Id::MAX
        && matches!(&tree.exprs[up[k as usize] as usize].e, E::Match(_, arms) if arms.iter().any(|a| a.2 == k));
    if cx.low.holds(copy, t) && !in_arm || cx.low.needs_drop(t) {
        return;
    }
    if name == "forget" {
        let text = "call to `std::mem::forget` with a value that does not implement `Drop`. Forgetting such a type is the same as dropping it";
        cx.emit(&FORGET, at, text, vec![]);
        return;
    }
    // What has to be used is dropped to say so.
    let must = |cx: &Cx, d: u32| help::has_attr(cx, d, "must_use");
    let typed = matches!(cx.kind(t), Kind::Adt(d, _) if must(cx, d));
    let called = matches!(&tree.exprs[arg as usize].e, E::Call(f, _) if cx.called(tree, *f).is_some_and(|d| must(cx, d)));
    if in_arm || typed || called {
        return;
    }
    let text = "call to `std::mem::drop` with a value that does not implement `Drop`. Dropping such a type only extends its contained lifetimes";
    cx.emit(&DROP, at, text, vec![]);
}

/// `x.max(1)`, `cmp::min(x, "a")`: whether it is `max`, the constant and the other.
fn bound(cx: &mut Cx, tree: &Tree, x: Id) -> Option<(bool, Id, Id)> {
    let call = help::std_call(cx, tree, x)?;
    if !matches!(call.name, "min" | "max") || call.args.len() != 2 || !matches!(call.of, "" | "Ord" | "f32" | "f64") {
        return None;
    }
    let (a, b) = (call.args[0], call.args[1]);
    let constant = |mut x: Id| {
        if let E::Neg(y) = tree.exprs[x as usize].e {
            x = y;
        }
        matches!(tree.exprs[help::peel_refs(tree, x) as usize].e, E::Int(_) | E::Float(_) | E::Str(_))
    };
    let max = call.name == "max";
    match (constant(a), constant(b)) {
        (true, false) => Some((max, a, b)),
        (false, true) => Some((max, b, a)),
        _ => None,
    }
}

fn order(tree: &Tree, a: Id, b: Id) -> Option<std::cmp::Ordering> {
    let number = |x: Id| -> Option<f64> {
        let (x, sign) = match tree.exprs[x as usize].e {
            E::Neg(y) => (y, -1.0),
            _ => (x, 1.0),
        };
        match &tree.exprs[x as usize].e {
            E::Int(n) => Some(sign * n.get() as f64),
            E::Float(d) => d.replace('_', "").trim_end_matches("f32").trim_end_matches("f64").parse::<f64>().ok().map(|v| sign * v),
            _ => None,
        }
    };
    match (&tree.exprs[help::peel_refs(tree, a) as usize].e, &tree.exprs[help::peel_refs(tree, b) as usize].e) {
        (E::Str(x), E::Str(y)) => Some(x.cmp(y)),
        _ => number(a)?.partial_cmp(&number(b)?),
    }
}

fn min_max(cx: &mut Cx, tree: &Tree, k: Id, at: At) {
    let Some((outer, outer_c, rest)) = bound(cx, tree, k) else { return };
    let Some((inner, inner_c, _)) = bound(cx, tree, rest) else { return };
    let constant = order(tree, outer_c, inner_c).is_some_and(|o| if outer { o.is_ge() } else { o.is_le() });
    if outer != inner && constant {
        cx.emit(&MIN_MAX, at, "this `min`/`max` combination leads to constant result", vec![]);
    }
}

/// Whether an iteration ends.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Finite {
    Yes,
    Maybe,
    No,
}

impl Finite {
    fn and(self, other: Finite) -> Finite {
        self.min(other)
    }
}

fn infinite(cx: &mut Cx, tree: &Tree, x: Id) -> Finite {
    match &tree.exprs[x as usize].e {
        E::Ref(_, y) | E::Coerce(y) => infinite(cx, tree, *y),
        E::Block(_, Some(end)) => infinite(cx, tree, *end),
        E::Adt(d, ..) => {
            if cx.name(*d) == "RangeFrom" { Finite::No } else { Finite::Yes }
        }
        E::Call(..) => {
            let Some(call) = help::std_call(cx, tree, x) else { return Finite::Yes };
            if call.name == "into_iter" {
                return infinite(cx, tree, call.args[0]);
            }
            if call.name == "repeat" && cx.name(cx.parent(call.def)).starts_with("repeat") {
                return Finite::No;
            }
            if call.of != "Iterator" || call.args.is_empty() {
                return Finite::Yes;
            }
            let args = call.args;
            match (call.name, args.len() - 1) {
                ("zip", 1) => infinite(cx, tree, args[0]).and(infinite(cx, tree, args[1])),
                ("chain", 1) => infinite(cx, tree, args[0]).max(infinite(cx, tree, args[1])),
                ("cycle", 0) => Finite::No,
                ("map" | "skip" | "filter" | "filter_map" | "flat_map" | "peekable", 1) | ("by_ref" | "cloned" | "rev" | "inspect" | "enumerate" | "fuse" | "unzip" | "skip_while", 0) => {
                    infinite(cx, tree, args[0])
                }
                ("take_while", 1) | ("scan", 2) => infinite(cx, tree, args[0]).and(Finite::Maybe),
                _ => Finite::Yes,
            }
        }
        _ => Finite::Yes,
    }
}
