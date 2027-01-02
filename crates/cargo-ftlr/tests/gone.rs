//! A build goes on from the image of another program, whose objects are removed on the way: only a few programs
//! keep theirs, and others of the same build may leave new ones meanwhile.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FILES: [(&str, &str); 4] = [
    ("Cargo.toml", "[package]\nname = \"gone\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n"),
    ("src/lib.rs", "pub fn all(n: u32) -> Vec<String> { (0..n).map(|k| format!(\"{k}\")).collect() }\n"),
    ("src/bin/first.rs", "fn main() { println!(\"first {:?}\", gone::all(2)); }\n"),
    ("src/bin/second.rs", "fn main() { println!(\"second {:?}\", gone::all(3)); }\n"),
];

fn run(c: &mut Command) -> Output {
    let out = c.output().unwrap();
    assert!(out.status.success(), "{c:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}

/// What the images of a program consist of.
fn images(dir: &Path, of: &str) -> Vec<PathBuf> {
    let inside = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let starts = |p: &Path, with: &str| p.file_name().unwrap().to_string_lossy().starts_with(with);
    let programs = inside(&dir.join("target/ftlr/debug/incremental")).into_iter().filter(|d| starts(d, of));
    programs.flat_map(|d| inside(&d)).filter(|p| starts(p, "image-")).collect()
}

#[test]
fn builds_without_an_image_that_is_gone() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap();
    run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target));
    let dir = target.join("gone");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src/bin")).unwrap();
    FILES.iter().for_each(|(file, text)| std::fs::write(dir.join(file), text).unwrap());
    let build = |program: &str| {
        let mut c = Command::new(target.join("release/cargo-ftlr"));
        c.current_dir(&dir).env("CARGO_TARGET_DIR", dir.join("target")).env_remove("CARGO_INCREMENTAL");
        c.env_remove("CI").env_remove("TF_BUILD");
        c.env("FTLR_HOME", target.join("ftlr-home")).env("CARGO", &cargo).env("FTLR_WAIT", "1").env("FTLR_KEPT", "100");
        let said = run(c.args(["build", "--bin", program]));
        let out = run(&mut Command::new(dir.join("target/ftlr/debug").join(program)));
        (String::from_utf8_lossy(&said.stderr).into_owned(), String::from_utf8(out.stdout).unwrap())
    };
    assert_eq!(build("first").1, "first [\"0\", \"1\"]\n");
    assert_eq!(build("second").1, "second [\"0\", \"1\", \"2\"]\n");

    // The second program has none of its own any more, and has to go on from that of the first.
    images(&dir, "second").iter().for_each(|f| std::fs::remove_file(f).unwrap());
    let change = |to: &str| {
        std::fs::write(dir.join("src/bin/second.rs"), FILES[3].1.replace("second", to)).unwrap();
        // A file that is as new as the build might have changed during it.
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    change("changed");
    let (said, out) = build("second");
    assert_eq!(out, "changed [\"0\", \"1\", \"2\"]\n");
    assert!(said.contains("went on from an image"), "the test does not test anything: {said}");

    // Now it loses the objects of that image.
    images(&dir, "second").iter().for_each(|f| std::fs::remove_file(f).unwrap());
    let objects: Vec<PathBuf> = images(&dir, "first").into_iter().filter(|f| f.extension().is_some_and(|e| e == "o")).collect();
    assert!(!objects.is_empty(), "the first program left no image");
    objects.iter().for_each(|o| std::fs::remove_file(o).unwrap());
    change("again");
    let (said, out) = build("second");
    assert_eq!(out, "again [\"0\", \"1\", \"2\"]\n");
    assert!(!said.contains("error"), "{said}");
    assert!(!images(&dir, "second").is_empty(), "it left no image of its own");
}
