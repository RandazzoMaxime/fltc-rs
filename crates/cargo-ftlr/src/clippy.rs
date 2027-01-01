//! What `cargo ftlr clippy` adds to `check`: which crates are linted, and with which flags and settings. The
//! lints are in `ftl-lint`, which the compiler runs.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::json::{list, member, text};
use crate::unit::Note;
use crate::{check::Asked, fail};

/// In place of a `rust-version`: no lints of clippy.
pub const RUSTC_ONLY: &str = "rustc";

pub struct Clippy {
    /// Those after `--`: the level and the lint.
    pub flags: Vec<(&'static str, String)>,
    pub no_deps: bool,
}

/// The flags of levels among the arguments of rustc, in order.
fn flags<'a>(args: impl IntoIterator<Item = &'a str>) -> (Vec<(&'static str, String)>, Vec<String>) {
    let (mut out, mut rest) = (vec![], vec![]);
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let found = [
            ("-A", "allow"),
            ("-W", "warn"),
            ("-D", "deny"),
            ("-F", "forbid"),
            ("--allow", "allow"),
            ("--warn", "warn"),
            ("--deny", "deny"),
            ("--forbid", "forbid"),
        ]
        .iter()
        .find_map(|&(flag, level)| {
            let value = a.strip_prefix(flag)?;
            let value = value.strip_prefix('=').unwrap_or(value);
            (flag.len() == 2 || value.is_empty() || a.as_bytes()[flag.len()] == b'=').then_some((level, value))
        });
        match found {
            Some((level, "")) => out.extend(args.next().map(|v| (level, v.to_string()))),
            Some((level, name)) => out.push((level, name.to_string())),
            None => rest.push(a.to_string()),
        }
    }
    (out, rest)
}

/// The `clippy.toml` that holds for a package.
pub fn toml(root: &Path) -> Option<PathBuf> {
    let given = std::env::var_os("CLIPPY_CONF_DIR").map(PathBuf::from);
    let mut dirs: Box<dyn Iterator<Item = &Path>> = match &given {
        Some(d) => Box::new(std::iter::once(d.as_path())),
        None => Box::new(root.ancestors()),
    };
    dirs.find_map(|d| [".clippy.toml", "clippy.toml"].iter().map(|n| d.join(n)).find(|p| p.is_file()))
}

impl Clippy {
    /// Takes its own arguments out of those of the command.
    pub fn new(args: &mut Vec<String>) -> Clippy {
        let end = args.iter().position(|a| a == "--");
        let after: Vec<String> = end.map_or_else(Vec::new, |k| args.split_off(k).split_off(1));
        let mut no_deps = false;
        args.retain(|a| {
            no_deps |= a == "--no-deps";
            a != "--no-deps"
        });
        if args.iter().any(|a| a == "--fix") {
            fail("ftlr does not change code: use `cargo clippy --fix`");
        }
        let (flags, rest) = flags(after.iter().map(String::as_str));
        if let Some(other) = rest.iter().find(|a| *a != "--no-deps") {
            fail(&format!("`cargo ftlr clippy` does not know `{other}` after `--`"));
        }
        Clippy { flags, no_deps: no_deps || rest.iter().any(|a| a == "--no-deps") }
    }

    /// Marks the units that are linted: those of the workspace, or with `--no-deps` those that were asked for.
    pub fn choose(&self, args: &[String], units: &mut [Asked]) {
        let mut ask = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        ask.args(["metadata", "--no-deps", "--format-version=1"]);
        let value = |k: usize, names: &[&str]| -> Option<&str> {
            let a = args[k].as_str();
            names.iter().find_map(|n| match a.strip_prefix(n)? {
                "" => args.get(k + 1).map(String::as_str),
                v if n.len() == 2 => Some(v),
                v => v.strip_prefix('='),
            })
        };
        let mut asked = vec![];
        for k in 0..args.len() {
            if let Some(path) = value(k, &["--manifest-path"]) {
                ask.args(["--manifest-path", path]);
            }
            asked.extend(value(k, &["-p", "--package"]));
        }
        let out = ask.output().unwrap_or_else(|e| fail(&format!("cargo does not start: {e}")));
        let out = String::from_utf8_lossy(&out.stdout);
        let mut members = HashMap::new();
        for p in member(&out, "packages").map(list).unwrap_or_default() {
            let Some(id) = member(p, "id").map(text) else { continue };
            let name = member(p, "name").map(text).unwrap_or_default();
            let msrv = member(p, "rust_version").filter(|v| *v != "null").map(text).unwrap_or_default();
            let manifest = member(p, "manifest_path").map(text).unwrap_or_default();
            let root = Path::new(&manifest).parent().map(|d| d.display().to_string()).unwrap_or_default();
            members.insert(id, (name, msrv, root));
        }
        if members.is_empty() {
            fail("cargo does not tell what is in the workspace");
        }
        for u in units {
            let found = members.get(&u.package).filter(|m| !self.no_deps || asked.is_empty() || asked.contains(&m.0.as_str()));
            // Other local crates are compiled by rustc, which has its own lints for them.
            let other = || (RUSTC_ONLY.into(), Path::new(&u.manifest).parent().map(|d| d.display().to_string()).unwrap_or_default());
            u.lint = Some(found.map_or_else(other, |m| (m.1.clone(), m.2.clone())));
        }
    }

    /// The line of a crate for the compiler, see `ftl_lint::config`.
    pub fn line(&self, hash: &str, n: &Note, msrv: &str, root: &str, toml: Option<&Path>) -> String {
        let toml = toml.map_or(String::new(), |t| t.display().to_string());
        let mut out = format!("{hash}\t{root}\t{msrv}\t{toml}");
        // What `[lints]` and `RUSTFLAGS` say, then the command.
        let (given, _) = flags(n.args.iter().skip(1).map(String::as_str));
        for (level, name) in given.iter().chain(&self.flags) {
            out += &format!("\t{level}\t{name}");
        }
        out.push('\n');
        out
    }

    /// Never silent about a lint that was asked for.
    pub fn tell_missing(&self, found: &str) {
        let mut missing: BTreeSet<String> = found.lines().filter_map(|l| l.strip_prefix("missing\x1f")).map(String::from).collect();
        let asked = self.flags.iter().filter(|f| f.0 != "allow").map(|f| f.1.replace('-', "_"));
        missing.extend(asked.filter(|n| n != "warnings" && n != "unused" && !n.starts_with("clippy::all") && ftl_lint::known(n).is_none()));
        if !missing.is_empty() {
            let list: Vec<&str> = missing.iter().map(String::as_str).collect();
            eprintln!("warning: ftlr does not have these lints, which are asked for and were not checked: {}", list.join(", "));
        }
    }
}
