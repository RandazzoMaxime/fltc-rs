//! `cargo ftlr build`, `run`, `test`, ..: cargo with ftlr as its compiler.
//!
//! The same program is what cargo then calls in place of rustc (see `unit`).

mod adopt;
mod blake3;
mod c;
mod cache;
mod check;
mod clippy;
mod direct;
mod graft;
mod home;
mod json;
mod jump;
mod kept;
mod moved;
mod report;
mod room;
mod tell;
mod unit;
mod windows;

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, exit};

const HELP: &str = "\
Builds Rust packages with ftlr, a fast compiler for development builds.

Usage: cargo ftlr COMMAND [OPTIONS of that cargo command]

Commands:
  build, run, test, bench           like those of cargo, compiled by ftlr
  check                             finds errors faster than `cargo check`, without making code; it knows
                                    fewer errors than rustc, and no lints (see docs/check.md)
  clippy [-- -D warnings ..]        lints of its own, those of clippy that it has (see docs/clippy.md)
  setup [--library DIR]             gets the standard library ready (done when first needed)
  clean                             removes what was built here

What it builds goes to `target/ftlr`, apart from what rustc builds.
Documentation tests are not run.

Environment:
  FTLR_HOME      where the standard library is kept (default ~/.cache/ftlr)
  FTLR_JOBS      how many programs are compiled at the same time
  FTLR_KEPT      how many programs are kept ready for quick builds after a change, with 1 to
                 4 GB for each in `target/ftlr` (default 4; 0 turns this off)
  FTLR_SHARED    0 compiles each proc macro and build script from its sources, without what
                 others left in FTLR_HOME
  FTLR_SHARED_MB how much of FTLR_HOME the linked proc macros and build scripts may take
                 (default 2048)
  FTLR_C         0 gives build scripts the C compiler and archiver as they are, without the
                 cache of objects and without compiling in the background
  FTLR_CC, FTLR_AR
                 the real ones behind those that build scripts get (default: CC or `cc`,
                 AR or `ar`)
  FTL_MEMORY     the most GB that one compilation may take
  FTLR_DIRECT    after a change to the code of one program, `build` and `run` call the compiler
                 without cargo; 0 turns that off, `explain` tells why cargo was needed";

/// Ends with an error message.
pub fn fail(what: &str) -> ! {
    tell::error(what);
    exit(1)
}

fn main() -> ExitCode {
    if let Some(code) = c::main() {
        return code;
    }
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Cargo gives a wrapper the path of rustc first.
    if std::env::var_os("FTLR_OUTER").is_some() && args.first().is_some_and(|a| PathBuf::from(a).file_stem().is_some_and(|s| s == "rustc")) {
        return unit::compile(&args[0], &args[1..]);
    }
    let mut args: Vec<String> = args.into_iter().map(|a| a.into_string().unwrap_or_else(|_| fail("an argument is not Unicode"))).collect();
    if args.first().is_some_and(|a| a == "ftlr") {
        args.remove(0);
    }
    let Some(command) = args.first().cloned() else {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    };
    match command.as_str() {
        "-h" | "--help" | "help" => println!("{HELP}"),
        "-V" | "--version" => println!("ftlr {}", env!("CARGO_PKG_VERSION")),
        "setup" => {
            let library = args.iter().position(|a| a == "--library").and_then(|k| args.get(k + 1)).map(PathBuf::from);
            home::setup(library);
        }
        _ => cargo(&command, args),
    }
    ExitCode::SUCCESS
}

/// Where cargo builds, without `--target-dir` in the arguments.
fn target_dir(cargo: &OsString, command: &str, args: &mut Vec<String>) -> Option<PathBuf> {
    let own = args.iter().take_while(|a| *a != "--").position(|a| a == "--target-dir" || a.starts_with("--target-dir="));
    let mut target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    if let Some(k) = own {
        // Not next to what rustc builds, which cargo could not tell from this.
        let given = args.remove(k);
        let dir = given.strip_prefix("--target-dir=").map(str::to_string);
        target = Some(PathBuf::from(dir.unwrap_or_else(|| if k < args.len() { args.remove(k) } else { fail("`--target-dir` needs a directory") })));
    } else if target.is_none() {
        direct::in_usual_place(command, args);
        let mut ask = Command::new(cargo);
        ask.args(["metadata", "--no-deps", "--format-version=1"]);
        for (k, a) in args.iter().enumerate() {
            if a == "--manifest-path" {
                ask.args(args[k..].iter().take(2));
            } else if a.starts_with("--manifest-path=") {
                ask.arg(a);
            }
        }
        let out = ask.output().unwrap_or_else(|e| no_cargo(e));
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        target = text.split_once("\"target_directory\":\"").and_then(|t| Some(PathBuf::from(t.1.split_once('"')?.0.replace("\\\\", "\\"))));
    }
    target
}

