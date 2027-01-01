//! Two directories with the same sources, as two worktrees. The first build in the second one starts from the
//! image of the first, and its program must print what rustc's does there.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FILES: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"app\", \"plain\", \"placed\", \"made\", \"macros\"]\nresolver = \"2\"\n"),
    (
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nplain = { path = \"../plain\" }\nplaced = { path = \"../placed\" }\nmade = { path = \"../made\" }\nmacros = { path = \"../macros\" }\n",
    ),
    ("plain/Cargo.toml", "[package]\nname = \"plain\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    ("placed/Cargo.toml", "[package]\nname = \"placed\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    ("made/Cargo.toml", "[package]\nname = \"made\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    ("macros/Cargo.toml", "[package]\nname = \"macros\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\nproc-macro = true\n"),
    (
        "macros/src/lib.rs",
        r#"use proc_macro::TokenStream;
#[proc_macro_derive(Name)]
pub fn name(item: TokenStream) -> TokenStream {
    let mut words = item.into_iter().skip_while(|t| t.to_string() != "struct").skip(1);
    let name = words.next().unwrap();
    format!("impl {name} {{ pub fn name() -> &'static str {{ \"the {name}\" }} }}").parse().unwrap()
}
"#,
    ),
    (
        "plain/src/lib.rs",
        r#"pub fn twice(n: u32) -> u32 { n * 2 }
pub fn text() -> &'static str { include_str!("data.txt") }
pub fn fails(n: u32) -> u32 {
    if n > 1 { panic!("too much") }
    n
}
pub fn source() -> &'static str { file!() }
"#,
    ),
    ("plain/src/data.txt", "data of both\n"),
    // Has the name of its directory in the code of its functions, and the program uses it.
    (
        "placed/src/lib.rs",
        r#"macro_rules! at { () => { env!("CARGO_MANIFEST_DIR") } }
pub fn here() -> &'static str { env!("CARGO_MANIFEST_DIR") }
pub fn with<T: std::fmt::Display>(t: T) -> String { format!("{t} {}", at!()) }
pub fn lazily() -> String { (|| env!("CARGO_MANIFEST_DIR").to_string())() }
pub fn behind() -> &'static &'static str { &env!("CARGO_MANIFEST_DIR") }
pub fn joined() -> &'static str { concat!(env!("CARGO_MANIFEST_DIR"), "/src") }
pub fn length() -> usize { env!("CARGO_MANIFEST_DIR").len() }
pub fn maybe() -> Option<&'static str> { option_env!("CARGO_MANIFEST_DIR") }
pub fn by() -> &'static str { env!("PLACED_BY") }
"#,
    ),
    // Has the name of its directory in the program, so that it is not for another one.
    ("placed/build.rs", "fn main() {\n    println!(\"cargo:rustc-env=PLACED_BY={}\", env!(\"CARGO_MANIFEST_DIR\"));\n}\n"),
    (
        "made/build.rs",
        "fn main() {\n    println!(\"cargo:rerun-if-changed=numbers.txt\");\n    let text = std::fs::read_to_string(\"numbers.txt\").unwrap();\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{out}/numbers.rs\"), format!(\"pub const NUMBERS: &[u32] = &[{}];\\n\", text.trim())).unwrap();\n}\n",
    ),
    ("made/numbers.txt", "1, 2, 3\n"),
    (
        "made/src/lib.rs",
        "include!(concat!(env!(\"OUT_DIR\"), \"/numbers.rs\"));\npub fn sum() -> u32 { NUMBERS.iter().sum() }\npub fn out() -> &'static str { env!(\"OUT_DIR\") }\n",
    ),
    (
        "app/src/main.rs",
        r#"#[derive(macros::Name)]
struct Thing;
fn main() {
    println!("{} {} {}", Thing::name(), plain::twice(21), made::sum());
    println!("{}", plain::text().trim());
    println!("{} {} {}", placed::here(), placed::with(1), placed::by());
    println!("{} {} {}", placed::lazily(), placed::behind(), placed::joined());
    println!("{} {:?} {}", placed::length(), placed::maybe(), made::out().split("/target/").next().unwrap());
    println!("{}", plain::source());
    println!("{}", std::panic::catch_unwind(|| plain::fails(2)).is_err());
}
"#,
    ),
];

