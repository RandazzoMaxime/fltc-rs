//! `match_same_arms`: arms that give the same, and may be one arm.

use ftl_syntax::ast::Id as Node;
use ftl_types::tree::{E, Id, P, Pid, Tree};
use ftl_types::ty::Ty;

use crate::expr::{self, without_deref, written_match};
use crate::rules::names::is_item;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static SAME_ARMS: Lint = lint("clippy::match_same_arms", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&SAME_ARMS], pass: Pass::Body(same_arms) }];

/// The code without blanks and comments; strings are kept as they are.
fn squeezed(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    let mut string = false;
    let mut blank = false;
    while let Some(c) = chars.next() {
        if string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('/')) => {
                blank = true;
                chars.by_ref().find(|&c| c == '\n');
            }
            ('/', Some('*')) => {
                blank = true;
                chars.next();
                let mut last = ' ';
                chars.by_ref().find(|&c| std::mem::replace(&mut last, c) == '*' && c == '/');
            }
            _ if c.is_whitespace() => blank = true,
            _ => {
                let word = |c: char| c.is_alphanumeric() || c == '_';
                if blank && word(c) && out.ends_with(word) {
                    out.push(' ');
                }
                blank = false;
                string = c == '"' && !out.ends_with('\'');
                out.push(c);
            }
        }
    }
    out
}

/// Guard and body of each arm as written. A node ends before the arguments of a macro call that it ends with,
/// so the text goes up to the next arm, or to the brace that closes the `match`.
fn code_of(cx: &Cx, a: u32, arms: &[(Node, Node, Node)]) -> Vec<(String, String)> {
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let text = &cx.low.c.r.s.text;
    let first = |x: Node| syntax::first_token(ast, x) as usize;
    let end = |k: usize| {
        let body = arms[k].2;
        if let Some(next) = arms.get(k + 1) {
            // Not into the attributes of the next arm.
            let mut x = first(body);
            while x < first(next.0) && !(t.kind[x] == b'#' && matches!(t.kind[x - 1], b',' | b'}')) {
                x = if matches!(t.kind[x], b'(' | b'[' | b'{') { t.data[x] as usize + 1 } else { x + 1 };
            }
            return x.min(first(next.0));
        }
        let mut x = first(body);
        while x < t.kind.len() && t.kind[x] != b'}' {
            x = if matches!(t.kind[x], b'(' | b'[' | b'{') { t.data[x] as usize + 1 } else { x + 1 };
        }
        x
    };
    let between = |from: usize, to: usize| {
        let (Some(&from), Some(&to)) = (t.start.get(from), t.start.get(to)) else { return String::new() };
        squeezed(text.get(from as usize..to as usize).unwrap_or("")).trim_end_matches(',').to_string()
    };
    (0..arms.len())
        .map(|k| {
            let (_, guard, body) = arms[k];
            let guard = if guard == 0 { String::new() } else { between(first(guard), first(body)) };
            (guard, between(first(body), end(k)))
        })
        .collect()
}

/// The locals that a pattern binds: name and type.
fn bindings(cx: &Cx, tree: &Tree, p: Pid, out: &mut Vec<(String, Ty)>) {
    let go = |q: Pid, out: &mut Vec<(String, Ty)>| bindings(cx, tree, q, out);
    match tree.pats[p as usize].p {
        P::Bind(l, _, sub) => {
            let (a, node) = tree.pat_spans[p as usize];
            let tok = cx.ast(a).nodes[node as usize].tok;
            let ty = tree.locals.iter().find(|x| x.0 == l).map_or(tree.pats[p as usize].ty, |x| x.1);
            out.push((cx.text_or(a, tok).to_string(), ty));
            sub.into_iter().for_each(|q| go(q, out));
        }
        P::Adt(_, ref fields) | P::Tuple(ref fields) => fields.iter().for_each(|f| go(f.1, out)),
        P::Slice(ref a, b, ref c) => a.iter().chain(b.iter()).chain(c).for_each(|&q| go(q, out)),
        // The alternatives bind the same.
        P::Or(ref l) => l.first().into_iter().for_each(|&q| go(q, out)),
        P::Deref(q) => go(q, out),
        _ => {}
    }
}

fn number(tree: &Tree, x: Option<Id>) -> Option<u128> {
    match tree.exprs[x? as usize].e {
        E::Int(n) => Some(n.get()),
        _ => None,
    }
}

