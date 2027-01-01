//! Kept builds for Windows, and builds without cargo with `--target`, also for Linux: changes step by step, each
//! built from the image of the first build or of one that came between, and run, those for Windows under wine. Each
//! says what the program of rustc for this machine says. Whether functions were made again alone, and whether cargo
//! was asked, is as expected: it is for all that a build script or a macro is made of, reads or watches. What is not
//! there is skipped, and told, as in `windows.rs`.

use std::path::Path;
use std::process::{Command, Output};

const MAIN: &str = r#"use std::cell::RefCell;
struct Noisy(&'static str);
impl Drop for Noisy { fn drop(&mut self) { println!("drop {}", self.0); } }
trait Say { fn say(&self) -> String; }
struct A;
impl Say for A { fn say(&self) -> String { "A".into() } }
struct B(u8);
impl Say for B { fn say(&self) -> String { format!("B{}", self.0) } }
struct Point { x: u32 }
static TABLE: [u32; 3] = [1, 2, 3];
static HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
thread_local! { static SEEN: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) }; }

fn work(n: u32) -> u32 {
    n + 1
}
fn risky(n: u32) -> u32 {
    let _kept = Noisy("risky");
    if n > 2 { panic!("too much: {n}"); }
    n
}
fn through(n: u32) -> u32 {
    let _kept = Noisy("through");
    risky(n) + 1
}
fn make(n: u8) -> Box<dyn Say> {
    let _ = n;
    Box::new(A)
}
fn apply<T: std::fmt::Display>(v: T) -> String {
    format!("<{v}>")
}
fn threaded() -> u32 {
    let t = std::thread::spawn(|| {
        SEEN.with(|s| s.borrow_mut().push(2));
        SEEN.with(|s| s.borrow().iter().sum::<u32>())
    });
    t.join().unwrap()
}
fn asm_add(a: u64) -> u64 {
    let out: u64;
    unsafe { std::arch::asm!("lea {o}, [{i} + 1]", i = in(reg) a, o = out(reg) out) };
    out
}
fn point() -> u32 {
    let p = Point { x: 3 };
    p.x
}
include!(concat!(env!("OUT_DIR"), "/made.rs"));
fn hit() -> u32 {
    HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}
fn main() {
    println!("work {}", work(1));
    let caught = std::panic::catch_unwind(|| through(3));
    println!("caught {} {}", caught.is_err(), through(1));
    println!("say {}", make(7).say());
    println!("generic {} {}", apply(5), apply("x"));
    println!("table {}", TABLE.iter().sum::<u32>());
    println!("threaded {}", threaded());
    println!("asm {}", asm_add(4));
    println!("point {}", point());
    println!("hit {} {}", hit(), hit());
    println!("made {MADE} {} {}", mac::word!(), include_str!("inc.txt").trim());
}
"#;

/// What changes, and whether only functions are made again.
const STEPS: [(&str, &str, bool); 12] = [
    ("n + 1\n}", "n + 2\n}", true),
    ("too much: {n}", "far too much: {n}", true),
    ("Box::new(A)", "Box::new(B(n))", true),
    ("push(2)", "push(3)", true),
    ("[{i} + 1]", "[{i} + 2]", true),
    ("format!(\"<{v}>\")", "format!(\"[{v}]\")", true),
    ("    p.x\n}", "    p.x + twice(2)\n}\nfn twice(n: u32) -> u32 { n * 2 }", true),
    ("fn hit() -> u32 {\n    ", "fn hit() -> u64 {\n    u64::from(", true),
    ("struct Point { x: u32 }", "struct Point { x: u32, y: u32 }", true),
    ("risky(n) + 1", "risky(n) + 10", true),
    ("[1, 2, 3]", "[1, 2, 4]", false),
    ("if n > 2", "if n > 1", true),
];

const BUILD: &str = r#"fn main() {
    println!("cargo:rerun-if-changed=data.txt");
    let data = std::fs::read_to_string("data.txt").unwrap();
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(format!("{out}/made.rs"), format!("const MADE: &str = \"{} one\";", data.trim())).unwrap();
}
"#;
const MACRO: &str = r#"extern crate proc_macro;
#[proc_macro]
pub fn word(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    format!("\"first {}\"", deep::WORD).parse().unwrap()
}
"#;
/// Changes that only cargo can build: file, text and its replacement.
const FOR_CARGO: [(&str, &str, &str); 5] = [
    ("build.rs", "{} one", "{} two"),
    ("data.txt", "seen", "other"),
    ("mac/src/lib.rs", "first", "second"),
    ("src/inc.txt", "in", "out"),
    // Outside of the package that watches it, which only a macro uses.
    ("shared.txt", "near", "far"),
];
const DEEP: &str = r#"fn main() {
    println!("cargo:rerun-if-changed=../shared.txt");
    println!("cargo:rustc-env=DEEP={}", std::fs::read_to_string("../shared.txt").unwrap().trim());
}
"#;