fn run(c: &mut Command) -> Output {
    let out = c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"));
    assert!(out.status.success(), "{c:?}:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}

struct Tree<'a> {
    dir: PathBuf,
    built: &'a Path,
    cargo: &'a std::ffi::OsStr,
}

impl Tree<'_> {
    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.dir).env_remove("CARGO_TARGET_DIR").env_remove("CARGO_INCREMENTAL");
        // Cargo turns incremental builds off where these are set.
        c.env_remove("CI").env_remove("TF_BUILD");
        c
    }
    fn build(&self) -> (String, String) {
        let (ok, said, steps) = self.ftlr("build");
        assert!(ok, "{said}");
        (said, steps)
    }
    /// Builds or checks with ftlr, and tells whether that worked, what it said and what its steps were.
    fn ftlr(&self, what: &str) -> (bool, String, String) {
        let times = self.dir.join("times");
        let _ = std::fs::remove_file(&times);
        let mut c = self.command(self.built.join("release/cargo-ftlr"));
        c.env("FTLR_HOME", self.built.join("worktrees-home")).env("CARGO", self.cargo).env("FTLR_WAIT", "1");
        c.env("FTLR_KEPT", "100").env("FTLR_GRAFT", "1").env("FTLR_DIRECT", "0").env("FTLR_TIMES", &times);
        let out = c.arg(what).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned(), std::fs::read_to_string(times).unwrap_or_default())
    }
    /// The program as ftlr made it prints what rustc's does.
    fn is_right(&self, when: &str) -> String {
        run(self.command(self.cargo).args(["build", "-q"]));
        let of = |dir: &str| String::from_utf8(run(&mut Command::new(self.dir.join("target").join(dir).join("app"))).stdout).unwrap();
        let out = of("ftlr/debug");
        assert_eq!(of("debug"), out, "{when}");
        out
    }
    fn change(&self, file: &str, from: &str, to: &str) {
        let path = self.dir.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(from).count(), 1, "`{from}` in {file}");
        std::fs::write(path, text.replace(from, to)).unwrap();
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let name = e.file_name();
        if name == "target" || name == "times" {
            continue;
        }
        if e.file_type().unwrap().is_dir() {
            copy(&e.path(), &to.join(name));
        } else {
            // New times, as a checkout gives.
            std::fs::write(to.join(name), std::fs::read(e.path()).unwrap()).unwrap();
        }
    }
}

