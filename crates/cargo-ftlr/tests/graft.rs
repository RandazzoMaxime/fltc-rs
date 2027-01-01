//! Builds after changes of bodies write into the linked program instead of linking it again. Each step is
//! compared with rustc, and whether it was written or linked is as expected.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const MAIN: &str = r#"use std::cell::Cell;
thread_local! { static SEEN: Cell<u32> = const { Cell::new(5) }; }
static NOISE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
struct Noisy(&'static str);
impl Drop for Noisy { fn drop(&mut self) { println!("drop {}", self.0); } }
trait Say { fn say(&self) -> String; }
struct A;
impl Say for A { fn say(&self) -> String { "A".into() } }
struct B(u8);
impl Say for B { fn say(&self) -> String { format!("B{}", self.0) } }
extern "C" { fn getppid() -> i32; }

fn work(n: u32) -> u32 {
    n + 1
}
fn risky(n: u32) -> u32 {
    let _kept = Noisy("risky");
    if n > 2 { panic!("too much: {n}"); }
    n
}
fn make(n: u8) -> Box<dyn Say> {
    let _ = n;
    Box::new(A)
}
fn local() -> u32 {
    SEEN.with(|s| s.get())
}
fn traced() -> bool {
    std::backtrace::Backtrace::force_capture().to_string().contains("::traced")
}
fn lib() -> bool {
    true
}
fn main() {
    println!("work {}", work(1));
    let caught = std::panic::catch_unwind(|| risky(3));
    println!("caught {} {}", caught.is_err(), risky(1));
    println!("say {}", make(7).say());
    println!("local {}", local());
    println!("traced {}", traced());
    println!("lib {}", lib());
    NOISE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    println!("noise {}", NOISE.load(std::sync::atomic::Ordering::Relaxed));
    if std::env::var_os("WAIT").is_some() {
        println!("waiting");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        println!("after {}", work(1));
    }
}
"#;

fn run(c: &mut Command) -> Output {
    let out = c.output().unwrap();
    assert!(out.status.success(), "{c:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}

struct Package {
    dir: PathBuf,
    target: PathBuf,
    cargo: std::ffi::OsString,
}

impl Package {
    fn command(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.dir).env("CARGO_TARGET_DIR", self.dir.join("target")).env_remove("CARGO_INCREMENTAL");
        c.env_remove("CI").env_remove("TF_BUILD");
        c
    }
    fn ftlr(&self) -> Command {
        let mut c = self.command(&self.target.join("release/cargo-ftlr"));
        c.env("FTLR_HOME", self.target.join("ftlr-home")).env("CARGO", &self.cargo).env("FTLR_WAIT", "1");
        // The other tests leave some, too.
        c.env("FTLR_KEPT", "100");
        c.env("FTLR_TIMES", self.dir.join("times")).env("FTLR_GRAFT", "1").env_remove("FTLR_DIRECT").arg("build");
        c
    }
    fn change(&self, from: &str, to: &str) {
        let path = self.dir.join("src/main.rs");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(from).count(), 1, "`{from}`");
        std::fs::write(&path, text.replace(from, to)).unwrap();
    }
    fn output(&self, of: &str) -> String {
        String::from_utf8(run(&mut Command::new(self.dir.join("target").join(of).join("grafted"))).stdout).unwrap()
    }
    /// Builds with ftlr and tells whether the program was written into.
    fn build(&self, c: &mut Command) -> (bool, String) {
        let times = self.dir.join("times");
        let _ = std::fs::remove_file(&times);
        run(c);
        let times = std::fs::read_to_string(&times).unwrap_or_default();
        (times.lines().any(|l| l.trim_start().starts_with("grafted ")), times)
    }
    fn step(&self, from: &str, to: &str, grafted: bool) {
        self.change(from, to);
        let (was, times) = self.build(&mut self.ftlr());
        run(self.command(Path::new(&self.cargo)).arg("build"));
        assert_eq!(self.output("debug"), self.output("ftlr/debug"), "with {to}\n{times}");
        assert_eq!(was, grafted, "with {to}\n{times}");
    }
}

#[test]
fn writes_into_the_program() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap().to_path_buf();
    run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(&target));
    let p = Package { dir: target.join("graft"), target, cargo };
    let _ = std::fs::remove_dir_all(&p.dir);
    std::fs::create_dir_all(p.dir.join("src")).unwrap();
    std::fs::write(p.dir.join("Cargo.toml"), "[package]\nname = \"grafted\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n").unwrap();
    std::fs::write(p.dir.join("src/main.rs"), MAIN).unwrap();
    let (grafted, times) = p.build(&mut p.ftlr());
    assert!(!grafted, "{times}");

    // One after the other, each in place of the one before.
    p.step("n + 1\n", "n + 10\n", true);
    // A panic through a function that was written, with something to destroy on the way.
    p.step("too much: {n}", "far too much: {n}", true);
    // A table of a trait that the program did not have.
    p.step("let _ = n;\n    Box::new(A)", "Box::new(B(n))", true);
    // A variable of the thread.
    p.step("SEEN.with(|s| s.get())", "SEEN.with(|s| s.get() + 1)", true);
    // The name of a function that was written, in a backtrace.
    p.step("force_capture().to_string().contains(\"::traced\")", "force_capture().to_string().contains(\"grafted::traced\")", true);
    assert!(p.output("ftlr/debug").contains("traced true"));
    p.step("n + 10\n", "n + 100\n", true);
    // Back to how it was: the jump of the last build is gone.
    p.step("n + 100\n", "n + 1\n", true);
    // As it was: a program that is linked names a function that was made again by a number.
    p.step("force_capture().to_string().contains(\"grafted::traced\")", "force_capture().to_string().contains(\"::traced\")", true);
    // A function of the C library that the program did not have: linked, and written into after that again.
    p.step("    true\n", "    unsafe { getppid() > 0 }\n", false);
    p.step("n + 1\n", "n + 2\n", true);
    p.step("unsafe { getppid() > 0 }", "unsafe { getppid() > 1 }", true);
    // Without the record that spares cargo.
    p.change("n + 2\n", "n + 3\n");
    let (grafted, times) = p.build(p.ftlr().env("FTLR_DIRECT", "0"));
    assert!(grafted, "{times}");
    run(p.command(Path::new(&p.cargo)).arg("build"));
    assert_eq!(p.output("debug"), p.output("ftlr/debug"));

    // A program that runs keeps its file.
    let mut running = Command::new(p.dir.join("target/ftlr/debug/grafted"));
    let mut running = running.env("WAIT", "1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut lines = BufReader::new(running.stdout.take().unwrap()).lines().map(Result::unwrap);
    assert!(lines.any(|l| l == "waiting"));
    p.step("n + 3\n", "n + 4\n", true);
    drop(running.stdin.take());
    assert_eq!(lines.next().as_deref(), Some("after 4"), "the program that ran has changed");
    assert!(running.wait().unwrap().success());

    // Stopped while the program is written: it is linked the next time.
    p.change("n + 4\n", "n + 5\n");
    assert!(!p.ftlr().env("FTLR_GRAFT", "die").output().unwrap().status.success());
    let (grafted, times) = p.build(&mut p.ftlr());
    assert!(!grafted && times.contains("no graft: there is no journal"), "{times}");
    run(p.command(Path::new(&p.cargo)).arg("build"));
    assert_eq!(p.output("debug"), p.output("ftlr/debug"), "after a build that was stopped");
    p.step("n + 5\n", "n + 6\n", true);

    // Turned off.
    p.change("n + 6\n", "n + 7\n");
    let (grafted, times) = p.build(p.ftlr().env("FTLR_GRAFT", "0"));
    assert!(!grafted, "{times}");
    run(p.command(Path::new(&p.cargo)).arg("build"));
    assert_eq!(p.output("debug"), p.output("ftlr/debug"), "without grafts");
}
