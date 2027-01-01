//! Builds after a change without cargo.
//!
//! When cargo has a program compiled, the compiler leaves a record next to it in `target/ftlr/direct`: how it was
//! called, and what the build was made of, with sizes and times. The next build with the same command and variables
//! only looks at these files. If nothing differs but `.rs` files that are compiled into the program and into
//! nothing else, the compiler is called as cargo would call it, and cargo is not started.
//!
//! With `--target`, build scripts and macros are made in the directory of the host and all else in that of the
//! target; both are looked at and locked.
//!
//! Anything else is for cargo: other files, files that came or went, what build scripts or macros are made of or
//! watch, commands that may build more than one program. Before such a build the record that cargo has of the program
//! is removed, so that it builds it again the next time, whatever the files look like then.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::io::IsTerminal;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ftl_ir::Target;

use crate::unit::Note;
use crate::{home, tell};

const MARK: &str = "ftlr direct 1";
/// Between fields, and after each entry.
const FIELD: char = '\x1e';
const END: char = '\0';
/// Nanoseconds by which the time of a file may be later than a change, as the system does not look at the clock each time.
const LATE: i128 = 20_000_000;
/// More files than this are left to cargo.
const MOST: usize = 50_000;
const LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];
/// Set by cargo for the compiler, and not for a program that it runs.
const ONLY_COMPILING: [&str; 6] = ["CARGO_CRATE_NAME", "CARGO_BIN_NAME", "CARGO_PRIMARY_PACKAGE", "CARGO_RUSTC_CURRENT_DIR", "CARGO_TARGET_TMPDIR", "OUT_DIR"];

/// A command that a record can stand in for.
pub struct Plan {
    fiche: PathBuf,
    /// The arguments of the program, if it is to run.
    run: Option<Vec<String>>,
    quiet: bool,
}

/// Whether this command builds exactly one program, and says nothing that only cargo can do.
pub fn plan(command: &str, args: &[String], target: &Path) -> Option<Plan> {
    let is_run = matches!(command, "run" | "r");
    if !is_run && !matches!(command, "build" | "b") || std::env::var_os("FTLR_DIRECT").is_some_and(|v| v == "0") {
        return None;
    }
    let (mut programs, mut packages, mut quiet, mut manifest, mut targets) = (0, 0, false, None, 0);
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    if !is_run && end != args.len() {
        return None;
    }
    let mut rest = args[1..end].iter();
    while let Some(a) = rest.next() {
        let (name, value) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ if a.len() > 2 && ["-p", "-F", "-j"].iter().any(|s| a.starts_with(s)) => (&a[..2], Some(&a[2..])),
            _ => (&**a, None),
        };
        let mut value = || value.map(str::to_string).or_else(|| rest.next().cloned());
        match name {
            "--release" | "-r" | "--locked" | "--offline" | "--frozen" | "--all-features" | "--no-default-features" => {}
            "-q" | "--quiet" => quiet = true,
            // Only one that ftlr builds for: not two, and not a description of one in a file.
            "--target" => {
                Target::of_triple(&value()?)?;
                targets += 1;
            }
            "--features" | "-F" | "--profile" | "-j" | "--jobs" | "--color" => _ = value()?,
            "-p" | "--package" => {
                value()?;
                packages += 1;
            }
            "--manifest-path" => manifest = Some(PathBuf::from(value()?)),
            "--bin" | "--example" => {
                if value()?.contains(['*', '?', '[']) {
                    return None;
                }
                programs += 1;
            }
            _ => return None,
        }
    }
    let one = match programs {
        0 => is_run || packages == 0 && has_one_program(manifest.as_deref()),
        n => n == 1,
    };
    if !one || targets > 1 {
        return None;
    }
    let mut h = std::hash::DefaultHasher::new();
    // `build` and `run` compile the same, so they share a record.
    (&args[1..end], std::env::current_dir().ok()?, home::identity()).hash(&mut h);
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    vars.retain(|v| !["_", "OLDPWD", "SHLVL", "PWD", "COLUMNS", "LINES", "FTLR_DIRECT", "FTLR_TIMES"].iter().any(|n| v.0 == *n));
    vars.sort();
    vars.hash(&mut h);
    let fiche = target.join("direct").join(format!("{:016x}", h.finish()));
    Some(Plan { fiche: std::path::absolute(fiche).ok()?, run: is_run.then(|| args.get(end + 1..).unwrap_or_default().to_vec()), quiet })
}