#[test]
fn a_new_worktree_goes_on_from_the_image_of_another() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let built = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).parent().unwrap().to_path_buf();
    run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(&built));
    let at = built.join("worktrees");
    let _ = std::fs::remove_dir_all(&at);
    let _ = std::fs::remove_dir_all(built.join("worktrees-home"));
    let tree = |name: &str| Tree { dir: at.join(name), built: &built, cargo: &cargo };
    let first = tree("first");
    for (file, text) in FILES {
        let path = first.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    copy(&first.dir, &tree("second").dir);
    first.build();
    first.is_right("in the first");
    assert!(first.ftlr("check").0);

    let second = tree("second");
    let (said, steps) = second.build();
    // All crates are taken; the functions that name a directory are made again.
    assert!(said.contains("ftlr: patched"), "{said}\n{steps}");
    assert!(steps.contains("5 of 5 crates are as in the image"), "{steps}");
    // The macro and the build script of `made` are the programs that the first one left.
    assert!(steps.contains("taken macros") && steps.matches("taken build_script_build").count() == 1, "{steps}");
    let out = second.is_right("in the second");
    assert!(out.contains("second/placed") && !out.contains("/first/"), "{out}");
    let (ok, said, steps) = second.ftlr("check");
    // What is checked is not taken: `placed`, `made` with its `OUT_DIR`, and the program are checked again.
    assert!(ok && steps.contains("3 of 5 crates are as in the image"), "{said}\n{steps}");

    // A body in the second takes the short way, and is written into the program.
    second.change("plain/src/lib.rs", "n * 2 ", "n * 3 ");
    let (said, steps) = second.build();
    assert!(said.contains("ftlr: patched"), "{said}\n{steps}");
    assert!(steps.contains("grafted"), "{steps}");
    let out = second.is_right("after a change in the second");
    assert!(out.contains(" 63 ") && out.contains("second/placed") && !out.contains("/first/"), "{out}");

    // The first changes, and a third one starts with what differs from both.
    first.change("plain/src/lib.rs", "\"too much\"", "\"far too much\"");
    first.change("made/numbers.txt", "1, 2, 3", "4, 5, 6");
    first.build();
    first.is_right("after changes in the first");
    let third = tree("third");
    copy(&second.dir, &third.dir);
    third.change("plain/src/data.txt", "of both", "of the third");
    third.change("app/src/main.rs", "println!(\"{}\", plain::source());", "println!(\"at {}\", plain::source());");
    // A change that takes the whole way: what cannot be patched is compiled.
    third.change("plain/src/lib.rs", "pub fn source", "pub struct S;\nimpl Drop for S {\n    fn drop(&mut self) {}\n}\npub fn source");
    let (said, steps) = third.build();
    assert!(said.contains("went on from an image"), "{said}\n{steps}");
    let out = third.is_right("in the third");
    assert!(out.contains("data of the third") && out.contains("third/placed") && out.contains(" 63 6"), "{out}");
    assert!(!out.contains("/first/") && !out.contains("/second/"), "{out}");

    // Without the directory that the image came from.
    let fourth = tree("fourth");
    copy(&second.dir, &fourth.dir);
    fourth.change("plain/src/lib.rs", "n * 3 ", "n * 4 ");
    let (said, steps) = fourth.build();
    assert!(said.contains("went on from an image"), "{said}\n{steps}");
    std::fs::remove_dir_all(&first.dir).unwrap();
    std::fs::remove_dir_all(&second.dir).unwrap();
    std::fs::remove_dir_all(&third.dir).unwrap();
    assert!(fourth.is_right("in the fourth").contains(" 84 "));
    fourth.change("plain/src/lib.rs", "n * 4 ", "n * \"5\" ");
    let (ok, said, steps) = fourth.ftlr("check");
    assert!(!ok && said.contains("plain/src/lib.rs"), "{said}\n{steps}");
    fourth.change("plain/src/lib.rs", "n * \"5\" ", "n * 5 ");
    let (said, steps) = fourth.build();
    assert!(said.contains("ftlr: patched"), "{said}\n{steps}");
    assert!(fourth.is_right("after the others are gone").contains(" 105 "));

    // A constant with the directory is not made again by a patch: its crate and those that use it are compiled.
    // With an impl, which takes the whole way and leaves an image that has the constant.
    fourth.change(
        "placed/src/lib.rs",
        "pub fn here()",
        "pub const AT: &str = env!(\"CARGO_MANIFEST_DIR\");\npub struct S;\nimpl Drop for S {\n    fn drop(&mut self) {}\n}\npub fn here()",
    );
    fourth.change("app/src/main.rs", "println!(\"{} {} {}\", placed::here()", "println!(\"{}\", placed::AT);\n    println!(\"{} {} {}\", placed::here()");
    fourth.build();
    fourth.is_right("with a constant");
    let fifth = tree("fifth");
    copy(&fourth.dir, &fifth.dir);
    let (said, steps) = fifth.build();
    assert!(said.contains("went on from an image") && steps.contains("has a path of the build in its code"), "{said}\n{steps}");
    let out = fifth.is_right("in the fifth");
    assert!(out.contains("fifth/placed") && !out.contains("/fourth/"), "{out}");

    // Local programs of which a source changed are compiled again.
    let sixth = tree("sixth");
    copy(&fifth.dir, &sixth.dir);
    sixth.change("macros/src/lib.rs", "\\\"the {name}\\\"", "\\\"one {name}\\\"");
    sixth.change("made/build.rs", "text.trim())", "text.trim().replace('1', \"7\"))");
    let (said, steps) = sixth.build();
    assert!(!steps.contains("taken macros") && !steps.contains("taken build_script_build"), "{said}\n{steps}");
    assert!(sixth.is_right("in the sixth").contains("one Thing"));
    std::fs::remove_dir_all(&at).unwrap();
}
