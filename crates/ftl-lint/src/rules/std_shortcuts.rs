//! `manual_string_new`, `manual_bits`, `manual_is_power_of_two`, `manual_is_ascii_check`, `box_default`,
//! `default_constructed_unit_structs` and `default_instead_of_iter_empty`: the library says it in one piece.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{At, Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint, parents};

static STRING_NEW: Lint = lint("clippy::manual_string_new", Group::Pedantic);
static BITS: Lint = lint("clippy::manual_bits", Group::Style);
static POWER_OF_TWO: Lint = lint("clippy::manual_is_power_of_two", Group::Complexity);
static ASCII: Lint = lint("clippy::manual_is_ascii_check", Group::Style);
static BOX_DEFAULT: Lint = lint("clippy::box_default", Group::Style);
static UNIT_DEFAULT: Lint = lint("clippy::default_constructed_unit_structs", Group::Complexity);
static ITER_EMPTY: Lint = lint("clippy::default_instead_of_iter_empty", Group::Style);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&STRING_NEW, &BITS, &POWER_OF_TWO, &ASCII, &BOX_DEFAULT, &UNIT_DEFAULT, &ITER_EMPTY],
    pass: Pass::Body(shortcuts),
}];

fn say(cx: &mut Cx, lint: &'static Lint, at: At, text: &str, help: &str) {
    cx.emit(lint, at, text, vec![(NOWHERE, format!("help: {help}"))]);
}

fn shortcuts(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        match &tree.exprs[k as usize].e {
            E::Call(..) => {
                let Some(at) = help::at(cx, tree, k) else { continue };
                let Some(call) = help::std_call(cx, tree, k) else { continue };
                let shape = help::node_kind(cx, tree, k);
                match (call.name, call.args.len()) {
                    ("to_string" | "to_owned" | "into" | "from" | "try_from", 1) if matches!(shape, K::Method | K::Call) => {
                        let arg = help::peel_refs(tree, call.args[0]);
                        let empty = matches!(&tree.exprs[arg as usize].e, E::Str(s) if s.is_empty()) && help::node_kind(cx, tree, arg) == K::Literal;
                        let mut made = tree.exprs[k as usize].ty;
                        if call.name == "try_from"
                            && let Kind::Adt(_, list) = cx.kind(made)
                        {
                            made = cx.low.c.t.get(list).first().copied().unwrap_or(made);
                        }
                        if empty && help::is_std(cx, made, "String") {
                            say(cx, &STRING_NEW, at, "empty String is being created manually", "consider using `String::new()`");
                        }
                    }
                    ("contains", 2) if shape == K::Method => contains(cx, tree, at, call.args[0], call.args[1]),
                    ("new", 1) if call.of == "Box" && shape == K::Call => {
                        let arg = call.args[0];
                        if box_default(cx, tree, k, arg, up.get_or_insert_with(|| parents(tree))) {
                            say(cx, &BOX_DEFAULT, at, "`Box::new(_)` of default value", "try `Box::default()`");
                        }
                    }
                    ("default", 0) if shape == K::Call => default(cx, tree, k, at),
                    _ => {}
                }
            }
            &E::Bin(K::Mul, a, b) => {
                let size = |cx: &mut Cx, x: Id| {
                    let c = help::std_call(cx, tree, x)?;
                    let E::Call(f, _) = tree.exprs[x as usize].e else { return None };
                    let Kind::FnDef(_, list) = cx.kind(tree.exprs[f as usize].ty) else { return None };
                    let t = cx.low.c.t.get(list).first().copied()?;
                    // The type has to be written.
                    let written = help::at(cx, tree, x).is_some_and(|at| help::snippet(cx, at).contains("::<"));
                    (c.name == "size_of" && c.args.is_empty() && written && matches!(cx.kind(t), Kind::Prim(3..=14))).then_some(())
                };
                let eight = |cx: &Cx, x: Id| help::int(tree, x) == Some(8) && help::at(cx, tree, x).is_some() && help::node_kind(cx, tree, x) == K::Literal;
                let found = size(cx, a).is_some() && eight(cx, b) || size(cx, b).is_some() && eight(cx, a);
                if found && help::msrv(cx, 1, 53) && let Some(at) = help::at(cx, tree, k) {
                    say(cx, &BITS, at, "usage of `size_of::<T>()` to obtain the size of `T` in bits", "consider using `T::BITS`");
                }
            }
            &E::Bin(K::Eq, a, b) => {
                let Some(at) = help::at(cx, tree, k) else { continue };
                if help::const_context(cx) && !help::msrv(cx, 1, 32) {
                    continue;
                }
                if power_of_two(cx, tree, a, b) || power_of_two(cx, tree, b, a) {
                    say(cx, &POWER_OF_TWO, at, "manually reimplementing `is_power_of_two`", "consider using `.is_power_of_two()`");
                }
            }
            E::Match(_, arms) => {
                let a = tree.spans[k as usize].0;
                let Some(call) = help::from_call(cx, a, "matches") else { continue };
                if arms.is_empty() {
                    continue;
                }
                if let Some(method) = pattern_class(tree, arms[0].0)
                    && help::msrv(cx, 1, 24)
                    && (!help::const_context(cx) || help::msrv(cx, 1, 47))
                {
                    say(cx, &ASCII, call, "manual check for common ascii range", &format!("try `.{method}()`"));
                }
            }
            _ => {}
        }
    }
}