/// Whether a plain `cargo build` here has nothing to build but one program.
fn has_one_program(manifest: Option<&Path>) -> bool {
    let cwd = std::env::current_dir().unwrap_or_default();
    let found = manifest.map(|m| cwd.join(m)).or_else(|| cwd.ancestors().map(|d| d.join("Cargo.toml")).find(|p| p.exists()));
    let Some(manifest) = found else { return false };
    let text = std::fs::read_to_string(&manifest).unwrap_or_default();
    let dir = manifest.parent().unwrap_or(&cwd);
    let more = ["members", "[lib]", "[[bin]]"];
    text.contains("[package]")
        && !text.lines().any(|l| more.iter().any(|m| l.trim_start().starts_with(m) || l.trim_start().starts_with(&format!("default-{m}"))))
        && dir.join("src/main.rs").exists()
        && !dir.join("src/lib.rs").exists()
        && !dir.join("src/bin").exists()
}

/// Does what `go` does before cargo is asked where it builds, which takes it a while in a large workspace: looks for
/// a record where it usually builds. A record is of no use if something that moves that place has changed since.
pub fn in_usual_place(command: &str, args: &[String]) {
    let Ok(cwd) = std::env::current_dir() else { return };
    let Some(target) = cwd.ancestors().map(|d| d.join("target/ftlr")).find(|t| t.join("direct").is_dir()) else { return };
    if let Some(p) = plan(command, args, &target).filter(|p| p.fiche.exists()) {
        home::setup_once();
        go(&p);
    }
}

/// Lets the compiler that cargo calls write the record.
pub fn tell_cargo(plan: &Plan, c: &mut Command) {
    c.env("FTLR_FICHE", &plan.fiche).env("FTLR_START", now().to_string());
}

fn now() -> i128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_nanos() as i128)
}

/// Size, times of change and number of a file.
fn stamp(m: &std::fs::Metadata) -> String {
    format!("{}.{}.{}.{}.{}.{}", m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec(), m.ino())
}

/// The same without what a new link to the file changes.
fn content_stamp(m: &std::fs::Metadata) -> String {
    format!("{}.{}.{}.{}", m.len(), m.mtime(), m.mtime_nsec(), m.ino())
}

/// The names in a directory that may matter, sorted. Those of editors for their own use do not.
fn list(dir: &Path, skip: &Path) -> Vec<(String, bool)> {
    let mut all = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        let path = e.path();
        let is_dir = path.is_dir();
        // Other packages are looked at by themselves.
        if !is_dir || path != skip && name != "target" && !path.join("Cargo.toml").exists() {
            all.push((name, is_dir));
        }
    }
    all.sort();
    all
}

fn names(all: &[(String, bool)]) -> String {
    let mut h = std::hash::DefaultHasher::new();
    all.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn is_fixed(p: &Path) -> bool {
    let p = p.to_string_lossy();
    ["/registry/src/", "/git/checkouts/", "/rust-src/", "/rustlib/src/"].iter().any(|d| p.contains(d))
}

/// The files that a list for cargo names.
fn named(list: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(list).unwrap_or_default();
    text.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.strip_suffix(':')).map(|l| l.replace("\\ ", " ").into()).collect()
}

/// What a program is made of.
#[derive(Default)]
struct Made {
    /// The directory for all builds of ftlr, where files are written by builds.
    target: PathBuf,
    /// Packages with files that the program, a build script or a macro is made of.
    packages: BTreeSet<PathBuf>,
    /// Files that go into something else too, and packages where any change does.
    forced: HashSet<PathBuf>,
    /// Files that are not `.rs` files of a package, or about which only cargo knows what to do.
    others: BTreeSet<PathBuf>,
    /// Files under `packages`.
    sources: BTreeSet<PathBuf>,
    dirs: BTreeMap<PathBuf, String>,
}

