//! `cargo ftlr` for Windows from Linux, on a program that uses much of the standard library: `check` with
//! the mistakes that only show for a Windows target, and `build`, whose programs say under wine what those
//! of rustc say. What needs a target, a program or a library that is not there is skipped, and told. `-msvc`
//! needs `lld-link` and the libraries of Microsoft: `eval "$(cargo xwin env --target ..)"`.

use std::path::Path;
use std::process::{Command, Output};

const TARGETS: [&str; 2] = ["x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"];

/// Only refused where `cfg(windows)` holds, and `long` is 32 bits.
const WRONG: &str = r#"
#[cfg(windows)]
pub fn wrong() -> core::ffi::c_long {
    1i64
}
"#;

fn run(c: &mut Command) -> Output {
    c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"))
}

/// Whether cargo can build the build scripts and macros of a check for this target.
fn has_target(target: &str) -> bool {
    let out = run(Command::new("rustc").args(["--print", "target-libdir", "--target", target]));
    out.status.success() && std::fs::read_dir(String::from_utf8_lossy(&out.stdout).trim()).is_ok_and(|mut d| d.next().is_some())
}

fn there(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// Whether programs for this target can be built and run, or why not.
fn missing(triple: &str) -> Option<String> {
    if !has_target(triple) {
        return Some(format!("the target {triple} is not installed"));
    }
    let linker = if triple.ends_with("msvc") { "lld-link" } else { "x86_64-w64-mingw32-gcc" };
    if let Some(p) = ["wine", linker].into_iter().find(|p| !there(p)) {
        return Some(format!("`{p}` is not there"));
    }
    // Where `cargo xwin env` says the libraries are.
    let said = ["LIB", "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"].into_iter().any(|v| std::env::var_os(v).is_some());
    (triple.ends_with("msvc") && !said).then(|| "the libraries of Microsoft are not named: run `cargo xwin env`".into())
}

/// What a program says under wine, with names of files as they are written.
fn wine(exe: &Path) -> (Option<i32>, String) {
    let o = run(Command::new("wine").arg(exe).env("WINEDEBUG", "-all").env("LC_ALL", "C.UTF-8"));
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned())
}

#[test]
fn check_and_build_for_windows() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let targets: Vec<&str> = TARGETS.into_iter().filter(|t| has_target(t)).collect();
    if targets.is_empty() {
        eprintln!("skipped: no target for Windows is installed (rustup target add {})", TARGETS.join(" "));
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap();
    let built = run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target));
    assert!(built.status.success());
    let package = target.join("windows-package");
    let _ = std::fs::remove_dir_all(&package);
    std::fs::create_dir_all(package.join("src")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(package.join(name), text).unwrap();
    write("Cargo.toml", "[package]\nname = \"windows-package\"\nedition = \"2024\"\n[workspace]\n");
    let program = include_str!("windows/program.rs");
    write("src/main.rs", program);

    let check = |triple: Option<&str>| {
        let mut c = Command::new(target.join("release/cargo-ftlr"));
        c.current_dir(&package).env("FTLR_HOME", target.join("ftlr-home")).env("CARGO", &cargo);
        c.args(["check", "--target-dir"]).arg(package.join("target"));
        triple.map(|t| c.args(["--target", t]));
        run(&mut c)
    };
    let said = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    for t in &targets {
        write("src/main.rs", program);
        let good = check(Some(t));
        assert!(good.status.success(), "{t}: {}", said(&good));
        write("src/main.rs", &format!("{program}{WRONG}"));
        let bad = check(Some(t));
        assert!(!bad.status.success() && said(&bad).contains("E0308"), "{t}: {}", said(&bad));
        // For Linux that part is not there.
        let linux = check(None);
        assert!(linux.status.success(), "{}", said(&linux));
    }

    for t in TARGETS {
        build(t, &cargo, &target.join("release/cargo-ftlr"), &package, &target.join("ftlr-home"));
    }
}

/// Programs of `tests/programs` that cannot say the same under Windows, and why.
const OTHERWISE: [(&str, &str); 3] = [
    ("assembly", "its assembly reads the registers of System V, with rustc as well"),
    ("overflow_in_the_library", "paths of the library have `\\` where the toolchain was built on Windows"),
    ("variable_arguments", "ftlr has no functions with `...` for Windows"),
];

/// Only for `-msvc`.
const NOT_WITH_MSVC: (&str, &str) = ("traits_and_enums", "it calls `printf`, which is only inline there: rustc cannot link it");

#[test]
fn programs_do_the_same_under_wine() {
    TARGETS.into_iter().for_each(programs_for);
}

fn programs_for(triple: &str) {
    if let Some(why) = missing(triple) {
        eprintln!("skipped: the programs for {triple}, as {why}");
        return;
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap();
    let built = run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target));
    assert!(built.status.success());
    let package = root.join("tests/programs");
    let to = target.join("programs-windows");
    let left_out = |n: &str| OTHERWISE.iter().any(|o| o.0 == n) || triple.ends_with("msvc") && n == NOT_WITH_MSVC.0;
    let mut names: Vec<String> = std::fs::read_dir(package.join("src/bin"))
        .unwrap()
        .map(|e| e.unwrap().path().file_stem().unwrap().to_str().unwrap().to_string())
        .filter(|n| !left_out(n))
        .collect();
    names.sort();
    let build = |c: &mut Command| {
        c.current_dir(&package).args(["--target", triple, "--target-dir"]).arg(&to);
        names.iter().for_each(|n| _ = c.args(["--bin", n]));
        let o = run(c.env("CARGO_PROFILE_DEV_INCREMENTAL", "false"));
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    build(Command::new(&cargo).arg("build").env_remove("RUSTFLAGS"));
    build(Command::new(target.join("release/cargo-ftlr")).arg("build").env("CARGO", &cargo).env("FTLR_HOME", target.join("ftlr-home")));
    // Side by side, as most of the time goes into starting wine.
    let wrong = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for part in names.chunks(names.len().div_ceil(8)) {
            let (to, wrong) = (&to, &wrong);
            s.spawn(move || {
                for n in part {
                    let of = |dir: &str| wine(&to.join(dir).join(format!("{n}.exe")));
                    if of(&format!("{triple}/debug")) != of(&format!("ftlr/{triple}/debug")) {
                        wrong.lock().unwrap().push(n);
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    eprintln!("{triple}: {} of {} programs say the same", names.len() - wrong.len(), names.len());
    assert!(wrong.is_empty(), "{triple}: {} of {} programs differ: {wrong:?}", wrong.len(), names.len());
}

/// Builds the program with rustc and with ftlr, and compares what they say.
fn build(triple: &str, cargo: &std::ffi::OsStr, ftlr: &Path, package: &Path, home: &Path) {
    if let Some(why) = missing(triple) {
        eprintln!("skipped: building for {triple}, as {why}");
        return;
    }
    std::fs::write(package.join("src/main.rs"), include_str!("windows/program.rs")).unwrap();
    let exe = format!("{triple}/debug/windows-package.exe");
    let built = |c: &mut Command| {
        let o = run(c.current_dir(package).args(["--target", triple, "--target-dir"]).arg(package.join("target")));
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    built(Command::new(cargo).arg("build").env_remove("RUSTFLAGS"));
    let expected = wine(&package.join("target").join(&exe));
    assert!(expected.0 == Some(0), "{expected:?}");
    built(Command::new(ftlr).arg("build").env("CARGO", cargo).env("FTLR_HOME", home));
    assert_eq!(wine(&package.join("target/ftlr").join(&exe)), expected, "{triple}");
}
