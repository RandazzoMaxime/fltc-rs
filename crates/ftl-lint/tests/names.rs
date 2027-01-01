//! Two rules of one name would each tell what they find.

/// Several rules share these, for different kinds of items.
const SHARED: [&str; 1] = ["dead_code"];

#[test]
fn every_lint_has_one_rule_file() {
    let mut seen = std::collections::BTreeMap::<&str, std::collections::BTreeSet<_>>::new();
    for l in ftl_lint::lints() {
        seen.entry(l.name).or_default().insert(std::ptr::from_ref(l));
    }
    println!("{} lints", seen.len());
    let twice: Vec<&&str> = seen.iter().filter(|s| s.1.len() > 1 && !SHARED.contains(s.0)).map(|s| s.0).collect();
    assert!(twice.is_empty(), "there twice: {twice:?}");
}

/// `UPDATE_DOCS=1` writes the list anew.
#[test]
fn the_list_is_up_to_date() {
    let all: std::collections::BTreeMap<&str, String> =
        ftl_lint::lints().map(|l| (l.name, format!("| `{}` | {:?} | {:?} |\n", l.name, l.group, l.level).to_lowercase())).collect();
    let text = format!(
        "# The {} lints of `cargo ftlr clippy`\n\nWritten by `crates/ftl-lint/tests/names.rs`.\n\n| Lint | Group | Level |\n|---|---|---|\n{}",
        all.len(),
        all.into_values().collect::<String>()
    );
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/clippy-rules.md");
    if std::env::var_os("UPDATE_DOCS").is_some() {
        std::fs::write(file, &text).unwrap();
    }
    assert!(std::fs::read_to_string(file).is_ok_and(|t| t == text), "docs/clippy-rules.md: UPDATE_DOCS=1 cargo test -p ftl-lint --test names");
}