impl Made {
    fn walk(&mut self, dir: &Path, depth: usize) -> Option<()> {
        if self.dirs.contains_key(dir) {
            return Some(());
        }
        let all = list(dir, &self.target);
        self.dirs.insert(dir.into(), names(&all));
        for (name, is_dir) in all {
            let path = dir.join(name);
            if !is_dir {
                self.sources.insert(path);
            } else if depth < 30 {
                self.walk(&path, depth + 1)?;
            } else {
                return None;
            }
        }
        (self.sources.len() < MOST).then_some(())
    }
    /// The package that a file is in.
    fn package(file: &Path) -> Option<&Path> {
        file.ancestors().skip(1).find(|d| d.join("Cargo.toml").exists())
    }
    /// The manifests of all packages of a workspace, whatever they are used for.
    fn manifests(&mut self, dir: &Path, seen: &mut usize) -> Option<()> {
        *seen += 1;
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                let skip = name.to_string_lossy().starts_with('.') || name == "target" || name == "node_modules" || e.path() == self.target;
                if !skip {
                    self.manifests(&e.path(), seen)?;
                }
            } else if name == "Cargo.toml" {
                self.others.insert(e.path());
            }
        }
        (*seen < MOST).then_some(())
    }
}

/// Where build scripts and macros are made, if not in `build` with all else: cargo puts what is for `--target`
/// into `<triple>/<profile>/build`, and what runs here into `<profile>/build` next to that.
fn host_build(build: &Path) -> Option<PathBuf> {
    let profile = build.parent()?;
    let of_target = profile.parent()?;
    Target::of_triple(of_target.file_name()?.to_str()?)?;
    Some(of_target.parent()?.join(profile.file_name()?).join("build"))
}

/// The directory of a profile, and that of the host next to it if it is another one.
fn profiles(build: &Path) -> impl Iterator<Item = PathBuf> {
    let both = [Some(build.into()), host_build(build)];
    both.into_iter().flatten().filter_map(|b: PathBuf| b.parent().map(Path::to_path_buf))
}

/// What some crates are made of, with configurations that would count if they appeared, and the folders
/// of libraries in C.
pub struct Gathered {
    made: Made,
    absent: BTreeSet<PathBuf>,
    search: BTreeSet<PathBuf>,
    /// Whether cargo may run the program with another one in front.
    runner: bool,
}

