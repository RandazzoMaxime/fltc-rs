//! `cargo ftlr check` on a workspace that changes step by step: what it finds, also after it went on from
//! an image, and what it says to people and to tools.

use std::path::Path;
use std::process::Command;

const UTIL: &str = "pub struct Point {
    pub x: i32,
}

pub fn double(p: &Point) -> i32 {
    p.x * 2
}

#[cfg(test)]
mod tests {
    #[test]
    fn doubles() {
        assert_eq!(super::double(&super::Point { x: 1 }), 2);
    }
}
";
const APP: &str = "use util::{Point, double};

fn main() {
    println!(\"{}\", double(&Point { x: 3 }));
}
";

const CORRECT: &str = "pub struct S { x: i32, y: i32 }
pub fn boxed(mut b: Box<S>) {
    let r = &mut b.x;
    let c = || b.y;
    c();
    *r = 1;
}
pub struct Names<'a> { all: &'a Vec<u32> }
pub struct Low<'a> { names: Names<'a> }
pub struct Items<'x, 'a> { low: &'x mut Low<'a>, count: u32 }
impl Items<'_, '_> {
    fn add(&mut self) {
        self.count += 1;
    }
    pub fn all(&mut self) {
        let odd = |n: u32| !self.low.names.all.contains(&n);
        for k in 0..3 {
            if odd(k) {
                self.add();
            }
        }
    }
}
pub fn guard(mut x: Option<Option<u32>>) {
    match x {
        Some(ref mut y) if let Some(ref z) = *y => {
            let _z: &u32 = z;
            let _y: &mut Option<u32> = y;
        }
        _ => {}
    }
}
pub struct Holds<'a> { all: &'a [String], one: Option<&'a String> }
pub fn longer(k: u32) -> usize {
    let of = |k: u32| k.to_string();
    let h = match k {
        1 => Holds { all: &[of(1), of(2)], one: Some(&of(3)) },
        _ => Holds { all: &[of(4)], one: None },
    };
    h.all.len() + h.one.map_or(0, String::len)
}
pub trait Late where Self: 'static { fn late(&self) {} }
pub struct Asks<T>(T) where T: 'static;
impl<T> Asks<T> where T: Copy {
    pub fn boxed(self) -> Box<dyn std::any::Any> { Box::new(self) }
}
pub struct Sized_<T, const N: usize>([T; N]);
impl<T, const N: usize> Sized_<T, N> where T: Copy + 'static {
    pub fn boxed(self) -> Box<dyn std::any::Any> { Box::new(self) }
}
pub fn late<L: Late>(x: L) -> Box<dyn std::any::Any> { Box::new(x) }

pub fn one()";

/// A file, what to replace there, the exit code, and what the output has to have.
type Step = (&'static str, &'static str, &'static str, i32, &'static str);

