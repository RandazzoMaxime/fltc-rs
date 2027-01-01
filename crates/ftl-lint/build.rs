//! Every file of `src/rules` is a module with a `RULES`, so that adding a family changes no list.

use std::fmt::Write;

fn main() {
    let dir = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/rules");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<String> =
        std::fs::read_dir(&dir).unwrap().filter_map(|e| e.unwrap().file_name().into_string().ok()?.strip_suffix(".rs").map(String::from)).collect();
    names.sort();
    let mut out = String::new();
    for n in &names {
        writeln!(out, "#[path = {:?}]\npub mod {n};", dir.join(format!("{n}.rs"))).unwrap();
    }
    let all: Vec<String> = names.iter().map(|n| format!("{n}::RULES")).collect();
    writeln!(out, "pub static ALL: &[&[crate::Rule]] = &[{}];", all.join(", ")).unwrap();
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("rules.rs"), out).unwrap();
}
