//! Types that do not fit, bounds that do not hold, and names that are not found.

use ftl_lower::Low;
use ftl_types::tree::Tree;

use crate::Problem;

pub fn body(low: &mut Low, _: u32, tree: &Tree, out: &mut Vec<Problem>) {
    let _ = low;
    // Without a code it is not sure that rustc would say the same.
    let sure = tree.problems.iter().filter(|p| !p.2.is_empty());
    out.extend(sure.map(|p| Problem::new(p.2, (p.0, p.1), p.3.to_string())));
}

/// What is told before types are looked at: files that cannot be parsed, macros that are not there, and names.
pub fn names(low: &mut Low, krate: u32, out: &mut Vec<Problem>) {
    let s = low.c.r.s;
    let before = out.len();
    for (k, a, x, what) in &s.wrong {
        if *k == krate {
            let at = if *a == u32::MAX { *x } else { s.token_at(*a, *x) };
            out.push(Problem::new("", (u32::MAX, at), what.clone()));
        }
    }
    // Where code is missing, names are too.
    if out.len() > before || !s.errors.is_empty() {
        return;
    }
    let r = &mut low.c.r;
    r.check_imports_of(Some(krate));
    let failed: Vec<&str> = r.wrong.iter().filter(|w| w.krate == krate && w.code == "E0432").map(|w| last_name(&w.what)).collect();
    for w in r.wrong.iter().filter(|w| w.krate == krate && !w.code.is_empty()) {
        // What an import does not give is not found where it is used, which rustc does not tell.
        if w.code == "E0432" || !failed.contains(&last_name(&w.what)) {
            let what = if w.code == "E0432" { format!("unresolved import: {}", w.what) } else { w.what.clone() };
            out.push(Problem::new(w.code, (u32::MAX, s.token_at(w.ast, w.tok)), what));
        }
    }
}
fn last_name(what: &str) -> &str {
    what.rsplit('`').nth(1).unwrap_or(what)
}
