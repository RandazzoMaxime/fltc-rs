//! What build scripts may expect of the C compiler and the archiver that they get from ftlr: a test of
//! the compiler has its answer at once, other sources may be compiled later, and a mistake in one of
//! them stops the link.

use std::path::Path;
use std::process::{Command, Output};

const BUILD: &str = r#"
use std::process::Command;

fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let run = |program: &str, args: &[&str]| {
        Command::new(std::env::var(program).unwrap()).args(args).status().unwrap().success()
    };
    let bad = |args: &[&str]| assert!(!run("CC", args), "{args:?}");
    // Tests of the compiler: with warnings as errors, or with a source that is written here.
    bad(&["-Werror", "-c", "bad.c", "-o", &format!("{out}/werror.o")]);
    std::fs::write(format!("{out}/probe.c"), "not C\n").unwrap();
    bad(&["-c", &format!("{out}/probe.c"), "-o", &format!("{out}/probe.o")]);
    let source = if std::env::var_os("BROKEN").is_some() { "bad.c" } else { "good.c" };
    assert!(run("CC", &["-c", source, "-o", &format!("{out}/good.o")]));
    assert!(run("AR", &["cqs", &format!("{out}/libgood.a"), &format!("{out}/good.o")]));
    println!("cargo:rustc-link-search=native={out}");
    println!("cargo:rustc-link-lib=static=good");
    println!("cargo:rerun-if-env-changed=BROKEN");
}
"#;

fn run(c: &mut Command) -> Output {
    c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"))
}

#[test]
fn c_is_compiled_when_it_is_needed() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap();
    let built = run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target));
    assert!(built.status.success());
    let package = target.join("c-package");
    let _ = std::fs::remove_dir_all(&package);
    std::fs::create_dir_all(package.join("src")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(package.join(name), text).unwrap();
    write("Cargo.toml", "[package]\nname = \"c-package\"\nedition = \"2024\"\n[workspace]\n");
    write("build.rs", BUILD);
    write("good.c", "int answer(void) { return 42; }\n");
    write("bad.c", "int answer(void) { return nothing; }\n");
    write("src/main.rs", "unsafe extern \"C\" { safe fn answer() -> i32; }\nfn main() { println!(\"{}\", answer()); }\n");

    let build = || {
        let mut c = Command::new(target.join("release/cargo-ftlr"));
        c.current_dir(&package).env("FTLR_HOME", target.join("ftlr-home")).env("CARGO", &cargo).env("FTLR_SHARED", "0");
        c.env_remove("CC").env_remove("AR").args(["run", "--target-dir"]).arg(package.join("target"));
        c
    };
    let good = run(&mut build());
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    assert_eq!(String::from_utf8_lossy(&good.stdout), "42\n");
    let broken = run(build().env("BROKEN", "1"));
    let said = String::from_utf8_lossy(&broken.stderr);
    assert!(!broken.status.success() && said.contains("cannot be made from C") && said.contains("nothing"), "{said}");
}