const STEPS: [Step; 56] = [
    ("util/src/lib.rs", "", "", 0, "Checked 4 local crates"),
    ("util/src/lib.rs", "p.x * 2", "p.x * 3", 0, "2 bodies anew"),
    ("util/src/lib.rs", "p.x * 3", "p.x * 4", 0, "2 bodies anew"),
    (
        "util/src/lib.rs",
        "    p.x * 4",
        "    let y: i32 = true;\n    p.x * y",
        101,
        "error[E0308]: mismatched types: expected `i32`, found `bool`\n --> util/src/lib.rs:6:18",
    ),
    ("app/src/main.rs", "double(&Point { x: 3 })", "double(&Point { x: 4 })", 101, "could not check `util` (lib"),
    ("util/src/lib.rs", "= true;", "= 4;", 0, "Checked 4 local crates"),
    ("app/src/main.rs", "x: 4 })", "x: nothing })", 101, "error[E0425]: cannot find `nothing`\n --> app/src/main.rs:4:39\n"),
    ("app/src/main.rs", "x: nothing })", "x: 4 })", 0, "Checked 4 local crates"),
    ("util/src/lib.rs", "pub fn double", "pub fn one() -> i32 {\n    1\n}\n\npub fn double", 0, "Checked 4 local crates"),
    // Borrows and moves, after a patch and when nothing changed since.
    ("util/src/lib.rs", "    p.x * y", "    let mut v = vec![1];\n    let first = &v[0];\n    v.push(2);\n    p.x * y * first", 101, "error[E0502]"),
    ("util/src/lib.rs", "", "", 101, " --> util/src/lib.rs:13:5"),
    ("util/src/lib.rs", "    v.push(2);\n", "", 0, "Checked 4 local crates"),
    // Another signature: the callers are wrong now, in another crate too.
    ("util/src/lib.rs", "double(p: &Point) -> i32", "double(p: &Point, _: u8) -> i32", 101, "error[E0061]"),
    ("util/src/lib.rs", "double(p: &Point, _: u8) -> i32", "double(p: &Point) -> i32", 0, "Checked 4 local crates"),
    // Something private, which only the resolver sees.
    ("util/src/lib.rs", "pub fn one()", "mod inner {\n    fn hidden() {}\n}\n\npub fn one()", 0, "Checked 4 local crates"),
    ("util/src/lib.rs", "    1\n}", "    inner::hidden();\n    1\n}", 101, "error[E0603]: function `hidden` is private"),
    ("util/src/lib.rs", "    inner::hidden();\n", "", 0, "Checked 4 local crates"),
    // What was once refused although rustc accepts it.
    ("util/src/lib.rs", "pub fn one()", CORRECT, 0, "Checked 4 local crates"),
    // An error in an item that comes and goes.
    (
        "util/src/lib.rs",
        "pub fn one()",
        "pub fn two(v: &mut Vec<i32>) -> &i32 {\n    v.push(1);\n    let r = &v[0];\n    v.clear();\n    r\n}\n\npub fn one()",
        101,
        "error[E0502]",
    ),
    ("util/src/lib.rs", "    v.clear();\n", "", 0, "Checked 4 local crates"),
    // What `impl Trait` hides: the same type, and another one.
    ("util/src/lib.rs", "pub fn one()", "pub fn shown() -> impl std::fmt::Display {\n    11\n}\n\npub fn one()", 0, "Checked 4 local crates"),
    ("util/src/lib.rs", "    11\n", "    12\n", 0, "bodies anew"),
    ("util/src/lib.rs", "    12\n", "    let n: i32 = 'c';\n    12\n", 101, "error[E0308]"),
    ("util/src/lib.rs", "    let n: i32 = 'c';\n    12\n", "    \"twelve\"\n", 0, "Checked 4 local crates"),
    // Another field, which a constructor in another crate does not give.
    ("util/src/lib.rs", "    pub x: i32,\n}", "    pub x: i32,\n    pub y: i32,\n}", 101, "error[E0063]"),
    ("util/src/lib.rs", "    pub y: i32,\n", "", 0, "Checked 4 local crates"),
    // An impl that comes, and an error in it.
    (
        "util/src/lib.rs",
        "pub fn one()",
        "impl Point {\n    pub fn thrice(&self) -> i32 {\n        self.x * 3\n    }\n}\n\npub fn one()",
        0,
        "Checked 4 local crates",
    ),
    ("util/src/lib.rs", "        self.x * 3\n", "        let b: bool = self.x;\n        3\n", 101, "error[E0308]"),
    ("util/src/lib.rs", "        let b: bool = self.x;\n        3\n", "        self.x * 3\n", 0, "Checked 4 local crates"),
    // Another value of a constant, which a type has to agree with.
    (
        "util/src/lib.rs",
        "pub fn one()",
        "const LEN: usize = 2;\n\npub fn array() -> usize {\n    let a: [u8; 2] = [0; LEN];\n    a.len()\n}\n\npub fn one()",
        0,
        "Checked 4 local crates",
    ),
    ("util/src/lib.rs", "LEN: usize = 2", "LEN: usize = 3", 101, "error[E0308]"),
    ("util/src/lib.rs", "LEN: usize = 3", "LEN: usize = 2", 0, "Checked 4 local crates"),
    // Another variant, which a `match` leaves out, and which goes again.
    (
        "util/src/lib.rs",
        "pub fn one()",
        "pub enum Way {\n    Up,\n    Left,\n}\n\npub fn way(w: Way) -> u8 {\n    use Way::{Left as West, Up as North};\n    match w {\n        North => 1,\n        West => 2,\n    }\n}\n\npub fn one()",
        0,
        "Checked 4 local crates",
    ),
    ("util/src/lib.rs", "    Left,\n}", "    Left,\n    Down,\n}", 101, "error[E0004]"),
    ("util/src/lib.rs", "        West => 2,\n", "        West => 2,\n        Way::Down => 3,\n", 0, "Checked 4 local crates"),
    ("util/src/lib.rs", "    Down,\n", "", 101, "error[E0599]"),
    ("util/src/lib.rs", "        Way::Down => 3,\n", "", 0, "Checked 4 local crates"),
    // A body with items of its own is typed again when a field of what it uses is another one.
    (
        "util/src/lib.rs",
        "pub fn one()",
        "pub fn local(p: &Point) -> i32 {\n    struct L {\n        a: i32,\n    }\n    let l = L { a: p.x };\n    l.a\n}\n\npub fn one()",
        0,
        "Checked 4 local crates",
    ),
    ("util/src/lib.rs", "    pub x: i32,\n}", "    pub x: i64,\n}", 101, "error[E0308]"),
    ("util/src/lib.rs", "    pub x: i64,\n}", "    pub x: i32,\n}", 0, "Checked 4 local crates"),
    // A closure behind `impl Trait`, which keeps its number.
    ("util/src/lib.rs", "pub fn one()", "pub fn adder(n: i32) -> impl Fn(i32) -> i32 {\n    move |y| y + n\n}\n\npub fn one()", 0, "Checked 4 local crates"),
    ("util/src/lib.rs", "|y| y + n\n", "|y| y + n + 1\n", 0, "bodies anew"),
    ("util/src/lib.rs", "|y| y + n + 1\n", "|y| y + n + true\n", 101, "error[E0277]"),
    ("util/src/lib.rs", "|y| y + n + true\n", "|y| y + n\n", 0, "Checked 4 local crates"),
    // An impl of a trait that was lacked, and then comes.
    ("util/src/lib.rs", "pub fn one()", "pub fn made(n: i32) -> Point {\n    n.into()\n}\n\npub fn one()", 101, "error[E0277]"),
    (
        "util/src/lib.rs",
        "pub fn one()",
        "impl From<i32> for Point {\n    fn from(x: i32) -> Point {\n        Point { x }\n    }\n}\n\npub fn one()",
        0,
        "Checked 4 local crates",
    ),
    ("util/src/lib.rs", "pub fn one()", "impl Default for Point {\n    fn default() -> Point {\n        Point { x: 0 }\n    }\n}\n\npub fn one()", 0, "anew"),
    // Items that are missing, an impl there twice, and one of types of others.
    ("util/src/lib.rs", "pub fn one()", "impl std::str::FromStr for Point {}\n\npub fn one()", 101, "error[E0046]"),
    ("util/src/lib.rs", "impl std::str::FromStr for Point {}\n\n", "", 0, "Checked 4 local crates"),
    (
        "util/src/lib.rs",
        "pub fn one()",
        "impl Default for Point {\n    fn default() -> Point {\n        Point { x: 1 }\n    }\n}\n\npub fn one()",
        101,
        "error[E0119]",
    ),
    ("util/src/lib.rs", "impl Default for Point {\n    fn default() -> Point {\n        Point { x: 1 }\n    }\n}\n\n", "", 0, "Checked 4 local crates"),
    (
        "util/src/lib.rs",
        "pub fn one()",
        "impl std::fmt::Display for Vec<i32> {\n    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        Ok(())\n    }\n}\n\npub fn one()",
        101,
        "error[E0117]",
    ),
    (
        "util/src/lib.rs",
        "impl std::fmt::Display for Vec<i32> {\n    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        Ok(())\n    }\n}\n\n",
        "",
        0,
        "Checked 4 local crates",
    ),
    // A reference clones to what it refers to once that is `Clone` itself.
    ("util/src/lib.rs", "pub fn one()", "pub struct Q;\n\npub fn same(q: &Q) -> &Q {\n    q.clone()\n}\n\npub fn one()", 0, "Checked 4 local crates"),
    ("util/src/lib.rs", "pub fn one()", "impl Clone for Q {\n    fn clone(&self) -> Q {\n        Q\n    }\n}\n\npub fn one()", 101, "error[E0308]"),
    ("util/src/lib.rs", "impl Clone for Q {\n    fn clone(&self) -> Q {\n        Q\n    }\n}\n\n", "", 0, "Checked 4 local crates"),
];