/// `lists` are those that cargo has of the files of the crates that are asked for.
pub fn gather(roots: Vec<Note>, build: &Path, lists: &[PathBuf], target: &Path) -> Option<Gathered> {
    let mut made = Made { target: target.into(), ..Made::default() };
    let workspace = PathBuf::from(roots.first()?.args.first()?);
    let (mut seen, mut left) = (HashSet::new(), roots);
    // By where the build script of a package writes: its directory.
    let mut scripts: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut search = BTreeSet::new();
    let builds: Vec<PathBuf> = [Some(build.into()), host_build(build)].into_iter().flatten().collect();
    while let Some(n) = left.pop() {
        // A macro whose program is elsewhere would not be looked at.
        if n.has("--proc-macro") && !n.one("--proc-macro").is_some_and(|exe| builds.iter().any(|b| Path::new(exe).starts_with(b))) {
            return None;
        }
        let manifest = n.env("CARGO_MANIFEST_DIR").map(PathBuf::from);
        if let Some(m) = &manifest {
            if n.root().is_some_and(|r| !is_fixed(&r) && !r.starts_with(&made.target)) {
                made.packages.insert(m.clone());
            }
            if let Some(o) = n.env("OUT_DIR") {
                scripts.insert(o.into(), m.clone());
            }
        }
        // Where its libraries in C are, not the other crates.
        for l in n.all("-L").filter(|l| !l.starts_with("dependency=")) {
            let dir = Path::new(l.split_once('=').filter(|l| !l.0.contains('/')).map_or(l, |l| l.1));
            if dir.starts_with(&made.target) {
                search.insert(dir.to_path_buf());
            }
        }
        for e in n.externs() {
            if seen.insert(e.clone()) {
                left.push(Note::read(&e));
                made.others.insert(e);
            }
        }
    }
    // What build scripts and macros are compiled from, and what the scripts watch.
    let mut packaged: Vec<_> = std::fs::read_dir(build).ok()?.flatten().collect();
    // There may be nothing to build for the host.
    packaged.extend(builds.iter().skip(1).flat_map(|b| std::fs::read_dir(b).into_iter().flatten().flatten()));
    let units: Vec<PathBuf> = packaged.into_iter().flat_map(|p| std::fs::read_dir(p.path()).into_iter().flatten().flatten()).map(|e| e.path()).collect();
    let files_of = |unit: &Path| -> Vec<PathBuf> { std::fs::read_dir(unit.join("out")).into_iter().flatten().flatten().map(|e| e.path()).collect() };
    let is_script = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("build_script_"));
    // Packages by the names of their folders there: those that only a macro or another script uses are in no note.
    let mut local: HashMap<OsString, PathBuf> = HashMap::new();
    for unit in &units {
        let files = files_of(unit);
        let from = files.iter().filter(|p| is_script(p) && p.extension().is_some_and(|e| e == "d")).flat_map(|p| named(p)).find(|f| !is_fixed(f));
        if let (Some(dir), Some(name)) = (from.as_deref().and_then(Made::package), unit.parent().and_then(Path::file_name))
            && local.insert(name.into(), dir.into()).is_some_and(|other| other != dir)
        {
            return None;
        }
    }
    for unit in units {
        let files = files_of(&unit);
        let is_tool = |p: &PathBuf| p.extension().is_some_and(|e| e == "macros") || is_script(p);
        if files.iter().any(is_tool) {
            for f in files.iter().filter(|p| p.extension().is_some_and(|e| e == "d")).flat_map(|p| named(p)) {
                if !is_fixed(&f) && !f.starts_with(&made.target) {
                    // A file that is added to its package changes a directory, which is looked at, too.
                    made.packages.extend(Made::package(&f).map(Path::to_path_buf));
                    made.forced.insert(f.clone());
                    made.others.insert(f);
                }
            }
        }
        let Ok(told) = std::fs::read_to_string(unit.join("run/stdout")) else { continue };
        let package = scripts.get(&unit.join("out")).or_else(|| local.get(unit.parent()?.file_name()?));
        let mut watches = false;
        for l in told.lines() {
            let Some(path) = l.strip_prefix("cargo:").map(|l| l.trim_start_matches(':')).and_then(|l| l.strip_prefix("rerun-if-changed=")) else { continue };
            watches = true;
            let path = Path::new(path.trim_end());
            let Some(path) = package.map(|p| p.join(path)).or_else(|| path.is_absolute().then(|| path.into())) else { continue };
            if is_fixed(&path) {
                continue;
            }
            if path.is_dir() {
                // All of it, with what is added to it.
                let mut below = Made { target: made.target.clone(), ..Made::default() };
                below.walk(&path, 0)?;
                made.dirs.extend(below.dirs);
                made.forced.extend(below.sources.iter().cloned());
                made.others.extend(below.sources);
            } else {
                made.forced.insert(path.clone());
                made.others.insert(path);
            }
        }
        // Without that, cargo runs it again after any change to its package.
        if !watches && let Some(p) = package.filter(|p| !is_fixed(p)) {
            made.forced.insert(p.clone());
        }
    }
    // What build scripts left for the program.
    for o in scripts.keys() {
        let mut below = Made { target: PathBuf::new(), ..Made::default() };
        below.walk(o, 0)?;
        made.others.extend(below.sources);
        made.dirs.extend(below.dirs);
    }
    let mut packages = made.packages.clone();
    packages.extend(made.forced.iter().filter(|p| p.join("Cargo.toml").exists()).cloned());
    for p in &packages {
        made.walk(p, 0)?;
    }
    made.others.extend(lists.iter().flat_map(|l| named(l)).filter(|f| !is_fixed(f)));
    if !is_fixed(&workspace) {
        made.manifests(&workspace, &mut 0)?;
    }
    // Configurations, which also count when they appear.
    let mut absent = BTreeSet::new();
    let cwd = std::env::current_dir().ok()?;
    let mut dirs: BTreeSet<&Path> = cwd.ancestors().chain(workspace.ancestors()).collect();
    dirs.extend(made.packages.iter().flat_map(|p| p.ancestors()));
    let mut configs: Vec<PathBuf> = vec![];
    let mut runner = std::env::vars_os().any(|v| v.0.to_string_lossy().ends_with("_RUNNER"));
    for d in dirs {
        configs.extend(["Cargo.toml", "Cargo.lock", ".cargo/config", ".cargo/config.toml", "rust-toolchain", "rust-toolchain.toml"].map(|n| d.join(n)));
    }
    let home_of = |var: &str, dir: &str| std::env::var_os(var).map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(dir)));
    let cargo_home = home_of("CARGO_HOME", ".cargo")?;
    configs.extend([cargo_home.join("config"), cargo_home.join("config.toml"), home_of("RUSTUP_HOME", ".rustup")?.join("settings.toml")]);
    for c in &configs {
        match std::fs::read_to_string(c) {
            Ok(text) => {
                // Cargo would run the program with that in front.
                runner |= c.parent().is_some_and(|p| p.ends_with(".cargo") || p == cargo_home) && text.contains("runner");
                made.others.insert(c.clone());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => _ = absent.insert(c.clone()),
            Err(_) => return None,
        }
    }
    made.others.extend(std::env::var_os("CARGO").map(PathBuf::from));
    Some(Gathered { made, absent, search, runner })
}