fn run(c: &mut Command) -> Output {
    c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"))
}
fn good(c: &mut Command) -> Output {
    let out = run(c);
    assert!(out.status.success(), "{c:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}

/// The first file of this name below a directory.
fn find(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                left.push(e.path());
            } else if e.file_name() == name {
                return Some(e.path());
            }
        }
    }
    None
}

/// Where the programs go, each with what it has to say, to run them on a Windows that is elsewhere: see
/// `tools/ci/windows.py`. They are not run here then, and Wine is not needed.
fn elsewhere() -> Option<std::path::PathBuf> {
    std::env::var_os("KEPT_WINDOWS_TO").map(Into::into)
}

fn missing(triple: &str) -> Option<String> {
    if !triple.contains("windows") {
        return None;
    }
    let out = run(Command::new("rustc").args(["--print", "target-libdir", "--target", triple]));
    if !out.status.success() || std::fs::read_dir(String::from_utf8_lossy(&out.stdout).trim()).is_ok_and(|mut d| d.next().is_none()) {
        return Some(format!("the target {triple} is not installed"));
    }
    let linker = if triple.ends_with("msvc") { "lld-link" } else { "x86_64-w64-mingw32-gcc" };
    let wine = if elsewhere().is_some() { linker } else { "wine" };
    if let Some(p) = [wine, linker].into_iter().find(|p| !Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success())) {
        return Some(format!("`{p}` is not there"));
    }
    let said = ["LIB", "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"].into_iter().any(|v| std::env::var_os(v).is_some());
    (triple.ends_with("msvc") && !said).then(|| "the libraries of Microsoft are not named: run `cargo xwin env`".into())
}