#[test]
fn check_finds_errors_after_changes() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap().to_path_buf();
    let built = Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(&target).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

    let dir = target.join("check-test");
    let _ = std::fs::remove_dir_all(&dir);
    let package = |name: &str, more: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{more}");
    let files = [
        ("Cargo.toml", "[workspace]\nmembers = [\"app\", \"util\"]\nresolver = \"3\"\n".to_string()),
        ("util/Cargo.toml", package("util", "")),
        ("util/src/lib.rs", UTIL.to_string()),
        ("app/Cargo.toml", package("app", "[dependencies]\nutil = { path = \"../util\" }\n")),
        ("app/src/main.rs", APP.to_string()),
    ];
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let check = |more: &[&str]| {
        let mut c = Command::new(target.join("release/cargo-ftlr"));
        c.current_dir(&dir).args(["check", "--all-targets", "--color=never"]).args(more).env("CARGO_TARGET_DIR", dir.join("target"));
        c.env("FTLR_HOME", target.join("ftlr-home")).env("CARGO", &cargo).env("FTLR_WAIT", "1");
        c.output().unwrap()
    };
    for (k, (file, from, to, code, said)) in STEPS.into_iter().enumerate() {
        let path = dir.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        if !from.is_empty() {
            assert_eq!(text.matches(from).count(), 1, "`{from}` in {file}");
            std::fs::write(&path, text.replace(from, to)).unwrap();
        }
        let out = check(&[]);
        let shown = String::from_utf8_lossy(&out.stderr);
        assert_eq!((out.status.code(), shown.contains(said)), (Some(code), true), "step {k}, wanted {said:?}:\n{shown}");
    }
    // For tools, in the form of cargo.
    let path = dir.join("app/src/main.rs");
    std::fs::write(&path, APP.replace("x: 3", "x: true")).unwrap();
    let out = check(&["--message-format=json"]);
    let text = String::from_utf8_lossy(&out.stdout);
    let found = text.lines().find(|l| l.contains("\"reason\":\"compiler-message\"")).unwrap_or_else(|| panic!("{text}"));
    assert!(found.contains("\"level\":\"error\"") && found.contains("\"file_name\":\"app/src/main.rs\"") && found.contains("\"line_start\":4"), "{found}");
    assert!(text.trim_end().ends_with("{\"reason\":\"build-finished\",\"success\":false}"), "{text}");
}