impl Gathered {
    /// What `unchanged` compares later: files and directories as they are now. One that changed since
    /// `start` may not be what was compiled. `more` are other files that count.
    pub fn entries(mut self, more: impl IntoIterator<Item = PathBuf>, start: i128) -> Option<String> {
        self.made.others.extend(more);
        let mut text = String::new();
        entries(self.made, &self.absent, start, &mut |fields| add(&mut text, fields))?;
        Some(text)
    }
}

fn add(text: &mut String, fields: &[&str]) -> Option<()> {
    if fields.iter().any(|f| f.contains([FIELD, END])) {
        return None;
    }
    *text += &fields.join(&FIELD.to_string());
    text.push(END);
    Some(())
}

/// Whether the files are as `Gathered::entries` found them: `None` if only cargo can tell what to do now,
/// and `Some(true)` if only sources changed.
pub fn unchanged(text: &str, target: &Path) -> Option<bool> {
    let entries: Vec<Vec<&str>> = text.split_terminator(END).map(|e| e.split(FIELD).collect()).collect();
    match check_all(&entries, target) {
        Found::Same => Some(false),
        Found::Changed => Some(true),
        Found::ForCargo => None,
    }
}

/// Held while a record is written, which goes on after the build that asked for it has ended.
fn record_lock(fiche: &Path) -> PathBuf {
    fiche.with_extension("lock")
}

/// Leaves the rest of this process to a copy of it in the background, and returns in that copy only. Returns in
/// both if there is no copy to be had.
fn in_background() {
    unsafe extern "C" {
        fn fork() -> i32;
        fn dup2(from: i32, to: i32) -> i32;
        fn _exit(code: i32) -> !;
    }
    let Ok(null) = std::fs::File::options().read(true).write(true).open("/dev/null") else { return };
    // SAFETY: there is one thread here, so the copy finds no lock that another one holds.
    match unsafe { fork() } {
        // The parent ends at once, without giving back anything that the copy still uses.
        // SAFETY: nothing has to be done at the end of this process.
        pid if pid > 0 => unsafe { _exit(0) },
        // Whoever reads what the build says must not wait for this one.
        // SAFETY: an open file, over the three that every process has.
        0 => (0..3).for_each(|fd| _ = unsafe { dup2(std::os::fd::AsRawFd::as_raw_fd(&null), fd) }),
        _ => {}
    }
}

/// Removes a file in a copy of this process, which does not have to be waited for.
fn remove_later(file: &Path) {
    unsafe extern "C" {
        fn fork() -> i32;
        fn close(fd: i32) -> i32;
        fn _exit(code: i32) -> !;
    }
    // SAFETY: there is one thread here, so the copy finds no lock that another one holds.
    match unsafe { fork() } {
        0 => {
            // Whoever reads what the build says must not wait for this one. The locks of the build are its
            // parent's to give back, which closing these does not do.
            // SAFETY: closes what this copy has open, which nothing here uses any more.
            (0..1024).for_each(|fd| _ = unsafe { close(fd) });
            let _ = std::fs::remove_file(file);
            // SAFETY: nothing has to be done at the end of this process.
            unsafe { _exit(0) }
        }
        pid if pid > 0 => {}
        _ => _ = std::fs::remove_file(file),
    }
}

/// Called by the compiler after it built a program, as the last thing that it does: writes the record, if
/// cargo-ftlr asked for one.
pub fn record(note: &Note, out: &Path, exe: &Path) {
    let Some(fiche) = std::env::var_os("FTLR_FICHE").map(PathBuf::from) else { return };
    if std::env::var_os("CARGO_PRIMARY_PACKAGE").is_none() || note.name().starts_with("build_script_") || note.has("--test") {
        return;
    }
    let start = std::env::var("FTLR_START").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let _ = std::fs::create_dir_all(fiche.parent().unwrap());
    let _lock = home::lock(&record_lock(&fiche), true);
    // Without cargo nobody waits for more than the program: walking through all packages takes a while.
    if std::env::var_os("FTLR_HUMAN").is_some() {
        in_background();
    }
    if let Some(text) = describe(note, out, exe, &fiche, start) {
        let part = fiche.with_extension(format!("part{}", std::process::id()));
        if std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &fiche)).is_err() {
            let _ = std::fs::remove_file(&part);
        }
    }
}