/// `x.count_ones() == 1` or `x & (x - 1) == 0`.
fn power_of_two(cx: &mut Cx, tree: &Tree, x: Id, n: Id) -> bool {
    let unsigned = |cx: &Cx, x: Id| matches!(cx.kind(tree.exprs[x as usize].ty), Kind::Prim(9..=14));
    match help::int(tree, n) {
        Some(1) if help::at(cx, tree, x).is_some() && help::at(cx, tree, n).is_some() => help::std_call(cx, tree, x).is_some_and(|c| c.name == "count_ones" && c.args.len() == 1 && unsigned(cx, c.args[0])),
        Some(0) => {
            let E::Bin(K::BitAnd, a, b) = tree.exprs[x as usize].e else { return false };
            // What a macro wrote is left alone.
            let written = |x: Id| help::at(cx, tree, x).is_some();
            let one_less = |g: Id, s: Id| {
                written(g) && written(s) && matches!(tree.exprs[s as usize].e, E::Bin(K::Sub, l, r) if written(r) && help::same(tree, g, l) && help::int(tree, r) == Some(1))
            };
            one_less(a, b) && unsigned(cx, a) || one_less(b, a) && unsigned(cx, b)
        }
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Chars {
    Lower,
    Upper,
    Digit,
    LowerHex,
    UpperHex,
}

fn range(tree: &Tree, low: Id, high: Id) -> Option<Chars> {
    Some(match (help::int(tree, low)? as u8, help::int(tree, high)? as u8) {
        _ if help::int(tree, high)? > 127 => return None,
        (b'a', b'z') => Chars::Lower,
        (b'A', b'Z') => Chars::Upper,
        (b'0', b'9') => Chars::Digit,
        (b'a', b'f') => Chars::LowerHex,
        (b'A', b'F') => Chars::UpperHex,
        _ => return None,
    })
}

/// The method that asks what the pattern does.
fn pattern_class(tree: &Tree, p: Pid) -> Option<&'static str> {
    let one = |p: Pid| match tree.pats[p as usize].p {
        P::Range(Some(low), Some(high), true) => range(tree, low, high),
        _ => None,
    };
    match &tree.pats[p as usize].p {
        P::Or(pats) => {
            let all: Vec<Chars> = pats.iter().map(|&p| one(p)).collect::<Option<_>>()?;
            match all.len() {
                2 if all.contains(&Chars::Lower) && all.contains(&Chars::Upper) => Some("is_ascii_alphabetic"),
                3 if all.contains(&Chars::Digit) && all.contains(&Chars::LowerHex) && all.contains(&Chars::UpperHex) => Some("is_ascii_hexdigit"),
                _ => None,
            }
        }
        _ => match one(p)? {
            Chars::Lower => Some("is_ascii_lowercase"),
            Chars::Upper => Some("is_ascii_uppercase"),
            Chars::Digit => Some("is_ascii_digit"),
            _ => None,
        },
    }
}

/// `('a'..='z').contains(&c)`.
fn contains(cx: &mut Cx, tree: &Tree, at: At, receiver: Id, value: Id) {
    let receiver = help::peel_refs(tree, receiver);
    let (a, mut node) = tree.spans[receiver as usize];
    let ast = cx.ast(a);
    while ast.nodes[node as usize].kind == K::Paren {
        node = ast.nodes[node as usize].a;
    }
    let n = ast.nodes[node as usize];
    if n.kind != K::RangeInclusive || n.a == 0 || n.b == 0 || !help::msrv(cx, 1, 24) || help::const_context(cx) && !help::msrv(cx, 1, 47) {
        return;
    }
    let text = |x: u32| {
        let t = help::snippet(cx, (a, x));
        t.strip_prefix('b').unwrap_or(t)
    };
    let method = match (text(n.a), text(n.b)) {
        ("'a'", "'z'") => "is_ascii_lowercase",
        ("'A'", "'Z'") => "is_ascii_uppercase",
        ("'0'", "'9'") => "is_ascii_digit",
        _ => return,
    };
    let t = cx.peel(tree.exprs[value as usize].ty);
    if !matches!(cx.kind(t), Kind::Param(..)) {
        say(cx, &ASCII, at, "manual check for common ascii range", &format!("try `.{method}()`"));
    }
}

fn box_default(cx: &mut Cx, tree: &Tree, k: Id, arg: Id, up: &[Id]) -> bool {
    let Some(at) = help::at(cx, tree, arg) else {
        // `vec![]` where the type is given.
        let a = tree.spans[arg as usize].0;
        let vec = help::macro_call(cx, a).is_some_and(|c| help::call_text(cx, c).replace(' ', "") == "vec![]");
        return vec && given_type(cx, tree, k, up);
    };
    let Some(call) = help::std_call(cx, tree, arg) else { return false };
    if !call.args.is_empty() {
        return false;
    }
    if call.name == "default" && help::snippet(cx, at).starts_with("Default::default") {
        return true;
    }
    let empty = call.name == "default" || call.name == "new" && matches!(call.of, "String" | "Vec");
    empty && given_type(cx, tree, k, up)
}

/// Whether the type of `x` is said by what it is in, without `x`.
fn given_type(cx: &mut Cx, tree: &Tree, x: Id, up: &[Id]) -> bool {
    let p = up[x as usize];
    if p == Id::MAX {
        return false;
    }
    match &tree.exprs[p as usize].e {
        E::Block(stmts, _) => stmts.iter().any(|s| {
            matches!(s, Stmt::Let(pat, Some(v), _) if *v == x && tree.typed_lets.contains(pat)
                && tree.pat_spans.get(*pat as usize).is_some_and(|&at| {
                    let ast = cx.ast(at.0);
                    ast.nodes.iter().any(|n| n.kind == K::Let && ast.list(n.a)[0] == at.1 && ast.list(n.a)[1] != 0 && {
                        let ty = help::snippet(cx, (at.0, ast.list(n.a)[1]));
                        !ty.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "_") && !ty.contains("dyn ") && !ty.contains("impl ")
                    })
                }))
        }),
        E::Call(f, args) => {
            let (Some(d), Some(i)) = (cx.called(tree, *f), args.iter().position(|&y| y == x)) else { return false };
            cx.low.c.sig(d).params.get(i) == Some(&tree.exprs[x as usize].ty)
        }
        _ => false,
    }
}

