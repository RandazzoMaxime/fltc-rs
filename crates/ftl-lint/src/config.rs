//! What a run is told: the flags and the `clippy.toml` of each crate that is linted.
//!
//! `cargo-ftlr` writes a file with a line for each crate, the parts after tabs: hash, root of the package,
//! `rust-version`, `clippy.toml`, and the flags as `-D name` and so on.

use std::collections::HashMap;

use crate::Level;

#[derive(Clone, Default)]
pub struct Settings {
    /// The flags in order; later ones count.
    pub flags: Vec<(Level, String)>,
    /// The first and second number of `rust-version` or `msrv`; `None` is the newest.
    pub msrv: Option<(u32, u32)>,
    pub too_many_arguments: usize,
    pub type_complexity: u64,
    pub enum_variant_size: u64,
    pub large_error: u64,
    pub vec_box_size: u64,
    pub unwrap_in_tests: bool,
    pub expect_in_tests: bool,
    pub indexing_in_tests: bool,
    pub print_in_tests: bool,
    pub max_struct_bools: usize,
    pub allow_exact_repetitions: bool,
    pub avoid_breaking_exported_api: bool,
    pub enum_variant_threshold: u64,
    pub struct_field_threshold: u64,
    pub unreadable_fractions: bool,
    pub hex_threshold: u128,
    pub max_fn_params_bools: usize,
    pub wildcard_imports_all: bool,
    pub allowed_wildcard_imports: Vec<String>,
    /// `check-private-items`: lints about documentation look at what others do not see, too.
    pub private_items: bool,
    /// Words that `doc_markdown` lets be; `..` stands for those of clippy.
    pub doc_valid_idents: Vec<String>,
    pub dbg_in_tests: bool,
    pub panic_in_tests: bool,
    /// The paths of `disallowed-methods`, `disallowed-types` and `disallowed-macros`, each with its reason.
    pub disallowed_methods: Vec<(String, String)>,
    pub disallowed_types: Vec<(String, String)>,
    pub disallowed_macros: Vec<(String, String)>,
    /// A crate that clippy does not look at, as it is not of the workspace.
    pub rustc_only: bool,
    /// The directory of the package, which lints of rustc and clippy show paths from.
    pub root: String,
}

impl Settings {
    fn new() -> Settings {
        Settings {
            allow_exact_repetitions: true,
            avoid_breaking_exported_api: true,
            enum_variant_threshold: 3,
            struct_field_threshold: 3,
            unreadable_fractions: true,
            hex_threshold: 16384,
            max_struct_bools: 3,
            max_fn_params_bools: 3,
            too_many_arguments: 7,
            type_complexity: 250,
            enum_variant_size: 200,
            large_error: 128,
            vec_box_size: 4096,
            ..Settings::default()
        }
    }
    pub fn msrv_is(&self, major: u32, minor: u32) -> bool {
        self.msrv.is_none_or(|m| m >= (major, minor))
    }
    /// The keys of `clippy.toml` that we know. It is TOML, of which only `key = value` lines matter here.
    fn read_toml(&mut self, text: &str) {
        if let Some((_, rest)) = text.split_once("doc-valid-idents")
            && let Some((list, _)) = rest.split_once('[').and_then(|r| r.1.split_once(']'))
        {
            self.doc_valid_idents = list.split(',').map(|w| w.trim().trim_matches('"').to_string()).filter(|w| !w.is_empty()).collect();
        }
        self.disallowed_methods = disallowed(text, "disallowed-methods");
        self.disallowed_types = disallowed(text, "disallowed-types");
        self.disallowed_macros = disallowed(text, "disallowed-macros");
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.split('#').next().unwrap_or("").trim().trim_matches('"');
            let number = value.replace('_', "").parse::<u64>();
            match (key.trim(), number) {
                ("too-many-arguments-threshold", Ok(n)) => self.too_many_arguments = n as usize,
                ("type-complexity-threshold", Ok(n)) => self.type_complexity = n,
                ("enum-variant-size-threshold", Ok(n)) => self.enum_variant_size = n,
                ("large-error-threshold", Ok(n)) => self.large_error = n,
                ("vec-box-size-threshold", Ok(n)) => self.vec_box_size = n,
                ("msrv", _) => self.msrv = version(value),
                ("allow-unwrap-in-tests", _) => self.unwrap_in_tests = value == "true",
                ("allow-expect-in-tests", _) => self.expect_in_tests = value == "true",
                ("allow-indexing-slicing-in-tests", _) => self.indexing_in_tests = value == "true",
                ("check-private-items", _) => self.private_items = value == "true",
                ("unreadable-literal-lint-fractions", _) => self.unreadable_fractions = value != "false",
                ("literal-representation-threshold", Ok(n)) => self.hex_threshold = n as u128,
                ("allow-exact-repetitions", _) => self.allow_exact_repetitions = value != "false",
                ("avoid-breaking-exported-api", _) => self.avoid_breaking_exported_api = value != "false",
                ("enum-variant-name-threshold", Ok(n)) => self.enum_variant_threshold = n,
                ("struct-field-name-threshold", Ok(n)) => self.struct_field_threshold = n,
                ("max-struct-bools", Ok(n)) => self.max_struct_bools = n as usize,
                ("max-fn-params-bools", Ok(n)) => self.max_fn_params_bools = n as usize,
                ("warn-on-all-wildcard-imports", _) => self.wildcard_imports_all = value == "true",
                ("allowed-wildcard-imports", _) => {
                    self.allowed_wildcard_imports = value.trim_matches(['[', ']']).split(',').map(|w| w.trim().trim_matches('"').to_string()).collect();
                }
                ("allow-print-in-tests", _) => self.print_in_tests = value == "true",
                ("allow-dbg-in-tests", _) => self.dbg_in_tests = value == "true",
                ("allow-panic-in-tests", _) => self.panic_in_tests = value == "true",
                _ => {}
            }
        }
    }
}