fn describe(note: &Note, out: &Path, exe: &Path, fiche: &Path, start: i128) -> Option<String> {
    // `[<triple>/]<profile>/build/<package>/<hash>/out`, with what cargo knows of the unit next to `out`.
    let build = out.ancestors().nth(3).filter(|b| b.file_name().is_some_and(|n| n == "build"))?;
    // A build without cargo has removed it.
    if std::env::var_os("FTLR_HUMAN").is_none() && !out.with_file_name("fingerprint").is_dir() {
        return None;
    }
    let profile = build.parent()?;
    let bin = note.env("CARGO_BIN_NAME")?;
    // Cargo puts it there after this: the next build looks whether it did, and if not, asks cargo.
    let is_example = note.root().is_some_and(|r| r.components().any(|c| c.as_os_str() == "examples"));
    let file = if exe.extension().is_some_and(|e| e == "exe") { format!("{bin}.exe") } else { bin.into() };
    let last = if is_example { profile.join("examples") } else { profile.into() }.join(file);
    let target = fiche.parent()?.parent()?;
    let list = out.join(format!("{}{}.d", note.name(), note.extra()));
    let Gathered { made, absent, search, runner } = gather(vec![note.clone()], build, &[list], target)?;

    let cwd = std::env::current_dir().ok()?;
    let mut text = String::new();
    let mut add_to = |fields: &[&str]| add(&mut text, fields);
    add_to(&[MARK])?;
    add_to(&["cwd", cwd.to_str()?])?;
    for a in std::env::args_os().skip(1) {
        add_to(&["arg", a.to_str()?])?;
    }
    for (n, v) in std::env::vars_os() {
        // The pipes of cargo are gone when this is used.
        if n != "CARGO_MAKEFLAGS" && n != "FTLR_FICHE" && n != "FTLR_START" && n != "FTLR_HUMAN" {
            add_to(&["env", n.to_str()?, v.to_str()?])?;
        }
    }
    for (n, v) in &note.env {
        if !ONLY_COMPILING.contains(&&**n) {
            add_to(&["given", n, v])?;
        }
    }
    for s in search {
        add_to(&["search", s.to_str()?])?;
    }
    let debug = note.codegen("debuginfo").is_some_and(|d| d != "0");
    let optimized = note.codegen("opt-level").is_some_and(|o| o != "0");
    let kind = format!("[{}{}]", if optimized { "optimized" } else { "unoptimized" }, if debug { " + debuginfo" } else { "" });
    let name = match profile.file_name()?.to_str()? {
        "debug" => "dev",
        n => n,
    };
    if runner {
        add_to(&["runner"])?;
    }
    add_to(&["profile", name, &kind])?;
    add_to(&["out", out.to_str()?])?;
    let exe_stamp = content_stamp(&std::fs::metadata(exe).ok()?);
    add_to(&["exe", exe.to_str()?, &exe_stamp])?;
    add_to(&["last", last.to_str()?])?;
    entries(made, &absent, start, &mut add_to)?;
    Some(text)
}

/// The files, directories and missing files of what a build was made of.
fn entries(mut made: Made, absent: &BTreeSet<PathBuf>, start: i128, add_to: &mut dyn FnMut(&[&str]) -> Option<()>) -> Option<()> {
    // A file that changed since the build began may not be what was compiled.
    let taken = |p: &Path, m: &std::fs::Metadata| {
        let changed = m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128;
        if changed + LATE >= start && !p.starts_with(&made.target) { "?".to_string() } else { stamp(m) }
    };
    made.sources.extend(made.others.iter().cloned());
    for f in &made.sources {
        let Ok(m) = std::fs::metadata(f) else {
            add_to(&["gone", f.to_str()?])?;
            continue;
        };
        if m.is_dir() {
            continue;
        }
        let is_source = f.extension().is_some_and(|e| e == "rs")
            && f.file_name().is_some_and(|n| n != "build.rs")
            && !f.starts_with(&made.target)
            // By the directories above it: both sets are large in a large workspace.
            && !f.ancestors().any(|a| made.forced.contains(a))
            && f.ancestors().any(|a| made.packages.contains(a));
        add_to(&["file", if is_source { "source" } else { "other" }, &taken(f, &m), f.to_str()?])?;
    }
    for f in absent {
        add_to(&["gone", f.to_str()?])?;
    }
    for (d, n) in &made.dirs {
        let m = std::fs::metadata(d).ok()?;
        add_to(&["dir", &taken(d, &m), n, d.to_str()?])?;
    }
    Some(())
}