/// The lints of our own, with levels from the command and from attributes, again after a change of a body.
#[test]
fn clippy_lints_after_changes() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clippy-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"linted\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n").unwrap();
    let main = "fn unused() {}\n#[deny(clippy::unwrap_used)]\nfn one(v: Option<u32>) -> u32 {\n    v.map_or(0, |x| x * 2)\n}\nfn main() {\n    let a = 2.0;\n    let _ = !(a > 1.0);\n    one(None);\n}\n";
    std::fs::write(dir.join("src/main.rs"), main).unwrap();
    let clippy = |more: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cargo-ftlr"));
        c.current_dir(&dir).args(["clippy", "--color=never"]).args(more).env("CARGO_TARGET_DIR", dir.join("target"));
        let out = c.output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (code, said) = clippy(&[]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("function `unused` is never used") && said.contains("negated comparison"), "{said}");
    assert!(said.contains("generated 2 warnings"), "{said}");
    let (code, said) = clippy(&["--", "-D", "warnings"]);
    assert_eq!(code, 101, "{said}");
    std::fs::write(dir.join("src/main.rs"), main.replace("v.map_or(0, |x| x * 2)", "v.unwrap()")).unwrap();
    let (code, said) = clippy(&[]);
    assert_eq!(code, 101, "{said}");
    assert!(said.contains("used `unwrap()` on an `Option` value") && said.contains("is never used"), "{said}");
}