/// The list of this key: each entry is a path as a string, or a table with `path` and maybe `reason`.
fn disallowed(text: &str, key: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let start = text
        .match_indices(key)
        .find(|&(at, _)| text[..at].rsplit('\n').next().is_some_and(|before| before.trim().is_empty()) && text[at + key.len()..].trim_start().starts_with('='));
    let Some((at, _)) = start else { return out };
    let mut rest = text[at + key.len()..].trim_start()[1..].trim_start().chars().peekable();
    if rest.next() != Some('[') {
        return out;
    }
    let (mut in_table, mut word) = (false, String::new());
    let (mut path, mut reason) = (String::new(), String::new());
    while let Some(c) = rest.next() {
        match c {
            '#' => while rest.next().is_some_and(|c| c != '\n') {},
            '"' | '\'' => {
                let mut value = String::new();
                while let Some(x) = rest.next() {
                    match x {
                        '\\' if c == '"' => value.extend(rest.next()),
                        x if x == c => break,
                        x => value.push(x),
                    }
                }
                match word.as_str() {
                    "path" => path = value,
                    "reason" => reason = value,
                    _ if !in_table => out.push((value, String::new())),
                    _ => {}
                }
                word.clear();
            }
            '{' => in_table = true,
            '}' => {
                in_table = false;
                if !path.is_empty() {
                    out.push((std::mem::take(&mut path), std::mem::take(&mut reason)));
                }
                reason.clear();
            }
            ']' if !in_table => break,
            ',' => word.clear(),
            c if c.is_alphanumeric() || c == '-' || c == '_' => word.push(c),
            _ => {}
        }
    }
    out
}

fn version(v: &str) -> Option<(u32, u32)> {
    let mut parts = v.split('.').map(|p| p.parse().ok());
    Some((parts.next()??, parts.next().flatten().unwrap_or(0)))
}

#[derive(Default)]
pub struct Config {
    /// By the hash of the crate.
    pub crates: HashMap<String, Settings>,
}

impl Config {
    pub fn read(text: &str) -> Config {
        let one = |line: &str| {
            let mut w = line.split('\t');
            let hash = w.next()?.to_string();
            let mut s = Settings::new();
            s.root = w.next()?.into();
            let msrv = w.next()?;
            (s.rustc_only, s.msrv) = (msrv == "rustc", version(msrv));
            let toml = w.next()?;
            if !toml.is_empty() {
                s.read_toml(&std::fs::read_to_string(toml).unwrap_or_default());
            }
            let mut flags = w.collect::<Vec<_>>().into_iter();
            while let (Some(level), Some(name)) = (flags.next(), flags.next()) {
                s.flags.extend(Level::of(level).map(|l| (l, name.replace('-', "_"))));
            }
            Some((hash, s))
        };
        Config { crates: text.lines().filter_map(one).collect() }
    }
}