/// What a check of the files found.
#[derive(PartialEq)]
enum Found {
    Same,
    Changed,
    ForCargo,
}

fn check(entries: &[Vec<&str>], target: &Path) -> Found {
    let mut found = Found::Same;
    for e in entries {
        let same = match e[..] {
            ["file", kind, was, path] => match std::fs::metadata(path) {
                Ok(m) if stamp(&m) == was => true,
                Ok(m) if kind == "source" && m.is_file() => {
                    found = Found::Changed;
                    true
                }
                _ => false,
            },
            ["dir", was, held, path] => std::fs::metadata(path).is_ok_and(|m| stamp(&m) == was || names(&list(Path::new(path), target)) == held),
            ["gone", path] => !Path::new(path).exists(),
            _ => true,
        };
        if !same {
            if std::env::var_os("FTLR_DIRECT").is_some_and(|v| v == "explain") {
                eprintln!("ftlr: cargo is needed, as {} is not as it was", e[e.len() - 1]);
            }
            return Found::ForCargo;
        }
    }
    found
}

/// `check` on all cores, as there are very many files.
fn check_all(entries: &[Vec<&str>], target: &Path) -> Found {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    std::thread::scope(|s| {
        let parts: Vec<_> = entries.chunks(entries.len().div_ceil(threads).max(1)).map(|c| s.spawn(move || check(c, target))).collect();
        parts.into_iter().map(|p| p.join().unwrap_or(Found::ForCargo)).fold(Found::Same, |a, b| match (a, b) {
            (Found::ForCargo, _) | (_, Found::ForCargo) => Found::ForCargo,
            (Found::Changed, _) | (_, Found::Changed) => Found::Changed,
            _ => Found::Same,
        })
    })
}

/// A program for `-msvc` has a file for debuggers, which cargo puts next to it under the name of the crate.
fn uplift_pdb(exe: &Path, last: &Path) {
    let from = exe.with_extension("pdb");
    let Some(name) = last.file_stem().and_then(|n| n.to_str()) else { return };
    let to = last.with_file_name(format!("{}.pdb", name.replace('-', "_")));
    if from.exists() && to.exists() {
        let _ = std::fs::remove_file(&to);
        // A debugger that misses it says so.
        let _ = std::fs::hard_link(&from, &to).or_else(|_| std::fs::copy(&from, &to).map(drop));
    }
}