/// Whether a value may be matched by both patterns.
fn overlap(tree: &Tree, a: Pid, b: Pid) -> bool {
    let (a, b) = (without_deref(tree, a), without_deref(tree, b));
    let all = |x: &[(u32, Pid)], y: &[(u32, Pid)]| x.iter().all(|f| y.iter().find(|g| g.0 == f.0).is_none_or(|g| overlap(tree, f.1, g.1)));
    let value = |x: Id| &tree.exprs[x as usize].e;
    match (&tree.pats[a as usize].p, &tree.pats[b as usize].p) {
        (&P::Bind(_, _, Some(q)), _) => overlap(tree, q, b),
        (_, &P::Bind(_, _, Some(q))) => overlap(tree, a, q),
        (P::Wild | P::Bind(..), _) | (_, P::Wild | P::Bind(..)) => true,
        (P::Or(l), _) => l.iter().any(|&q| overlap(tree, q, b)),
        (_, P::Or(l)) => l.iter().any(|&q| overlap(tree, a, q)),
        (P::Adt(c, x), P::Adt(d, y)) => c == d && all(x, y),
        (P::Tuple(x), P::Tuple(y)) => all(x, y),
        (&P::Value(x), &P::Value(y)) => match (value(x), value(y)) {
            (E::Int(m), E::Int(n)) => m.get() == n.get(),
            (E::Str(m), E::Str(n)) | (E::Bytes(m), E::Bytes(n)) => m == n,
            (E::Const(m, _), E::Const(n, _)) => m == n,
            _ => true,
        },
        (&P::Range(low, high, inclusive), &P::Value(x)) | (&P::Value(x), &P::Range(low, high, inclusive)) => {
            let Some(x) = number(tree, Some(x)) else { return true };
            // Negative numbers are not compared.
            if low.is_some() && number(tree, low).is_none() || high.is_some() && number(tree, high).is_none() {
                return true;
            }
            number(tree, low).is_none_or(|l| x >= l) && number(tree, high).is_none_or(|h| x < h || inclusive && x == h)
        }
        (&P::Range(a_low, a_high, a_in), &P::Range(b_low, b_high, b_in)) => {
            let below = |high: Option<Id>, inclusive: bool, low: Option<Id>| match (number(tree, high), number(tree, low)) {
                (Some(h), Some(l)) => h < l || !inclusive && h == l,
                _ => false,
            };
            !below(a_high, a_in, b_low) && !below(b_high, b_in, a_low)
        }
        (P::Slice(x, None, _), P::Slice(y, None, _)) => x.len() == y.len() && x.iter().zip(y).all(|(&x, &y)| overlap(tree, x, y)),
        _ => true,
    }
}

fn wildcard(tree: &Tree, p: Pid) -> bool {
    match tree.pats[without_deref(tree, p) as usize].p {
        P::Wild => true,
        P::Or(ref l) => l.last().is_some_and(|&q| wildcard(tree, q)),
        _ => false,
    }
}

fn declares(cx: &Cx, a: u32, x: Node) -> bool {
    let ast = cx.ast(a);
    let mut found = false;
    syntax::walk(ast, x, &mut |y| {
        let k = ast.nodes[y as usize].kind;
        found |= is_item(k) || matches!(k, ftl_syntax::Kind::Use | ftl_syntax::Kind::Closure);
        !found
    });
    found
}

/// `true` for some patterns and `false` for all others, which is `matches!`.
fn boolean_match(tree: &Tree, arms: &[(Pid, Option<Id>, Id)], code: &[(String, String)]) -> bool {
    let value = |k: usize| matches!(code[k].1.as_str(), "true" | "false").then(|| &code[k].1);
    let Some((last, others)) = arms.split_last() else { return false };
    let Some(other) = value(others.len()) else { return false };
    !others.is_empty() && wildcard(tree, last.0) && (0..others.len()).all(|k| value(k).is_some_and(|v| v != other))
}

fn same_arms(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let Some(w) = written_match(cx, tree, k) else { continue };
        let E::Match(_, ref arms) = tree.exprs[k as usize].e else { continue };
        let a = w.at.0;
        if !cx.wants(&SAME_ARMS, w.at) {
            continue;
        }
        // `match_like_matches_macro` speaks instead.
        if boolean_match(tree, arms, &code_of(cx, a, &w.arms)) && cx.msrv_is(1, 42) {
            continue;
        }
        let code = code_of(cx, a, &w.arms);
        // Items and closures are never the same twice, and clippy does not compare `todo!()`
        // or chains of `let`s.
        let alone: Vec<bool> = w.arms.iter().zip(&code).map(|(arm, code)| declares(cx, a, arm.2) || arm.1 != 0 && declares(cx, a, arm.1) || code.1.contains("todo!") || code.1.contains("if let") && code.1.contains("&&")).collect();
        // The first arm that a pattern cannot be moved behind, and before.
        let n = arms.len();
        let forwards: Vec<usize> = (0..n).map(|i| (i + 1..n).find(|&j| overlap(tree, arms[i].0, arms[j].0)).unwrap_or(n)).collect();
        let backwards: Vec<usize> = (0..n)
            .map(|i| (0..i).rev().skip_while(|&j| forwards[j] > i).find(|&j| forwards[j] == i || overlap(tree, arms[i].0, arms[j].0)).unwrap_or(0))
            .collect();
        let bound: Vec<Vec<(String, Ty)>> = arms
            .iter()
            .map(|arm| {
                let mut out = vec![];
                bindings(cx, tree, arm.0, &mut out);
                out.sort_by(|x, y| x.0.cmp(&y.0));
                out
            })
            .collect();
        // What is bound has to be used, by the same names, in the guard and in the body.
        let reads = |code: &str, name: &str| code.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '{').any(|word| word.trim_start_matches('{') == name);
        let used = |i: usize| bound[i].iter().all(|b| reads(&code[i].1, &b.0) && (code[i].0.is_empty() || reads(&code[i].0, &b.0)));
        let mut grouped = vec![false; n];
        for i in 0..n {
            if grouped[i] {
                continue;
            }
            let mut group = vec![i];
            for j in i + 1..n {
                if !grouped[j] && !(backwards[j] > i && forwards[i] < j) && !alone[i] && code[i] == code[j] && bound[i] == bound[j] && used(i) && used(j) {
                    grouped[j] = true;
                    group.push(j);
                }
            }
            if group.len() < 2 {
                continue;
            }
            // An arm that turns the lint off is left out, and the others still count.
            group.retain(|&g| !cx.suppresses(&SAME_ARMS, (a, w.arms[g].0)));
            if let [first, .., last] = group[..] {
                // clippy labels a wildcard arm at the end, which makes it the place of the message.
                let shown = if wildcard(tree, arms[last].0) { last } else { first };
                let help = "help: if this is unintentional make the arms return different values";
                cx.emit(&SAME_ARMS, (a, w.arms[shown].0), "these match arms have identical bodies", vec![(NOWHERE, help.into())]);
            }
        }
    }
}