#[test]
fn kept_builds_for_windows() {
    let targets: Vec<&str> = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"]
        .into_iter()
        .filter(|t| missing(t).inspect(|why| eprintln!("skipped {t}: {why}")).is_none())
        .collect();
    if targets.is_empty() {
        return;
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap();
    good(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target));
    for triple in targets {
        let dir = target.join(format!("kept-windows-{triple}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("mac/src")).unwrap();
        std::fs::create_dir_all(dir.join("deep/src")).unwrap();
        // A file that changes just as a build starts is one that the next build asks cargo about.
        let write = |file: &str, text: &str| {
            std::fs::write(dir.join(file), text).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let manifest = "[package]\nname = \"kw\"\nedition = \"2024\"\n[dependencies]\nmac = { path = \"mac\" }\n[workspace]\n";
        write("Cargo.toml", manifest);
        write("mac/Cargo.toml", "[package]\nname = \"mac\"\nedition = \"2024\"\n[lib]\nproc-macro = true\n[dependencies]\ndeep = { path = \"../deep\" }\n");
        write("deep/Cargo.toml", "[package]\nname = \"deep\"\nedition = \"2024\"\n");
        write("deep/build.rs", DEEP);
        write("deep/src/lib.rs", "pub const WORD: &str = env!(\"DEEP\");\n");
        write("shared.txt", "near\n");
        write("mac/src/lib.rs", MACRO);
        write("build.rs", BUILD);
        write("data.txt", "seen\n");
        write("src/inc.txt", "in\n");
        let mut text = MAIN.to_string();
        write("src/main.rs", &text);
        let expect = || {
            let mut c = Command::new(&cargo);
            c.current_dir(&dir).env("CARGO_TARGET_DIR", target.join(format!("kept-windows-rustc-{triple}"))).env_remove("RUSTFLAGS").args(["run", "--quiet"]);
            String::from_utf8_lossy(&good(&mut c).stdout).into_owned()
        };
        let ftlr = |args: &[&str]| {
            let mut c = Command::new(target.join("release/cargo-ftlr"));
            c.current_dir(&dir).env("CARGO_TARGET_DIR", dir.join("target")).env("FTLR_HOME", target.join("ftlr-home"));
            c.env("CARGO", &cargo).env("FTLR_WAIT", "1").env("FTLR_KEPT", "100").env("FTLR_DIRECT", "explain");
            c.env_remove("CARGO_INCREMENTAL").env_remove("CI").env_remove("TF_BUILD").args(args);
            c
        };
        let exe = dir.join(format!("target/ftlr/{triple}/debug/kw{}", if triple.contains("windows") { ".exe" } else { "" }));
        let kept = std::cell::Cell::new(0);
        let build = || {
            let said = String::from_utf8_lossy(&good(&mut ftlr(&["build", "--target", triple])).stderr).into_owned();
            if let Some(to) = elsewhere().filter(|_| triple.contains("windows")) {
                let (to, says) = (to.join(triple).join("kept"), expect());
                std::fs::create_dir_all(&to).unwrap();
                std::fs::copy(&exe, to.join(format!("{:02}.exe", kept.get()))).unwrap();
                std::fs::write(to.join(format!("{:02}.txt", kept.get())), &says).unwrap();
                kept.set(kept.get() + 1);
                return (says, said);
            }
            let mut program = if triple.contains("windows") { Command::new("wine") } else { Command::new(&exe) };
            if triple.contains("windows") {
                program.arg(&exe).env("WINEDEBUG", "-all");
            }
            (String::from_utf8_lossy(&good(&mut program).stdout).replace('\r', ""), said)
        };
        let without_cargo = |said: &str| said.contains("ftlr: building without cargo");
        // Before the first build of ftlr, for `Cargo.lock` to be there: a file that changes during a build is
        // one that only cargo can look at.
        let first = expect();
        assert_eq!(build().0, first, "{triple}: the first build");
        for (from, to, patched) in STEPS {
            assert_eq!(text.matches(from).count(), 1, "`{from}`");
            text = text.replace(from, to);
            if from.starts_with("fn hit") {
                text = text.replace("fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1\n", "fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1)\n");
            }
            if from.starts_with("struct Point") {
                text = text.replace("Point { x: 3 }", "Point { x: 3, y: 4 }").replace("    p.x + twice(2)", "    p.x + p.y + twice(2)");
            }
            write("src/main.rs", &text);
            let (got, said) = build();
            assert_eq!(got, expect(), "{triple}: after `{from}` became `{to}`");
            assert!(without_cargo(&said), "{triple}: `{to}` asked cargo:\n{said}");
            let was = said.contains("ftlr: patched");
            assert!(said.contains("ftlr: went on from an image") || was, "{triple}: `{to}` was built from nothing:\n{said}");
            assert_eq!(was, patched, "{triple}: `{to}`:\n{said}");
        }
        for (k, (file, from, to)) in FOR_CARGO.into_iter().enumerate() {
            let old = std::fs::read_to_string(dir.join(file)).unwrap();
            assert_eq!(old.matches(from).count(), 1, "`{from}` in {file}");
            write(file, &old.replace(from, to));
            let (got, said) = build();
            assert!(!without_cargo(&said), "{triple}: {file} changed, and cargo was not asked:\n{said}");
            assert_eq!(got, expect(), "{triple}: after {file} changed");
            // And the next change of a body goes without it again.
            let word = format!("work{k}");
            text = text.replacen(if k == 0 { "println!(\"work " } else { "println!(\"work" }, &format!("println!(\"work{k} "), 1);
            write("src/main.rs", &text);
            let (got, said) = build();
            assert!(without_cargo(&said) && got.contains(&word), "{triple}: `{word}` after {file}:\n{said}");
            assert_eq!(got, expect());
        }
        // What the build script wrote is looked at, too, whoever changes it.
        let made = find(&dir.join("target/ftlr"), "made.rs").expect("the build script wrote it");
        std::fs::write(&made, std::fs::read_to_string(&made).unwrap().replace(" two", " own")).unwrap();
        text = text.replacen("println!(\"table ", "println!(\"tables ", 1);
        write("src/main.rs", &text);
        // What it says now is not what rustc's does, which has a file of its own.
        let last = elsewhere().map(|to| to.join(triple).join("kept").join(format!("{:02}", kept.get())));
        let (_, said) = build();
        last.iter().for_each(|f| ["exe", "txt"].iter().for_each(|e| _ = std::fs::remove_file(f.with_extension(e))));
        assert!(!without_cargo(&said), "{triple}: {} changed, and cargo was not asked:\n{said}", made.display());
        // With a runner only cargo knows how to start the program.
        if triple.contains("windows") && elsewhere().is_none() {
            text = text.replacen("println!(\"tables ", "println!(\"table ", 1);
            write("src/main.rs", &text);
            let mut c = ftlr(&["run", "--target", triple]);
            c.env(format!("CARGO_TARGET_{}_RUNNER", triple.to_uppercase().replace('-', "_")), "wine").env("WINEDEBUG", "-all");
            // The first one with this variable has no record yet.
            good(&mut c);
            text = text.replacen("println!(\"table ", "println!(\"tabled ", 1);
            write("src/main.rs", &text);
            let out = good(&mut c);
            assert!(!without_cargo(&String::from_utf8_lossy(&out.stderr)));
            assert!(String::from_utf8_lossy(&out.stdout).contains("tabled"));
        }
    }
}