/// Does what the command asks for and ends the process, or returns if cargo has to do it.
pub fn go(plan: &Plan) {
    let began = Instant::now();
    if record_lock(&plan.fiche).exists() {
        drop(home::lock(&record_lock(&plan.fiche), true));
    }
    let Ok(text) = std::fs::read_to_string(&plan.fiche) else { return };
    let entries: Vec<Vec<&str>> = text.split_terminator(END).map(|e| e.split(FIELD).collect()).collect();
    if entries.first().is_none_or(|e| e[..] != [MARK]) {
        return;
    }
    let all = |name: &'static str| entries.iter().filter(move |e| e[0] == name);
    let one = |name: &'static str| all(name).next().and_then(|e| e.get(1)).map(|v| Path::new(*v));
    let (Some(cwd), Some(out), Some(exe), Some(last)) = (one("cwd"), one("out"), one("exe"), one("last")) else { return };
    let Some(profile) = out.ancestors().nth(4) else { return };
    let Some(target) = plan.fiche.parent().and_then(Path::parent) else { return };
    // Only cargo knows how to run it with a runner.
    if plan.run.is_some() && all("runner").next().is_some() {
        return;
    }
    // As cargo does, so that none changes what another one reads.
    let mut locks = vec![];
    let Some(build) = out.ancestors().nth(3) else { return };
    for l in profiles(build).flat_map(|p| LOCKS.map(|l| p.join(l))) {
        if l.exists() {
            let Some(lock) = home::lock(&l, false) else { return };
            locks.push(lock);
        }
    }
    let was = all("exe").next().and_then(|e| e.get(2));
    let (Ok(made), Ok(put)) = (std::fs::metadata(exe), std::fs::metadata(last)) else { return };
    if was.is_none_or(|w| *w != content_stamp(&made)) || (made.dev(), made.ino()) != (put.dev(), put.ino()) {
        return;
    }
    let found = check_all(&entries, target);
    if found == Found::ForCargo {
        return;
    }
    let given: HashMap<&str, &str> = all("given").filter_map(|e| Some((*e.get(1)?, *e.get(2)?))).collect();
    let color = std::io::stderr().is_terminal();
    let status = |what: &str, rest: String| {
        if !plan.quiet {
            let (on, off) = if color { ("\x1b[1m\x1b[92m", "\x1b[0m") } else { ("", "") };
            eprintln!("{on}{what:>12}{off} {rest}");
        }
    };
    let package = given.get("CARGO_PKG_NAME").copied().unwrap_or_default();
    if found == Found::Changed {
        if std::env::var_os("FTLR_DIRECT").is_some_and(|v| v == "explain") {
            eprintln!("ftlr: building without cargo");
        }
        // Whatever happens from here on, cargo must build this program again when it is asked.
        match std::fs::remove_dir_all(out.with_file_name("fingerprint")) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return,
        }
        let version = given.get("CARGO_PKG_VERSION").copied().unwrap_or_default();
        let dir = given.get("CARGO_MANIFEST_DIR").copied().unwrap_or_default();
        status("Compiling", format!("{package} v{version} ({dir})"));
        let Ok(own) = std::env::current_exe() else { return };
        let mut c = Command::new(own);
        c.args(all("arg").filter_map(|e| e.get(1))).current_dir(cwd).env_clear();
        c.envs(all("env").filter_map(|e| Some((*e.get(1)?, *e.get(2)?))));
        c.env("FTLR_FICHE", &plan.fiche).env("FTLR_START", now().to_string()).env("FTLR_HUMAN", if color { "color" } else { "plain" });
        if !c.status().is_ok_and(|s| s.success()) {
            tell::error(&format!("could not compile `{package}`"));
            std::process::exit(101);
        }
        // Where cargo puts it: a new link, as programs that run keep the old file.
        // Freeing a program of this size takes a while, which a copy of this process has.
        let mut name = last.as_os_str().to_owned();
        name.push(".replaced");
        let old = PathBuf::from(name);
        let is_aside = std::fs::rename(last, &old).is_ok();
        let _ = std::fs::remove_file(last);
        if is_aside {
            remove_later(&old);
        }
        if std::fs::hard_link(exe, last).is_err()
            && let Err(e) = std::fs::copy(exe, last)
        {
            tell::error(&format!("{} cannot be written: {e}", last.display()));
            std::process::exit(101);
        }
        uplift_pdb(exe, last);
    }
    let (profile_name, kind) = all("profile").next().and_then(|e| Some((*e.get(1)?, *e.get(2)?))).unwrap_or_default();
    status("Finished", format!("`{profile_name}` profile {kind} target(s) in {:.2}s", began.elapsed().as_secs_f64()));
    drop(locks);
    let Some(args) = &plan.run else { std::process::exit(0) };
    let here = std::env::current_dir().unwrap_or_default();
    let shown = last.strip_prefix(&here).unwrap_or(last);
    status("Running", format!("`{}`", std::iter::once(shown.display().to_string()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ")));
    let mut c = Command::new(last);
    c.args(args).envs(&given);
    let mut paths: Vec<PathBuf> = all("search").filter_map(|e| e.get(1).map(PathBuf::from)).collect();
    paths.extend([out.to_path_buf(), profile.to_path_buf()]);
    paths.extend(home::linker().and_then(|l| l.ancestors().nth(2).map(|l| l.join("lib"))));
    paths.extend(std::env::var_os("LD_LIBRARY_PATH").iter().flat_map(std::env::split_paths));
    if let Ok(joined) = std::env::join_paths(paths) {
        c.env("LD_LIBRARY_PATH", joined);
    }
    let e = c.exec();
    tell::error(&format!("{} does not start: {e}", last.display()));
    std::process::exit(101)
}