/// What needs the whole crate: what other crates see, and what nothing refers to, also after functions came
/// and went.
#[test]
fn clippy_looks_at_whole_crates_after_changes() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clippy-whole-test");
    let _ = std::fs::remove_dir_all(&dir);
    let package = |name: &str, more: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{more}");
    let lib = "#![warn(missing_docs)]\n//! Util.\nmod inner {\n    pub struct Shown;\n    pub struct Hidden;\n    impl Shown {\n        pub fn new() -> Shown { Shown }\n    }\n    impl Hidden {\n        pub fn len(&self) -> usize { 0 }\n    }\n}\npub use inner::Shown;\n/// Counts.\npub fn count(v: &[u8]) -> usize {\n    let _ = inner::Hidden;\n    v.len()\n}\n";
    let main = "fn main() {\n    let _ = (util::Shown::new(), util::count(&[]));\n}\n";
    let files = [
        ("Cargo.toml", "[workspace]\nmembers = [\"app\", \"util\"]\nresolver = \"3\"\n".to_string()),
        ("util/Cargo.toml", package("util", "")),
        ("util/src/lib.rs", lib.to_string()),
        ("app/Cargo.toml", package("app", "[dependencies]\nutil = { path = \"../util\" }\n")),
        ("app/src/main.rs", main.to_string()),
    ];
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let clippy = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cargo-ftlr"));
        c.current_dir(&dir).args(["clippy", "--color=never"]).env("CARGO_TARGET_DIR", dir.join("target")).env("FTLR_WAIT", "1");
        let out = c.output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let check = |said: &str| {
        assert!(said.contains("method `len` is never used"), "{said}");
        // `Shown` and `new`, which others name, and not `Hidden`.
        assert_eq!(said.matches("warning: missing documentation").count(), 2, "{said}");
    };
    let (code, said) = clippy();
    assert_eq!(code, 0, "{said}");
    check(&said);
    let path = dir.join("util/src/lib.rs");
    for (text, added) in [(format!("{lib}fn extra() {{}}\n"), true), (lib.to_string(), false), (format!("\n{lib}"), false)] {
        std::fs::write(&path, text).unwrap();
        let (code, said) = clippy();
        assert_eq!(code, 0, "{said}");
        check(&said);
        assert_eq!(said.contains("function `extra` is never used"), added, "{said}");
    }
}

/// What `clippy.toml` says is not to be used, also under another name.
#[test]
fn clippy_toml_disallows() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clippy-toml-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"barred\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n").unwrap();
    let toml = "# A comment with [brackets].\ndisallowed-methods = [\n    \"std::process::exit\", # why\n    { path = \"crate::Stack::push\", reason = \"no more, please\" },\n]\ndisallowed-types = [\"std::collections::HashMap\"]\ndisallowed-macros = [{ path = \"std::dbg\" }]\n";
    std::fs::write(dir.join("clippy.toml"), toml).unwrap();
    let main = "use std::collections::HashMap as Table;\nuse std::process::exit as leave;\nstruct Stack(Vec<u8>);\nimpl Stack {\n    fn push(&mut self, x: u8) {\n        self.0.push(x);\n    }\n}\nfn main() {\n    let t: Table<u8, u8> = Default::default();\n    let mut s = Stack(vec![]);\n    s.push(dbg!(t.len()) as u8);\n    if s.0.is_empty() {\n        leave(1);\n    }\n}\n";
    std::fs::write(dir.join("src/main.rs"), main).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_cargo-ftlr"));
    c.current_dir(&dir).args(["clippy", "--color=never"]).env("CARGO_TARGET_DIR", dir.join("target"));
    let out = c.output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    for wanted in [
        "use of a disallowed method `std::process::exit`",
        "use of a disallowed method `crate::Stack::push`",
        "no more, please",
        "use of a disallowed type `std::collections::HashMap`",
        "use of a disallowed macro `std::dbg`",
    ] {
        assert!(said.contains(wanted), "{wanted}:\n{said}");
    }
    // Once: what `Vec` has of the same name is not barred.
    assert_eq!(said.matches("disallowed method `crate::Stack::push`").count(), 1, "{said}");
}

/// A file that changes as soon as a command ended, while its image may still be written.
#[test]
fn a_change_right_after_a_command_is_seen() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("soon-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"soon\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n").unwrap();
    let write = |value: &str| {
        let main = format!("fn value() -> u32 {{\n    {value}\n}}\nfn main() {{\n    println!(\"{{}}\", value());\n}}\n");
        std::fs::write(dir.join("src/main.rs"), main).unwrap();
    };
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cargo-ftlr"));
        c.current_dir(&dir).args(args).arg("--color=never").env("CARGO_TARGET_DIR", dir.join("target"));
        for name in ["FTLR_WAIT", "CARGO_INCREMENTAL", "CI", "TF_BUILD"] {
            c.env_remove(name);
        }
        let out = c.output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    for k in 1..4 {
        for args in [&["run"][..], &["check"], &["clippy"]] {
            write(&k.to_string());
            let (ok, _, said) = run(args);
            assert!(ok, "{args:?}: {said}");
            write("\"one\"");
            let (ok, _, said) = run(args);
            assert!(!ok && said.contains("src/main.rs"), "{args:?} after a wrong change: {said}");
            write(&(k * 10).to_string());
            let (ok, out, said) = run(args);
            assert!(ok, "{args:?}: {said}");
            assert!(args[0] != "run" || out.trim() == (k * 10).to_string(), "{out}{said}");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
