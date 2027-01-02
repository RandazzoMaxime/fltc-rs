//! One call of the compiler by cargo.
//!
//! A library is not compiled by itself: what would be its `.rlib` notes how it was to be compiled.
//! A program is compiled with all that it uses, from the notes of its libraries.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt::Write;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Output, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use ftl_ir::Target;

use crate::cache::Entry;
use crate::jump::{self, Jump};
use crate::kept::{self, Kept, Part, Use};
use crate::{fail, graft, home, moved};

const MARK: &str = "ftlr unit 1\n";
/// Between the parts of a note.
const PART: &str = "\n\x01\n";

/// How a crate is compiled.
#[derive(Clone, Default)]
pub struct Note {
    /// The directory, and the arguments of rustc.
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Note {
    fn write(&self) -> String {
        let env: Vec<String> = self.env.iter().map(|(n, v)| format!("{n}={v}")).collect();
        format!("{MARK}{}{PART}{}", self.args.join("\0"), env.join("\0"))
    }
    pub fn read(path: &Path) -> Note {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let Some((args, env)) = text.strip_prefix(MARK).and_then(|t| t.split_once(PART)) else {
            fail(&format!("{} was not made by ftlr; `cargo ftlr clean` helps if it is from another version", path.display()))
        };
        let env = env.split('\0').filter_map(|e| e.split_once('='));
        Note { args: args.split('\0').map(Into::into).collect(), env: env.map(|(a, b)| (a.into(), b.into())).collect() }
    }
    /// The values of an option that is written as `name value` or `name=value`.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.args.iter().enumerate().skip(1).filter_map(move |(k, a)| {
            let short = name.len() == 2;
            match a.strip_prefix(name)? {
                "" => self.args.get(k + 1).map(|s| s.as_str()),
                rest if short => Some(rest),
                rest => rest.strip_prefix('='),
            }
        })
    }
    pub fn one<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.all(name).last()
    }
    /// The value of `-C name=..`.
    pub fn env<'a>(&'a self, name: &str) -> Option<&'a str> {
        self.env.iter().find(|e| e.0 == name).map(|e| &*e.1)
    }
    pub fn codegen<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.all("-C").chain(self.all("--codegen")).filter_map(|v| v.split_once('=')).filter(|v| v.0 == name).map(|v| v.1).last()
    }
    pub fn has(&self, flag: &str) -> bool {
        self.args.iter().any(|a| a == flag)
    }
    pub fn name(&self) -> &str {
        self.one("--crate-name").unwrap_or("")
    }
    /// The end of the names of its files, which tells it apart from other builds of the same crate.
    pub fn extra(&self) -> &str {
        self.codegen("extra-filename").unwrap_or("")
    }
    pub fn root(&self) -> Option<PathBuf> {
        let is_value = |k: usize| matches!(self.args[k].as_str(), "--crate-name" | "--cfg" | "--extern" | "-C" | "-L" | "-l" | "--check-cfg" | "--out-dir");
        let k = (1..self.args.len()).find(|&k| self.args[k].ends_with(".rs") && !self.args[k].starts_with('-') && (k == 1 || !is_value(k - 1)))?;
        Some(Path::new(&self.args[0]).join(&self.args[k]))
    }
    /// Files of the crates that it uses.
    pub fn externs(&self) -> Vec<PathBuf> {
        self.all("--extern").filter_map(|e| Some(PathBuf::from(e.split_once('=')?.1))).collect()
    }
}

/// Names of variables that cargo sets for a crate.
fn is_for_crate(name: &str) -> bool {
    const CARGO: [&str; 8] = [
        "CARGO_PKG_",
        "CARGO_MANIFEST_",
        "CARGO_CRATE_NAME",
        "CARGO_BIN_",
        "CARGO_PRIMARY_PACKAGE",
        "CARGO_TARGET_TMPDIR",
        "CARGO_RUSTC_CURRENT_DIR",
        "OUT_DIR",
    ];
    CARGO.iter().any(|c| name.starts_with(c))
}

/// Removes what the compiler was given, unless `FTLR_KEEP` asks for it to stay.
fn discard(records: &Path) {
    if std::env::var_os("FTLR_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(records);
    }
}