/// Makes cargo call this program in place of rustc. `wanted` is what to do with libraries, and `links`
/// whether C is compiled.
pub fn wrap(c: &mut Command, wanted: &str, links: bool) {
    // What cargo adds to this is what a crate may ask for with `env!`.
    let mut names: Vec<String> = std::env::vars_os().filter_map(|v| v.0.into_string().ok()).collect();
    names.extend(c::give(c, links).into_iter().map(String::from));
    c.env("FTLR_OUTER", names.join(",")).env("FTLR_WANTED", wanted);
    c.env("RUSTC_WRAPPER", std::env::current_exe().unwrap());
}

/// Runs cargo with this program as the wrapper of rustc.
fn cargo(command: &str, mut args: Vec<String>) -> ! {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let target = target_dir(&cargo, command, &mut args);
    if matches!(command, "check" | "c" | "clippy") && !args.iter().any(|a| a == "-h" || a == "--help") {
        let target = target.map(|t| t.join("ftlr")).unwrap_or_else(|| fail("cargo does not tell where it builds"));
        let clippy = (command == "clippy").then(|| clippy::Clippy::new(&mut args));
        args[0] = "check".into();
        check::run(args, target, clippy);
    }
    let given =
        |args: &[String], names: &[&str]| args.iter().take_while(|a| *a != "--").any(|a| names.iter().any(|n| a == n || a.starts_with(&format!("{n}="))));
    if matches!(command, "test" | "t") && given(&args, &["--doc"]) {
        fail("ftlr does not run the tests in documentation: use `cargo test --doc`");
    }
    if matches!(command, "fmt" | "miri") {
        fail(&format!("this does not need ftlr: use `cargo {command}`"));
    }
    if matches!(command, "test" | "t")
        && !given(&args, &["--lib", "--bin", "--bins", "--test", "--tests", "--example", "--examples", "--bench", "--benches", "--all-targets"])
    {
        // All but the tests in documentation, which only rustdoc can compile.
        args.insert(1, "--tests".into());
    }
    // Then only what the programs use of a library is looked at.
    let programs = matches!(command, "run" | "r" | "test" | "t" | "bench")
        || given(&args, &["--bin", "--bins", "--example", "--examples", "--test", "--tests", "--bench", "--benches"])
            && !given(&args, &["--lib", "--all-targets"]);
    let target = target.map(|t| t.join("ftlr"));
    let plan = target.as_ref().and_then(|t| direct::plan(command, &args, t));
    let mut c = Command::new(cargo);
    c.args(&args);
    if let Some(t) = target {
        // Cargo keeps what the compiler says about itself, and asks again only if this program changed.
        let (kept, changed) = (t.join(".rustc_info.json"), |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        if changed(&kept) < changed(&home::ftlr()) {
            let _ = std::fs::remove_file(&kept);
        }
        c.env("CARGO_TARGET_DIR", t);
    }
    if command != "clean" {
        home::setup_once();
        if let Some(p) = &plan {
            direct::go(p);
            direct::tell_cargo(p, &mut c);
        }
        let links = !matches!(command, "doc" | "d");
        wrap(&mut c, if programs { "programs" } else { "all" }, links);
    }
    no_cargo(c.exec())
}

fn no_cargo(e: std::io::Error) -> ! {
    match e.kind() {
        std::io::ErrorKind::NotFound => fail("cargo is not installed, or not in PATH: https://rustup.rs has it"),
        _ => fail(&format!("cargo does not start: {e}")),
    }
}