fn default(cx: &mut Cx, tree: &Tree, k: Id, at: At) {
    let text = help::snippet(cx, at);
    let Some(written) = text.strip_suffix("()").and_then(|t| t.trim_end().strip_suffix("::default")) else { return };
    let Kind::Adt(d, _) = cx.kind(tree.exprs[k as usize].ty) else { return };
    // The last segment of the type as written, without its arguments.
    let head = written.split("::<").next().unwrap_or(written);
    let last = head.rsplit("::").next().unwrap_or("").split('<').next().unwrap_or("").trim_end_matches('>');
    if last != cx.name(d) && written != "Self" {
        return;
    }
    if help::is_std(cx, tree.exprs[k as usize].ty, "Empty") && written.contains("Empty") {
        say(cx, &ITER_EMPTY, at, "`std::iter::empty()` is the more idiomatic way", "try `std::iter::empty()`");
        return;
    }
    let def = cx.def(d);
    let unit = def.kind == K::Struct && def.node != 0 && cx.parts(d)[2] == 0;
    if (unit && !help::has_attr(cx, d, "non_exhaustive") || help::is_std(cx, tree.exprs[k as usize].ty, "PhantomData")) && help::node_kind(cx, tree, k) == K::Call {
        say(cx, &UNIT_DEFAULT, at, "use of `default` to create a unit struct", "remove this call to `default`");
    }
}