/// Removes the files of a directory that are not among those `written`.
pub fn sweep(records: &Path, written: &HashSet<String>) {
    for e in std::fs::read_dir(records).into_iter().flatten().flatten() {
        if !e.file_name().to_str().is_some_and(|n| written.contains(n)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// For work on ftlr: adds a line to the file that `FTLR_TIMES` names. Cargo would repeat messages in later builds.
pub fn note_time(what: std::fmt::Arguments) {
    if let Some(p) = std::env::var_os("FTLR_TIMES")
        && let Ok(mut f) = std::fs::File::options().append(true).create(true).open(p)
    {
        // At once, as others write there, too.
        let _ = std::io::Write::write_all(&mut f, format!("{what}\n").as_bytes());
    }
}
pub fn told<T>(what: &str, name: &str, step: impl FnOnce() -> T) -> T {
    let start = std::time::Instant::now();
    let r = step();
    note_time(format_args!("{:6.1} ms {what} {name}", start.elapsed().as_secs_f64() * 1e3));
    r
}

/// As `Command::output`, but does not wait for a compiler to end which has said `end`: it has nothing left to do
/// that the build needs.
pub fn output(c: &mut Command) -> std::io::Result<Output> {
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (mut out, mut err) = (vec![], vec![]);
    let (mut from_out, mut from_err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    std::thread::scope(|s| {
        let errors = s.spawn(|| from_err.read_to_end(&mut err));
        let r = from_out.read_to_end(&mut out);
        errors.join().expect("it only reads").and(r)
    })?;
    let status = if out == b"end\n" || out.ends_with(b"\nend\n") { ExitStatus::from_raw(0) } else { child.wait()? };
    Ok(Output { status, stdout: out, stderr: err })
}

pub fn compile(rustc: &OsString, given: &[OsString]) -> ExitCode {
    let mut args = vec![std::env::current_dir().unwrap_or_default().display().to_string()];
    for a in given {
        let a = a.to_string_lossy();
        // Cargo puts long command lines into a file.
        match a.strip_prefix('@').and_then(|f| std::fs::read_to_string(f).ok()) {
            Some(text) => args.extend(text.lines().map(Into::into)),
            None => args.push(a.into_owned()),
        }
    }
    let mut note = Note { args, env: vec![] };
    let root = note.root();
    // Questions about the compiler, and tests of what it can do that build scripts make.
    let outer = std::env::var("FTLR_OUTER").unwrap_or_default();
    let outer: HashSet<&str> = outer.split(',').collect();
    let in_script = std::env::var_os("NUM_JOBS").is_some() && !outer.contains("NUM_JOBS");
    if in_script || root.is_none() || note.name().is_empty() || note.one("--print").is_some() || note.has("-vV") || note.one("--out-dir").is_none() {
        if note.args[1..] == ["-vV"] && !in_script {
            // What cargo tells compilers apart by.
            if let Ok(out) = Command::new(rustc).args(given).output() {
                println!("{}ftlr: {}", String::from_utf8_lossy(&out.stdout), crate::home::identity());
                eprint!("{}", String::from_utf8_lossy(&out.stderr));
                return ExitCode::from(out.status.code().unwrap_or(1) as u8);
            }
        }
        let e = Command::new(rustc).args(given).exec();
        fail(&format!("rustc does not start: {e}"));
    }
    match std::env::var("FTLR_HUMAN") {
        // Without cargo nobody reads the messages of the compiler but people.
        Ok(colors) => {
            let asked: Vec<String> = if colors == "color" { vec!["--json=diagnostic-rendered-ansi".into()] } else { vec![] };
            crate::tell::as_asked(&asked)
        }
        Err(_) => crate::tell::as_asked(&note.args),
    }
    if let Some(t) = note.one("--target") {
        // Without `--target` it is for this machine, as proc macros and build scripts are when cargo has one.
        choose(t);
    }
    note.env = std::env::vars_os()
        .filter_map(|(n, v)| Some((n.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(n, _)| is_for_crate(n) || !outer.contains(n.as_str()) && !is_of_tools(n))
        .collect();
    note.env.sort();
    unit(&note, &root.unwrap())
}

/// What cargo, rustup and this program set for each compiler, whatever the crate. A build script may set
/// others that begin alike, as `RUSTC_VERSION_TEXT`.
fn is_of_tools(name: &str) -> bool {
    let known = [
        "CARGO",
        "CARGO_HOME",
        "CARGO_INCREMENTAL",
        "CARGO_MAKEFLAGS",
        "CARGO_TARGET_DIR",
        "LD_LIBRARY_PATH",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUST_RECURSION_COUNT",
    ];
    known.contains(&name) || name.starts_with("FTLR_") || name.starts_with("RUSTUP_")
}

fn unit(note: &Note, root: &Path) -> ExitCode {
    let out = Path::new(&note.args[0]).join(note.one("--out-dir").unwrap());
    let (name, extra) = (note.name(), note.extra());
    let kinds: Vec<&str> = note.all("--crate-type").flat_map(|k| k.split(',')).collect();
    let test = note.has("--test");
    let emit: Vec<&str> = note.all("--emit").flat_map(|e| e.split(',')).map(|e| e.split('=').next().unwrap()).collect();
    let (link, metadata) = (emit.is_empty() || emit.contains(&"link"), emit.contains(&"metadata"));
    let file = |ending: &str| out.join(format!("lib{name}{extra}.{ending}"));
    let is_macro = kinds.contains(&"proc-macro") && !test;
    let is_library = !test && !is_macro && kinds.iter().any(|k| matches!(*k, "lib" | "rlib" | "dylib"));
    // What other languages can use: `cdylib` and `staticlib`.
    let foreign: Vec<PathBuf> =
        if test { vec![] } else { [("cdylib", "so"), ("staticlib", "a")].iter().filter(|k| kinds.contains(&k.0)).map(|k| file(k.1)).collect() };
    let is_program = test || (!is_library && !is_macro && foreign.is_empty());
    let windows = Target::get().is_windows() && note.one("--target").is_some();
    let program = out.join(format!("{name}{extra}{}", if windows && is_program { ".exe" } else { "" }));
    if windows && !foreign.is_empty() {
        fail(&format!("ftlr does not make `cdylib` or `staticlib` for Windows yet, as `{name}` asks"));
    }

    let mut made = vec![];
    if metadata {
        made.push(if is_program && !is_library { out.join(format!("lib{name}{extra}.rmeta")) } else { file("rmeta") });
    }
    if link {
        if is_library || is_macro {
            made.push(file(if is_library { "rlib" } else { "so" }));
        } else if is_program {
            made.push(program.clone());
        }
        made.extend(foreign.iter().cloned());
    }
    let list = out.join(format!("{name}{extra}.d"));
    let lists = emit.contains(&"dep-info");
    let hashed = note.all("-Z").any(|z| z == "checksum-hash-algorithm=blake3");
    if lists {
        made.push(list.clone());
        write(&list, &sources(&files_of(root), &[], &made, hashed));
    }
    // Once a crate is compiled it is known what it and those that it uses are made of.
    let tell = |b: &Built| {
        if lists {
            let mut files = vec![root.to_path_buf()];
            files.extend(b.uses.iter().filter_map(|u| if let Use::File(_, p) = u { Some(p.clone()) } else { None }).filter(|p| p != root));
            let mut names: Vec<&str> = b.uses.iter().filter_map(|u| if let Use::Variable(_, n) = u { Some(n.as_str()) } else { None }).collect();
            names.sort();
            names.dedup();
            write(&list, &sources(&files, &names, &made, hashed));
        }
    };
    if is_library {
        for m in &made {
            if m.extension().is_some_and(|e| e == "rlib" || e == "rmeta") {
                write(m, &note.write());
            }
        }
        // For `["lib", "dylib"]` cargo names both to the users of the crate, who need only one.
        if link && kinds.contains(&"dylib") {
            write(&file("so"), &note.write());
        }
        // Others that wait for this can start.
        if metadata && note.all("--json").any(|j| j.contains("artifacts")) && std::env::var_os("FTLR_HUMAN").is_none() {
            eprintln!("{{\"$message_type\":\"artifact\",\"artifact\":{:?},\"emit\":\"metadata\"}}", file("rmeta").display().to_string());
        }
    }
    let primary = std::env::var_os("CARGO_PRIMARY_PACKAGE").is_some();
    if is_library || !link && !is_macro {
        // Otherwise the programs that use a library tell what is wrong with it.
        let wanted = primary && !matches!(std::env::var("FTLR_WANTED").as_deref(), Ok("programs" | "check"));
        if !is_library && metadata {
            write(&made[0], &note.write());
        }
        if wanted {
            let Some(built) = ftlr(note, &out, Make::Nothing, false) else { return ExitCode::FAILURE };
            tell(&built);
        }
    }
    if link && !foreign.is_empty() && (primary || !is_library) {
        let Some(built) = ftlr(note, &out, Make::Foreign, false) else { return ExitCode::FAILURE };
        tell(&built);
        for f in &foreign {
            let _ = std::fs::remove_file(f);
            if !(if f.extension().is_some_and(|e| e == "a") { archived(&built, f) } else { is_done(linked(&built, f, true)) }) {
                return ExitCode::FAILURE;
            }
        }
        discard(&built.records);
    }
    if link && is_library && !primary {
        // Nobody uses that of a dependency, but cargo builds the crate again if the file is not there.
        foreign.iter().for_each(|f| write(f, &note.write()));
    }
    if !is_program && !is_macro || !link && !is_macro {
        return ExitCode::SUCCESS;
    }
    if windows && note.codegen("panic") == Some("abort") {
        // `end_panics` only takes the unwinder out of a program for Linux.
        fail("ftlr does not build for Windows with `panic = \"abort\"` yet");
    }
    let exe = if is_macro { out.join(format!("{name}{extra}.macros")) } else { program };
    let Some(mut built) = ftlr(note, &out, Make::Program(&exe), false) else { return ExitCode::FAILURE };
    let mut done = if built.cached { Ok(()) } else { linked(&built, &exe, false) };
    // The functions of a crate that is a different one now can ask for what is not there any more.
    // The same if the program cannot get its jumps.
    // A linker of Windows says less about why it refuses, so any refusal is one, but for a file that cannot be written.
    let again = |e: &String| match built.windows {
        Some(_) => !e.to_ascii_lowercase().contains("permission denied"),
        None => e.contains("/image-") || e.starts_with(jump::FAILED),
    };
    if built.went_on && done.as_ref().is_err_and(again) {
        note_time(format_args!("   built again from nothing: {}", done.as_ref().err().map_or("", |e| e.as_str()).trim_end()));
        // What it keeps is removed by the build from nothing.
        drop(std::mem::take(&mut built.noting));
        let Some(new) = ftlr(note, &out, Make::Program(&exe), true) else { return ExitCode::FAILURE };
        built = new;
        done = linked(&built, &exe, false);
    }
    // Before `record`, which forks.
    drop(std::mem::take(&mut built.noting));
    tell(&built);
    if !is_done(done) {
        return ExitCode::FAILURE;
    }
    if let Some(entry) = built.entry.as_ref().filter(|_| !built.cached) {
        let declared = is_macro.then(|| built.object.with_extension("declared.rs"));
        entry.put(&exe, declared.as_deref(), extra, &built.uses);
    }
    if is_macro {
        // Users of the macros see their declarations, and ask the program for the rest.
        let declared = out.join(format!("{name}{extra}.declared.rs"));
        let _ = std::fs::rename(built.object.with_extension("declared.rs"), &declared);
        let args = [
            &note.args[0],
            "--crate-name",
            name,
            "--edition=2021",
            &declared.display().to_string(),
            "--proc-macro",
            &exe.display().to_string(),
            "-C",
            "panic=unwind",
            "-C",
            &format!("extra-filename={extra}"),
        ];
        let stub = Note { args: args.map(String::from).to_vec(), env: vec![] };
        for ending in ["so", "rmeta"] {
            if ending == "so" || metadata {
                write(&file(ending), &stub.write());
            }
        }
    }
    if built.went_on {
        // The next build after a change of bodies writes the same records again, and there are thousands.
        for ending in ["o", "asm.o", "global.o"] {
            let _ = std::fs::remove_file(built.object.with_extension(ending));
        }
    } else {
        discard(&built.records);
    }
    if !is_macro {
        crate::direct::record(note, &out, &exe);
    }
    ExitCode::SUCCESS
}

/// Makes what follows be for the target that cargo names, with its standard library.
pub fn choose(triple: &str) {
    let Some(target) = Target::of_triple(triple) else {
        fail(&format!("ftlr makes programs for x86-64 Linux and Windows only, not for {triple}"));
    };
    target.choose();
    if target.is_windows() {
        home::setup_once();
    }
}

fn write(path: &Path, text: &str) {
    if let Err(e) = std::fs::write(path, text) {
        fail(&format!("{} cannot be written: {e}", path.display()));
    }
}

/// The files of a crate that may change, or a bit more, as its modules are only looked for later.
fn files_of(root: &Path) -> Vec<PathBuf> {
    /// In the directory of the package itself are also `target` and what has nothing to do with it.
    fn walk(dir: &Path, all: bool, files: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (Ok(kind), path) = (e.file_type(), e.path()) else { continue };
            let is_source = all || path.extension().is_some_and(|e| e == "rs");
            let is_other = !all && (e.file_name() == "target" || e.file_name().to_string_lossy().starts_with('.'));
            if kind.is_dir() && !is_other && !path.join("Cargo.toml").exists() {
                walk(&path, all, files);
            } else if kind.is_file() && is_source && path != files[0] {
                files.push(path);
            }
        }
    }
    let mut files = vec![root.to_path_buf()];
    let text = root.display().to_string();
    let fixed = text.contains("/registry/src/") || text.contains("/git/checkouts/");
    if !fixed && root.file_name().is_none_or(|n| n != "build.rs") {
        let dir = root.parent().unwrap();
        walk(dir, !dir.join("Cargo.toml").exists(), &mut files);
        files[1..].sort();
    }
    files
}

/// What cargo reads to see whether a crate changed: files, and variables with their values. If the
/// files are `hashed`, it compares what is in them rather than their times.
fn sources(files: &[PathBuf], names: &[&str], made: &[PathBuf], hashed: bool) -> String {
    let escaped: Vec<String> = files.iter().map(|f| f.display().to_string().replace(' ', "\\ ")).collect();
    let mut s = String::new();
    for m in made {
        let _ = writeln!(s, "{}: {}\n", m.display().to_string().replace(' ', "\\ "), escaped.join(" "));
    }
    for f in &escaped {
        let _ = writeln!(s, "{f}:");
    }
    for n in names {
        let value = std::env::var(n).map(|v| format!("={}", v.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r")));
        let _ = writeln!(s, "# env-dep:{n}{}", value.unwrap_or_default());
    }
    for f in files.iter().filter(|_| hashed) {
        if let Ok(data) = std::fs::read(f) {
            let _ = writeln!(s, "# checksum:blake3={} file_len:{} {}", crate::blake3::hash(&data), data.len(), f.display());
        }
    }
    s
}

/// What tells a crate apart whose files have no hash in their names, as those of a `cdylib`, which
/// may also be a library, do not: where they are.
fn label(file: &Path) -> Option<String> {
    let stem = file.file_stem()?.to_string_lossy();
    if stem.contains('-') {
        return None;
    }
    let mut h = std::hash::DefaultHasher::new();
    file.with_extension("").hash(&mut h);
    Some(format!("-{:016x}", h.finish()))
}

/// The crates that some are compiled from, those included, each with its hash and with the arguments
/// that the compiler is to see.
pub struct Walk {
    left: Vec<Note>,
    seen: HashSet<PathBuf>,
    /// The notes of all crates that are used, read ahead on all cores.
    read: HashMap<PathBuf, Note>,
}

/// Reads the notes of all crates that these use, directly or not.
fn read_all(first: Vec<PathBuf>) -> HashMap<PathBuf, Note> {
    // What is to be read, and how many are reading, who may find more.
    let left = Mutex::new((first.clone(), 0));
    let more = Condvar::new();
    let seen = Mutex::new(first.into_iter().collect::<HashSet<_>>());
    let work = || {
        let mut found = vec![];
        let mut l = left.lock().expect("no panic");
        loop {
            let Some(file) = l.0.pop() else {
                if l.1 == 0 {
                    return found;
                }
                l = more.wait(l).expect("no panic");
                continue;
            };
            l.1 += 1;
            drop(l);
            let note = labelled(&file);
            let new: Vec<PathBuf> = {
                let mut s = seen.lock().expect("no panic");
                note.externs().into_iter().filter(|e| s.insert(e.clone())).collect()
            };
            found.push((file, note));
            l = left.lock().expect("no panic");
            l.0.extend(new);
            l.1 -= 1;
            more.notify_all();
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    std::thread::scope(|s| {
        let all: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        all.into_iter().flat_map(|t| t.join().expect("no panic")).collect()
    })
}

impl Walk {
    pub fn new(first: Note) -> Walk {
        let read = read_all(first.externs());
        Walk { left: vec![first], seen: HashSet::new(), read }
    }
    /// From the files that note how crates are compiled.
    pub fn of_files(files: &[PathBuf]) -> Walk {
        let seen: HashSet<PathBuf> = files.iter().cloned().collect();
        let read = read_all(files.to_vec());
        let left = files.iter().map(|f| read.get(f).cloned().unwrap_or_else(|| labelled(f))).collect();
        Walk { left, seen, read }
    }
}

fn labelled(file: &Path) -> Note {
    let mut note = Note::read(file);
    if let Some(l) = label(file) {
        note.args.extend(["-C".into(), format!("extra-filename={l}")]);
    }
    note
}

impl Iterator for Walk {
    type Item = (String, Note);
    fn next(&mut self) -> Option<(String, Note)> {
        let mut n = self.left.pop()?;
        // Programs may have no `extra-filename`.
        let hash = if n.extra().is_empty() { "-program".to_string() } else { n.extra().to_string() };
        if n.extra().is_empty() {
            n.args.extend(["-C".into(), format!("extra-filename={hash}")]);
        }
        for e in n.externs() {
            if self.seen.insert(e.clone()) {
                let note = self.read.remove(&e).unwrap_or_else(|| labelled(&e));
                self.left.push(note);
            }
            if let Some(l) = label(&e) {
                let (from, to) = (e.display().to_string(), e.with_extension("").display().to_string() + &l + ".rlib");
                n.args.iter_mut().filter(|a| a.split_once('=').is_some_and(|a| a.1 == from)).for_each(|a| *a = a.replace(&from, &to));
            }
        }
        // rustc checks arithmetic where it does not optimize.
        let debug =
            n.codegen("debug-assertions").map_or_else(|| matches!(n.codegen("opt-level"), None | Some("0")), |v| matches!(v, "on" | "yes" | "y" | "true"));
        let checks = n.codegen("overflow-checks").map_or(debug, |v| matches!(v, "on" | "yes" | "y" | "true"));
        n.args.retain(|a| !a.starts_with("debug-assertions=") && !a.starts_with("overflow-checks="));
        for (on, what) in [(debug, "debug-assertions=on"), (checks, "overflow-checks=on")] {
            if on {
                n.args.extend(["-C".into(), what.into()]);
            }
        }
        Some((hash, n))
    }
}

/// What tells the crate of a note apart, as `Walk` names it.
pub fn hash_of(file: &Path) -> String {
    let note = labelled(file);
    if note.extra().is_empty() { "-program".to_string() } else { note.extra().to_string() }
}

/// Writes what the compiler reads of a crate, and gives its variables.
pub fn write_record(records: &Path, n: &Note, hash: &str) -> String {
    let env: String = n.env.iter().filter(|e| !e.1.contains('\n')).map(|(a, b)| format!("{a}={b}\n")).collect();
    for (ending, text) in [("args", n.args.join("\0")), ("env", env.clone())] {
        let file = records.join(format!("{}{hash}.{ending}", n.name()));
        // `check` writes the same ones again and again, and there are thousands.
        if std::fs::read(&file).ok().as_deref() != Some(text.as_bytes()) {
            write(&file, &text);
        }
    }
    env
}

/// What a kept build knows of a crate.
pub fn part(n: &Note, hash: String, env: &str) -> Part {
    let out_dir = n.env("OUT_DIR").map(PathBuf::from);
    // Which other files it is made of is known from the build before, see `Use`.
    let files: Vec<PathBuf> = n.root().into_iter().chain(n.one("--proc-macro").map(PathBuf::from)).collect();
    // As `--extern` names them.
    let id = |p: PathBuf| p.file_stem().map(|s| s.to_string_lossy()).map(|s| s[s.rfind('-').unwrap_or(0)..].trim_start_matches("lib").to_string());
    let externs = n.all("--extern").filter_map(|e| id(PathBuf::from(e.split_once('=')?.1))).collect();
    let is_fixed = files.first().is_some_and(|f| is_fixed(f));
    let root = files.first().cloned();
    // Another program of macros may make other code, which no patch of bodies sees.
    let macros = n.one("--proc-macro").and_then(|p| std::fs::metadata(p).ok()).map(|m| (m.len(), m.modified().ok()));
    let stamp = kept::stamp((&n.args, env, macros), &files, out_dir.as_deref());
    let given = format!("{}\0{env}", n.args.join("\0"));
    let package = n.env("CARGO_MANIFEST_DIR").map(PathBuf::from);
    let macros = n.one("--proc-macro").map(PathBuf::from);
    Part { hash, externs, stamp, is_fixed, root, given, package, out_dir, macros }
}

struct Built {
    records: PathBuf,
    object: PathBuf,
    /// Others that belong to the program.
    objects: Vec<PathBuf>,
    /// Whether some of these are from earlier builds.
    went_on: bool,
    /// What has to be written into the program, for functions of these that were made again.
    jumps: Vec<Jump>,
    /// Arguments for the linker.
    link: Vec<String>,
    /// For a Windows program, which linker cargo gives, if it does.
    windows: Option<Option<String>>,
    /// The names that code in other languages can use.
    exports: Vec<String>,
    /// Libraries in C that become part of a `staticlib`.
    bundled: Vec<String>,
    /// What the crate and those that it uses are made of.
    uses: Arc<Vec<Use>>,
    /// For a proc macro or build script that others can take, where it is or goes.
    entry: Option<Entry>,
    /// Whether it was there, so that the program is in its place.
    cached: bool,
    /// Whether the program is linked with room for later builds to write into, see `graft`.
    reserve: bool,
    /// Writes what the next build compares with, while this one goes on to the linker.
    noting: Noting,
}

/// A thread that is waited for when this is dropped.
#[derive(Default)]
struct Noting(Option<JoinHandle<()>>);

impl Drop for Noting {
    fn drop(&mut self) {
        if let Some(t) = self.0.take() {
            // A panic has told of itself.
            let _ = t.join();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Make<'a> {
    /// A program, which goes to this file.
    Program(&'a Path),
    /// A library for other languages.
    Foreign,
    /// Only errors.
    Nothing,
}

/// The target directory and the workspace of a build.
fn place_of(note: &Note, out: &Path) -> moved::Place {
    let target = out.ancestors().find(|d| d.join("CACHEDIR.TAG").exists()).or_else(|| out.parent()).unwrap_or(out);
    [target.display().to_string(), note.args[0].clone()]
}

/// Compiles a crate with all that it uses, without earlier builds if it is to be `fresh`.
fn ftlr(note: &Note, out: &Path, make: Make, fresh: bool) -> Option<Built> {
    let start = std::time::SystemTime::now();
    let home = home::dir();
    // What the last build left there is written only where it differs, and removed where it is not wanted.
    let records = out.join(format!("{}{}.ftlr", note.name(), note.extra()));
    let mut written = HashSet::new();
    std::fs::create_dir_all(&records).unwrap_or_else(|e| fail(&format!("{} cannot be made: {e}", records.display())));
    let is_macro = note.all("--crate-type").any(|k| k == "proc-macro") && !note.has("--test");
    let (mut link, mut exports, mut bundled) = (vec![], vec![], vec![]);
    // Without optimizations nobody asks for that hash, which takes a fifth of the time to link a large program.
    if Target::get() == Target::Linux && matches!(note.codegen("opt-level"), None | Some("0")) {
        link.push("-Wl,--build-id=none".to_string());
    }
    // Build scripts and macros hardly ever change.
    let may_keep = matches!(make, Make::Program(_)) && !is_macro && note.codegen("incremental").is_some() && kept::most() > 0;
    let is_script = note.name().starts_with("build_script_");
    // Jumps into the program need its symbols.
    let strips = |a: &str| a.contains("strip") || a.contains("discard") || a.split([',', '=', ' ']).any(|a| matches!(a, "-s" | "-S" | "-x"));
    let windows = note.one("--target").is_some() && Target::get().is_windows();
    let link_args = || note.all("-C").filter(|v| v.starts_with("link-arg"));
    let may_keep = may_keep && !is_script && !link_args().any(strips);
    // The linker of Windows may also fold functions into one, which a jump into it would change both of.
    let may_keep = may_keep && (!windows || link_args().filter_map(|v| v.split_once('=')).all(|v| crate::windows::keeps_code(v.1)));
    let mut parts = vec![];
    // For the image that macros share: what the crates in it are made of, and the hashes of all others.
    let (mut common, mut others, mut has_syn) = (vec![], vec![], false);
    let is_shared = !fresh && std::env::var("FTLR_SHARED").as_deref() != Ok("0");
    let mut can_share = is_macro && matches!(make, Make::Program(_)) && is_shared;
    // All that a macro or a build script is compiled from, as far as it is known before.
    let is_tool = (is_macro || note.name().starts_with("build_script_")) && matches!(make, Make::Program(_));
    let mut all_of = (is_tool && is_shared).then(Vec::new);
    // The declarations of macros that it uses.
    let mut declarations = vec![];
    // Where the local files are, if some are.
    let mut local = None;
    // By hash: where the build script writes, and the names of variables that cargo sets.
    let mut given: std::collections::HashMap<String, (Option<PathBuf>, HashSet<String>)> = Default::default();
    let mut all: Vec<(String, Note)> = Walk::new(note.clone()).collect();
    if is_macro {
        for n in all.iter_mut().map(|a| &mut a.1).filter(|n| !n.has("--proc-macro")) {
            n.args.extend(["--extern".into(), "proc_macro=/libproc_macro-ftl.rlib".into()]);
        }
    }
    let written_and_kept = kept::on_all(&all, |(hash, n)| {
        let env = write_record(&records, n, hash);
        let kept_part = may_keep.then(|| part(n, hash.clone(), &env));
        (env, kept_part)
    });
    let has_macros = all.iter().any(|a| a.1.has("--proc-macro"));
    for ((hash, n), (env, kept_part)) in all.into_iter().zip(written_and_kept) {
        for l in n.all("-L") {
            link.push(format!("-L{}", l.split_once('=').filter(|l| !l.0.contains('/')).map_or(l, |l| l.1)));
        }
        for l in n.all("-l") {
            let (kind, l) = l.split_once('=').unwrap_or(("", l));
            let l = l.split(':').next().unwrap();
            if kind.starts_with("static") && !kind.contains("-bundle") {
                bundled.push(l.to_string());
            }
            if Target::get() == Target::WindowsMsvc && kind.contains("+verbatim") {
                link.push(l.to_string());
            } else if kind.contains("+whole-archive") {
                link.extend(["-Wl,--whole-archive".into(), format!("-l{l}"), "-Wl,--no-whole-archive".into()]);
            } else {
                link.push(format!("-l{l}"));
            }
        }
        written.extend(["args", "env"].map(|e| format!("{}{hash}.{e}", n.name())));
        let out_dir = n.env.iter().find(|e| e.0 == "OUT_DIR").map(|e| PathBuf::from(&e.1));
        given.insert(hash.clone(), (out_dir.clone(), n.env.iter().map(|e| e.0.clone()).collect()));
        if n.all("-l").next().is_some() || n.all("-L").any(|l| !l.starts_with("dependency=")) {
            // Libraries in C would have to be part of the key.
            all_of = None;
        }
        if let Some(all) = &mut all_of {
            // A macro that is used is what its two files have in them, wherever they are.
            let of_macro = n.one("--proc-macro").and_then(|exe| Some((std::fs::read(n.root()?).ok()?, std::fs::read(exe).ok()?)));
            match (of_macro, n.root()) {
                (Some((declared, exe)), root) => {
                    all.push(format!("{} {} {}", n.name(), crate::blake3::hash(&declared), crate::blake3::hash(&exe)));
                    declarations.extend(root);
                }
                (None, Some(root)) if is_fixed(&root) => all.push(made_of(&n, &env, &root, out_dir.as_deref())),
                (None, Some(root)) => {
                    let place = local.get_or_insert_with(|| place_of(note, out));
                    match local_made_of(&n, &env, &root, out_dir.as_deref(), place, has_macros) {
                        Some(made) => all.push(made),
                        None => all_of = None,
                    }
                }
                _ => all_of = None,
            }
        }
        if can_share && kept::SHARED.contains(&n.name()) {
            // Only of crates whose sources never change is the root enough to tell them by.
            match n.root().filter(|r| is_fixed(r)) {
                Some(root) => common.push(made_of(&n, &env, &root, out_dir.as_deref())),
                None => can_share = false,
            }
            has_syn |= n.name() == "syn";
        } else {
            others.push(hash.clone());
        }
        parts.extend(kept_part);
    }
    if is_macro {
        let lib = home.join("proc_macro/lib.rs").display().to_string();
        let args = [&*home.display().to_string(), "--crate-name", "proc_macro", &lib, "--edition=2024", "-C", "panic=unwind", "-C", "extra-filename=-ftl"];
        write(&records.join("proc_macro-ftl.args"), &args.join("\0"));
        written.insert("proc_macro-ftl.args".into());
    }
    sweep(&records, &written);
    for a in note.all("-C").filter_map(|v| v.split_once('=')) {
        match a.0 {
            "link-arg" => link.push(a.1.into()),
            "link-args" => link.extend(a.1.split(' ').map(Into::into)),
            _ => {}
        }
    }
    if windows && Target::get() == Target::WindowsMsvc && note.codegen("target-feature").is_some_and(|f| f.split(',').any(|f| f == "+crt-static")) {
        link.push(crate::windows::CRT_STATIC.into());
    }
    let object = records.join("program.o");
    // A local macro may read files without telling, which only the crates that it writes into would show.
    if local.is_some() && declarations.iter().any(|d| !is_fixed(d)) {
        all_of = None;
    }
    let entry = all_of.map(|mut all| {
        all.sort();
        all.dedup();
        let vars: Vec<_> = std::env::vars().filter(|v| v.0.starts_with("FTL_") || v.0 == "CC" || v.0 == "FTLR_CC").collect();
        Entry::new(&format!("{} {:?} {vars:?} {} {all:?}", home::identity(), home::image(), note.extra()), declarations, local)
    });
    if let (Make::Program(exe), Some(e)) = (make, &entry)
        && let Some(uses) = e.take(exe, &object.with_extension("declared.rs"))
    {
        note_time(format_args!("   taken {}", note.name()));
        let (objects, jumps, went_on, exports, cached) = (vec![], vec![], false, vec![], true);
        let (uses, noting) = (Arc::new(uses), Noting::default());
        let windows = None;
        return Some(Built { records, object, objects, went_on, jumps, link, windows, exports, bundled, uses, entry, cached, reserve: false, noting });
    }
    let turn = home::turn();
    let mut c = Command::new(home::ftlr());
    c.arg(home::library()).arg(&records).arg(if note.extra().is_empty() { "-program" } else { note.extra() }).arg(&object);
    c.env("FTL_IMAGE", home::image()).env("FTL_STRICT", "1").env("FTL_TARGET", Target::get().triple());
    // Cargo does not optimize what only the build needs, unless a profile asks for it.
    if (is_macro || is_script) && matches!(note.codegen("opt-level"), None | Some("0")) && std::env::var_os("FTL_LIGHT").is_none() {
        c.env("FTL_LIGHT", "1");
    }
    match make {
        Make::Program(_) => {}
        Make::Foreign => _ = c.env("FTL_SHARED", "1"),
        Make::Nothing => _ = c.env("FTL_CHECK", "1"),
    }
    let kept = may_keep.then(|| {
        // Cargo may empty the directory of the program before each build.
        let place = Path::new(&note.args[0]).join(note.codegen("incremental").map_or(out, Path::new));
        let mut h = std::hash::DefaultHasher::new();
        records.hash(&mut h);
        let dir = place.join(format!("{}-{:016x}.ftlr", note.name(), h.finish()));
        let program = if note.extra().is_empty() { "-program" } else { note.extra() };
        Kept::new(dir, parts, start).at(place_of(note, out), Some(program.into()))
    });
    let mut kept = kept;
    if let Some(k) = kept.as_mut().filter(|_| !fresh) {
        k.adopt();
    }
    let (mut from, mut to) = kept.as_ref().map_or((None, None), |k| if fresh { k.start_over() } else { k.find() });
    common.sort();
    // Cargo may name a crate by its `.rlib` and by its `.rmeta`.
    common.dedup();
    let shared = (can_share && has_syn).then(|| {
        let ftl: Vec<_> = std::env::vars().filter(|v| v.0.starts_with("FTL_")).collect();
        let key = format!("{:?} {common:?} {ftl:?} {:?}", home::image(), note.codegen("opt-level"));
        kept::shared(&crate::blake3::hash(key.as_bytes())[..16])
    });
    let (mut taken, mut made, mut claim) = (None, None, None);
    match shared.flatten() {
        Some(kept::Shared::From(image)) => {
            from = Some(kept::Found { image: image.clone(), open: others.join(","), patch: None });
            taken = Some(image);
        }
        Some(kept::Shared::Make(image, lock)) => {
            to = Some(image.clone());
            (made, claim) = (Some(image), Some(lock));
        }
        None => {}
    }
    if let Some(f) = &from {
        c.env("FTL_KEPT", &f.image).env("FTL_CHANGED", &f.open);
    }
    if let Some(image) = &to {
        c.env("FTL_KEEP", image);
    }
    let patch = from.as_ref().and_then(|f| f.patch.as_ref()).map(|p| {
        let file = records.join("patch");
        write(&file, p);
        c.env("FTL_PATCH", &file);
    });
    let run = |c: &mut Command| told("compiling", note.name(), || output(c)).unwrap_or_else(|e| fail(&format!("ftlr does not start: {e}")));
    let mut r = run(&mut c);
    // Whatever goes wrong with a patch, the usual way tells it better, or does it.
    if patch.is_some() && !r.status.success() {
        if kept::waits() || std::env::var_os("FTLR_WHY").is_some() {
            eprint!("{}", String::from_utf8_lossy(&r.stderr));
        }
        c.env_remove("FTL_PATCH");
        // The image differs in more than bodies from now on, so that a new one is worth having.
        to = to.or_else(|| kept.as_ref()?.place());
        if let Some(image) = &to {
            c.env("FTL_KEEP", image);
        }
        r = run(&mut c);
    }
    if let Some(image) = taken.as_ref().filter(|_| !r.status.success()) {
        // What is wrong may be the image's fault: once more without it.
        kept::forget(image);
        drop(turn);
        return ftlr(note, out, make, true);
    }
    if !r.status.success() && kept.as_ref().is_some_and(|k| k.taken) {
        // An image from elsewhere must not be why something is refused: once more without it.
        note_time(format_args!("   the image of another directory did not work"));
        drop(turn);
        return ftlr(note, out, make, true);
    }
    if !r.status.success() && !fresh && from.is_some() && String::from_utf8_lossy(&r.stderr).contains("/image-") {
        // That of another program, which may remove it at any time: what was loaded stays, but not its objects.
        note_time(format_args!("   the image to go on from is gone"));
        drop(turn);
        return ftlr(note, out, make, true);
    }
    crate::tell::messages(&String::from_utf8_lossy(&r.stderr));
    if !r.status.success() {
        // A signal, or a panic.
        if matches!(r.status.code(), None | Some(101)) {
            c.env("FTL_TRACE", "1");
            let again = c.output().map_or(String::new(), |r| String::from_utf8_lossy(&r.stderr).into_owned());
            let place = again.lines().rev().find_map(|l| l.strip_prefix("in ")).map_or(String::new(), |p| format!(" in `{p}`"));
            crate::tell::error(&format!(
                "ftlr crashed on `{}`{place} ({}); this is a mistake in ftlr, and {} has what it was given",
                note.name(),
                r.status,
                records.display()
            ));
        }
        return None;
    }
    let mut jumps = vec![];
    let (mut uses, mut objects, mut lent, mut went_on, mut keeps) = (vec![], vec![], HashSet::new(), false, false);
    for l in String::from_utf8_lossy(&r.stdout).lines() {
        if crate::tell::no_image(l) {
        } else if let Some(l) = l.strip_prefix("link ") {
            link.push(format!("-l{l}"));
        } else if let Some(kind) = l.strip_prefix("subsystem ") {
            link.push(format!("{}{kind}", crate::windows::SUBSYSTEM));
        } else if let Some(name) = l.strip_prefix("export ") {
            exports.push(name.to_string());
        } else if let Some(o) = l.strip_prefix("object ") {
            objects.push(o.into());
        } else if let Some(j) = l.strip_prefix("jump ") {
            jumps.push(Jump::parse(j).unwrap_or_else(|| fail(&format!("ftlr told of a jump as `{j}`"))));
        } else if l == "kept" {
            went_on = true;
        } else if l == "keeps" {
            keeps = true;
        } else if let Some(n) = l.strip_prefix("patched ") {
            if kept::waits() || std::env::var_os("FTLR_WHY").is_some() {
                eprintln!("ftlr: patched {n} functions");
            }
        } else if let Some(h) = l.strip_prefix("lent ") {
            lent.insert(h.to_string());
        } else if l.starts_with("library ") {
            note_time(format_args!("  {l}"));
        } else if let Some((of, path)) = l.strip_prefix("read ").and_then(|l| l.split_once(' ')) {
            // Cargo looks after build scripts, and a file that is missing would always be a change to it.
            let (path, dir) = (PathBuf::from(path), given.get(of).and_then(|g| g.0.as_ref()));
            if given.contains_key(of) && dir.is_none_or(|d| !path.starts_with(d)) {
                uses.push(Use::File(of.into(), path));
            }
        } else if let Some((of, name)) = l.strip_prefix("asked ").and_then(|l| l.split_once(' '))
            && given.get(of).is_some_and(|g| !g.1.contains(name))
            && !is_for_crate(name)
        {
            uses.push(Use::Variable(of.into(), name.into()));
        } else if let Some((of, value)) = l.strip_prefix("baked ").and_then(|l| l.split_once(' '))
            && given.contains_key(of)
            && moved::is_in(value, &place_of(note, out))
            && !uses.iter().any(|u| matches!(u, Use::Baked(h) if h == of))
        {
            uses.push(Use::Baked(of.into()));
        } else if let Some((of, value)) = l.strip_prefix("inbody ").and_then(|l| l.split_once(' '))
            && given.contains_key(of)
            && moved::is_in(value, &place_of(note, out))
            && !uses.iter().any(|u| matches!(u, Use::InBody(h) if h == of))
        {
            uses.push(Use::InBody(of.into()));
        }
    }
    // A file that is missing would always be a change to cargo. All at once, as there are thousands.
    let there = kept::on_all(&uses, |u| if let Use::File(_, p) = u { p.exists() } else { true });
    let mut there = there.into_iter();
    uses.retain(|_| there.next() == Some(true));
    // Others have what they found by name, which must not be a crate that only this one has.
    if let Some(image) = &made
        && keeps
        && lent.iter().all(|h| !others.contains(h))
    {
        kept::publish(image);
    }
    drop(claim);
    // It could not be loaded, so the next one makes it anew.
    if let Some(image) = taken.as_ref().filter(|_| !went_on) {
        kept::forget(image);
    }
    if let Some(f) = from.filter(|_| went_on && kept::waits()) {
        eprintln!("ftlr: went on from an image without {}", f.open);
    }
    // With a new image, `done` waits for tests until it is written, and `FTLR_WAIT` is for those.
    let uses = Arc::new(uses);
    let mut noting = Noting::default();
    if let Some(k) = kept {
        let (uses, made) = (uses.clone(), to.filter(|_| keeps));
        noting.0 = Some(std::thread::spawn(move || k.done(&uses, made.as_deref(), &lent)));
    }
    if make == Make::Nothing {
        discard(&records);
    }
    let reserve = may_keep && graft::is_on();
    let windows = windows.then(|| note.codegen("linker").map(String::from));
    Some(Built { records, object, objects, went_on, jumps, link, windows, exports, bundled, uses, entry, cached: false, reserve, noting })
}

/// Whether a file of a crate is one that never changes.
fn is_fixed(file: &Path) -> bool {
    ["/registry/src/", "/git/checkouts/"].iter().any(|d| file.to_string_lossy().contains(d))
}

/// What a crate with fixed sources is made of, in the same words in every target directory.
fn made_of(n: &Note, env: &str, root: &Path, out_dir: Option<&Path>) -> String {
    let target = std::env::var("CARGO_TARGET_DIR").unwrap_or_default();
    let plain = |s: &str| if target.is_empty() { s.to_string() } else { s.replace(&target, "$TARGET") };
    let file = std::fs::metadata(root).ok().map(|m| (m.len(), m.modified().ok()));
    let mut all = format!("{} {} {file:?}", plain(&n.args.join("\0")), plain(env));
    // What the build script wrote, by its content.
    let mut left: Vec<PathBuf> = out_dir.map(Into::into).into_iter().collect();
    while let Some(d) = left.pop() {
        let mut inside: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect();
        inside.sort();
        for p in inside {
            if p.is_dir() {
                left.push(p);
            } else if let (Some(name), Ok(data)) = (p.file_name(), std::fs::read(&p)) {
                let _ = write!(all, " {name:?} {}", crate::blake3::hash(&data));
            }
        }
    }
    all
}

/// The same for a local crate: without the names of the directories, and with the contents of its root. Its other
/// sources are compared when the entry is taken. `None` for a package outside of the workspace, whose place
/// could be in the program without being noticed.
fn local_made_of(n: &Note, env: &str, root: &Path, out_dir: Option<&Path>, place: &moved::Place, has_macros: bool) -> Option<String> {
    let package = PathBuf::from(&n.env.iter().find(|e| e.0 == "CARGO_MANIFEST_DIR")?.1);
    if !package.starts_with(&place[1]) {
        return None;
    }
    let plain = |s: &str| moved::moved(s, place, &["$T".into(), "$R".into()]);
    let mut all = format!("{} {} {}", plain(&n.args.join("\0")), plain(env), crate::blake3::hash(&std::fs::read(root).ok()?));
    // A macro may read them.
    if has_macros {
        crate::adopt::files_below(&package, true, &mut all);
    }
    if let Some(d) = out_dir {
        crate::adopt::files_below(d, false, &mut all);
    }
    Some(all)
}

/// An argument as `cc` reads it from a file.
fn quoted(a: &str) -> String {
    a.chars().flat_map(|c| (c.is_whitespace() || matches!(c, '\\' | '"' | '\'')).then_some('\\').into_iter().chain([c])).collect()
}

/// Packs a library for other languages into an archive, with the libraries in C that it uses.
fn archived(built: &Built, to: &Path) -> bool {
    let mut script = "create all.a\naddmod program.o\n".to_string();
    for name in built.objects.iter().filter_map(|o| o.file_name()) {
        let _ = writeln!(script, "addmod {}", name.to_string_lossy());
    }
    if let Err(e) = crate::c::wait_all(built.link.iter().map(String::as_str)) {
        crate::tell::error(&e);
        return false;
    }
    let folders: Vec<&str> = built.link.iter().filter_map(|l| l.strip_prefix("-L")).collect();
    for (k, l) in built.bundled.iter().enumerate() {
        // `ar` does not take every character in names.
        if let Some(from) = folders.iter().map(|d| Path::new(d).join(format!("lib{l}.a"))).find(|p| p.exists()) {
            let _ = std::fs::copy(from, built.records.join(format!("{k}.a")));
            let _ = writeln!(script, "addlib {k}.a");
        }
    }
    script += "save\nend\n";
    write(&built.records.join("ar.txt"), &script);
    let given = std::fs::File::open(built.records.join("ar.txt")).unwrap_or_else(|e| fail(&e.to_string()));
    let ar = std::env::var_os("FTLR_AR").unwrap_or_else(|| "ar".into());
    let r = Command::new(ar).arg("-M").current_dir(&built.records).stdin(given).output().unwrap_or_else(|e| fail(&format!("`ar` does not start: {e}")));
    let made = built.records.join("all.a");
    if !r.status.success() || !made.exists() {
        crate::tell::error(&format!("`ar` failed\n{}", String::from_utf8_lossy(&r.stderr)));
        return false;
    }
    std::fs::rename(made, to).unwrap_or_else(|e| fail(&format!("{} cannot be written: {e}", to.display())));
    true
}

/// Tells an error of `linked`.
fn is_done(r: Result<(), String>) -> bool {
    r.inspect_err(|e| {
        // What `c` says of a source that does not compile needs no other words.
        let linking = match (e.contains(crate::c::NOT_MADE), Target::get()) {
            (true, _) => "",
            (false, Target::WindowsMsvc) => "linking failed\n",
            (false, _) => "linking with `cc` failed\n",
        };
        crate::tell::error(&format!("{linking}{e}"))
    })
    .is_ok()
}

fn linked(built: &Built, exe: &Path, shared: bool) -> Result<(), String> {
    if let Some(linker) = &built.windows {
        let objects: Vec<&Path> = std::iter::once(&built.object).chain(&built.objects).map(PathBuf::as_path).collect();
        told("waiting for C", &exe.display().to_string(), || crate::c::wait_all(built.link.iter().map(String::as_str)))?;
        let list = built.records.join("linked");
        // What needs jumps gets its name only when it has them.
        let out = if built.jumps.is_empty() { exe.to_path_buf() } else { exe.with_extension("jumping.exe") };
        let mut c = crate::windows::linker(linker.as_deref(), &out, exe, &objects, &built.link, &list)
            .map_err(|e| format!("{} cannot be written: {e}", list.display()))?;
        let r = told("linking", &exe.display().to_string(), || c.output()).map_err(|e| format!("the linker {:?} does not start: {e}", c.get_program()))?;
        if !r.status.success() {
            let mut said: String = [r.stdout, r.stderr].iter().map(|o| String::from_utf8_lossy(o)).collect();
            said += crate::windows::hint(&said);
            return Err(said);
        }
        if built.jumps.is_empty() {
            return Ok(());
        }
        return told("jumps into", &exe.display().to_string(), || {
            jump::apply_pe(&out, built.jumps.len())?;
            // Windows does not let a program that runs be replaced.
            std::fs::rename(&out, exe).map_err(|e| format!("{}: {e} (is it still running?)", exe.display()))
        });
    }
    // What needs jumps gets its name only when it has them.
    let out = if built.jumps.is_empty() { exe.to_path_buf() } else { exe.with_extension("jumping") };
    let mut args = vec!["-o".to_string(), out.display().to_string(), built.object.display().to_string()];
    args.extend(built.objects.iter().map(|o| o.display().to_string()));
    if shared {
        // Only what has `#[no_mangle]` or `#[export_name]` is seen from outside.
        let names: String = built.exports.iter().map(|e| format!("\"{e}\"; ")).collect();
        let list = built.records.join("exports");
        write(&list, &format!("{{ {}local: *; }};\n", if names.is_empty() { names } else { format!("global: {names}") }));
        args.extend(["-shared".into(), format!("-Wl,--version-script={}", list.display())]);
    }
    let is_path = |l: &&String| l.starts_with("-L");
    // Every crate names the folders of all others that it uses.
    let mut seen = std::collections::HashSet::new();
    args.extend(built.link.iter().filter(is_path).filter(|&l| seen.insert(l)).cloned());
    args.extend(built.link.iter().filter(|l| !is_path(l)).cloned());
    if let Some(d) = home::linker() {
        args.extend([format!("-B{}", d.display()), "-fuse-ld=lld".into()]);
    }
    args.extend(["-lgcc_s", "-lm"].map(Into::into));
    // C that is still being compiled, see `c`.
    told("waiting for C", &exe.display().to_string(), || crate::c::wait_all(args.iter().map(String::as_str)))?;
    let inputs = graft::Inputs { fresh: &built.object, objects: &built.objects, link: &built.link };
    let mut reserve = None;
    if built.reserve && !shared && graft::is_worth_it(&inputs) {
        match told("grafting into", &exe.display().to_string(), || graft::graft(exe, &inputs, &built.jumps)) {
            Ok(()) => {
                note_time(format_args!("   grafted {}", exe.display()));
                return Ok(());
            }
            Err(why) => note_time(format_args!("   no graft: {why}")),
        }
        reserve = graft::reserve().inspect_err(|why| note_time(format_args!("   no reserve: {why}"))).ok();
    }
    graft::forget(exe);
    args.extend(reserve.iter().map(|r| r.display().to_string()));
    let noted = |jumps| {
        if reserve.is_some() {
            graft::start(exe, &inputs, jumps);
        }
    };
    let mut c = Command::new(crate::c::cc());
    // Large programs have more than a command may have.
    if args.iter().map(|a| a.len() + 1).sum::<usize>() > 100_000 {
        let list = built.records.join("link.args");
        let text: String = args.iter().map(|a| quoted(a) + "\n").collect();
        std::fs::write(&list, text).unwrap_or_else(|e| fail(&format!("{}: {e}", list.display())));
        c.arg(format!("@{}", list.display()));
    } else {
        c.args(args);
    }
    match told("linking", &exe.display().to_string(), || c.output()) {
        Ok(r) if r.status.success() && built.jumps.is_empty() => {
            noted(vec![]);
            Ok(())
        }
        Ok(r) if r.status.success() => told("jumps into", &exe.display().to_string(), || {
            let old = jump::apply(&out, &built.jumps)?;
            // Renaming over a file makes ext4 write the new one to the disk at once. The old one stays
            // under its other name, see `direct`.
            let _ = std::fs::remove_file(exe);
            std::fs::rename(&out, exe).map_err(|e| format!("{}: {e}", exe.display()))?;
            noted(old);
            Ok(())
        }),
        Ok(r) => Err(String::from_utf8_lossy(&r.stderr).into_owned()),
        Err(e) => fail(&format!("`cc` does not start: {e}")),
    }
}
