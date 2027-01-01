//! `cargo ftlr check`: cargo builds what the build needs and leaves the note of every other crate; then
//! one process loads all of them and checks the local ones, without making code for them (`checking` in
//! the compiler).
//!
//! What cargo had to say is kept in `target/ftlr/check/`, with the image of the last full run: while only
//! sources of local crates change, cargo is not asked again.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio, exit};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ftl_ir::Target;

use crate::clippy::{self, Clippy};
use crate::json::{list, member, text};
use crate::kept::{self, Kept, Use};
use crate::report::{Format, Unit, report};
use crate::unit::{Note, Walk, choose, hash_of, note_time, output, part, sweep, told, write_record};
use crate::{direct, fail, home, moved};

/// A crate of the command, as cargo tells of it.
#[derive(Default)]
pub struct Asked {
    /// The note of how to compile it.
    note: PathBuf,
    pub package: String,
    pub manifest: String,
    /// As cargo writes it, in JSON.
    target: String,
    name: String,
    kind: String,
    test: bool,
    /// For `clippy`, of a crate that is linted: its `rust-version` and the directory of its package.
    pub lint: Option<(String, String)>,
}

struct Check {
    dir: PathBuf,
    format: Format,
    colors: bool,
    quiet: bool,
    start: Instant,
    /// For `clippy`: the flags of the command.
    clippy: Option<Clippy>,
}

/// Takes what says how messages look out of the arguments.
fn form(args: &mut Vec<String>) -> (Format, Option<String>, bool, bool) {
    let (mut wanted, mut color, mut quiet) = (None, None, false);
    let mut k = 1;
    while k < args.len() {
        let a = args[k].clone();
        let mut value = |name: &str| {
            let v = a.strip_prefix(name)?;
            match v.strip_prefix('=') {
                Some(v) => Some(v.to_string()),
                None if v.is_empty() && k + 1 < args.len() => Some(args.remove(k + 1)),
                None => None,
            }
        };
        if let Some(v) = value("--message-format") {
            wanted = Some(v);
        } else if let Some(v) = value("--color") {
            color = Some(v);
        } else {
            quiet |= a == "-q" || a == "--quiet";
            k += 1;
            continue;
        }
        args.remove(k);
    }
    let colors = match color.as_deref() {
        Some("always") => true,
        Some("never") => false,
        _ => std::io::stderr().is_terminal(),
    };
    let format = match wanted.as_deref() {
        None | Some("human") => Format::Human,
        Some("short") => Format::Short,
        Some(json) => Format::Json(json.contains("rendered-ansi")),
    };
    if let Some(c) = color {
        args.insert(1, format!("--color={c}"));
    }
    let json = wanted.filter(|w| w.starts_with("json"));
    (format, json, colors, quiet)
}

/// Names the directory of a command. Another ftlr uses the same one, so that it takes over the place of the
/// images of the one before.
fn key(args: &[String]) -> String {
    let mut h = std::hash::DefaultHasher::new();
    (args, std::env::current_dir().ok()).hash(&mut h);
    let mut vars: Vec<_> = std::env::vars_os().collect();
    let other = ["_", "OLDPWD", "SHLVL", "PWD", "COLUMNS", "LINES", "FTLR_DIRECT", "FTLR_TIMES", "FTLR_WAIT", "CARGO_TARGET_DIR"];
    vars.retain(|v| !other.iter().any(|n| v.0 == *n));
    vars.sort();
    vars.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn now() -> i128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_nanos() as i128)
}

/// Runs the command with `args`, which start with `check`, in the directory for builds of ftlr.
pub fn run(mut args: Vec<String>, target: PathBuf, clippy: Option<Clippy>) -> ! {
    let start = Instant::now();
    let (format, json, colors, quiet) = form(&mut args);
    let target = std::path::absolute(&target).unwrap_or(target);
    let mut named = args.clone();
    if let Some(c) = &clippy {
        named.extend(["clippy".into(), format!("{:?}{}", c.flags, c.no_deps)]);
    }
    let dir = target.join("check").join(key(&named));
    let check = Check { dir, format, colors, quiet, start, clippy };
    home::setup_once();
    // Two checks of one command, as of an editor and of its user, would write the same files.
    let _ = std::fs::create_dir_all(&check.dir);
    let _one = home::lock(&check.dir.join("lock"), true);
    let record = check.dir.join("record");
    let direct = std::env::var_os("FTLR_DIRECT");
    let explain = direct.as_ref().is_some_and(|v| v == "explain");
    if direct.is_none_or(|v| v != "0")
        && let Ok(text) = std::fs::read_to_string(&record)
        // What another ftlr had cargo build is not for this one.
        && text.starts_with(&written_by())
    {
        let same = direct::unchanged(&text, &target);
        note_time(format_args!("{:6.1} ms looking at files", start.elapsed().as_secs_f64() * 1e3));
        match same {
            Some(changed) => {
                if !changed && let Ok(found) = std::fs::read_to_string(check.dir.join("output")) {
                    // Nothing is checked anew.
                    let problems: String = found.lines().filter(|l| !l.starts_with("checked")).map(|l| format!("{l}\n")).collect();
                    check.finish(&problems, &units_of(&text));
                }
                let (found, read) = check.compile(&units_of(&text));
                // A new file of data is not in the record: the next run has to ask cargo, which writes a new one.
                // As paths, which may be written as `dir/./file`.
                let known: HashSet<&Path> = text.split('\0').filter_map(|e| e.rsplit('\x1e').next()).map(Path::new).collect();
                if let Some(p) = read.iter().find(|p| !known.contains(p.as_path())) {
                    if explain {
                        eprintln!("ftlr: cargo is needed next time, as {} is new", p.display());
                    }
                    let _ = std::fs::remove_file(&record);
                }
                check.finish(&found, &units_of(&text));
            }
            None if explain => eprintln!("ftlr: cargo is needed"),
            None => {}
        }
    }
    let _ = std::fs::remove_file(&record);
    let _ = std::fs::remove_file(check.dir.join("output"));
    let began = now();
    let (mut units, finished) = cargo(&args, &target, json.as_deref());
    if let Some(c) = &check.clippy {
        c.choose(&args, &mut units);
    }
    check.status("Checking", &format!("{} local crates with ftlr", units.len()));
    let (found, read) = check.compile(&units);
    if let Some(text) = describe(&units, read, &target, began) {
        let _ = std::fs::write(&record, text);
    }
    check.finish_after(&found, &units, finished)
}

/// The first entry of a record.
fn written_by() -> String {
    format!("ftlr\x1e{}\0", home::identity())
}

/// The record for the next run: the files as they are, and what was asked for.
fn describe(units: &[Asked], read: Vec<PathBuf>, target: &Path, start: i128) -> Option<String> {
    let notes: Vec<Note> = units.iter().map(|u| Note::read(&u.note)).collect();
    // `<profile>/build/<package>/<hash>/out/<file>`
    let build = units.first()?.note.ancestors().nth(4).filter(|b| b.file_name().is_some_and(|n| n == "build"))?;
    let lists: Vec<PathBuf> = units.iter().zip(&notes).filter_map(|(u, n)| Some(u.note.parent()?.join(format!("{}{}.d", n.name(), n.extra())))).collect();
    let mut out = written_by() + &direct::gather(notes, build, &lists, target)?.entries(read, start)?;
    for u in units {
        let test = if u.test { "test" } else { "" };
        let (msrv, root) = u.lint.clone().unwrap_or_default();
        let fields = ["unit", &u.note.display().to_string(), &u.package, &u.manifest, &u.target, &u.name, &u.kind, test, &msrv, &root];
        out += &fields.join("\x1e");
        out.push('\0');
    }
    Some(out)
}

fn units_of(record: &str) -> Vec<Asked> {
    let one = |e: &str| {
        let w: Vec<&str> = e.strip_prefix("unit\x1e")?.split('\x1e').collect();
        let &[note, package, manifest, target, name, kind, test, msrv, root] = &w[..] else { return None };
        let [package, manifest, target, name, kind] = [package, manifest, target, name, kind].map(String::from);
        let lint = (!root.is_empty()).then(|| (msrv.into(), root.into()));
        Some(Asked { note: note.into(), package, manifest, target, name, kind, test: test == "test", lint })
    };
    record.split('\0').filter_map(one).collect()
}

/// The unit of a line `compiler-artifact` of cargo, if it is to be checked.
fn asked(line: &str) -> Option<Asked> {
    let package = text(member(line, "package_id")?);
    // Not from crates.io or git.
    if !package.starts_with("path+") && !package.contains("(path+") {
        return None;
    }
    let target = member(line, "target")?;
    let kinds: Vec<String> = list(member(target, "kind")?).into_iter().map(text).collect();
    let kind = kinds.first()?.clone();
    // These are compiled, as the build needs them.
    if kind == "custom-build" || kinds.iter().any(|k| k == "proc-macro") {
        return None;
    }
    let test = member(line, "profile").and_then(|p| member(p, "test")) == Some("true");
    let note = list(member(line, "filenames")?).into_iter().map(text).find(|f| f.ends_with(".rmeta"))?;
    let kind = if matches!(&*kind, "rlib" | "dylib" | "cdylib" | "staticlib") { "lib".into() } else { kind };
    let manifest = member(line, "manifest_path").map(text).unwrap_or_default();
    Some(Asked { note: note.into(), package, manifest, target: target.into(), name: text(member(target, "name")?), kind, test, lint: None })
}

/// Lets cargo build what the build needs, and gives the crates of the command, and the last line of JSON.
fn cargo(args: &[String], target: &Path, json: Option<&str>) -> (Vec<Asked>, Option<String>) {
    let mut given = args.to_vec();
    let end = given.iter().position(|a| a == "--").unwrap_or(given.len());
    given.insert(end, format!("--message-format={}", json.unwrap_or("json-render-diagnostics")));
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut c = Command::new(cargo);
    c.args(&given).env("CARGO_TARGET_DIR", target).stdout(Stdio::piped());
    crate::wrap(&mut c, "check", false);
    let mut child = c.spawn().unwrap_or_else(|e| fail(&format!("cargo does not start: {e}")));
    let (mut units, mut finished) = (vec![], None);
    for line in BufReader::new(child.stdout.take().expect("asked for")).lines().map_while(Result::ok) {
        let reason = member(&line, "reason").map(text);
        match reason.as_deref() {
            Some("compiler-artifact") => units.extend(asked(&line)),
            // Not before what is found.
            Some("build-finished") => {
                finished = Some(line);
                continue;
            }
            _ => {}
        }
        if json.is_some() {
            println!("{line}");
        }
    }
    let status = child.wait().unwrap_or_else(|e| fail(&format!("cargo cannot be waited for: {e}")));
    if !status.success() {
        if json.is_some() && finished.is_some() {
            println!("{{\"reason\":\"build-finished\",\"success\":false}}");
        }
        exit(status.code().unwrap_or(101));
    }
    (units, json.and(finished))
}

/// With `--target`, the crates for it: the local ones that macros and build scripts use are built for
/// this machine, too, which compiling those has checked.
fn for_one_target(units: &[Asked]) -> Vec<&Asked> {
    let targets: Vec<Option<String>> = units.iter().map(|u| Note::read(&u.note).one("--target").map(String::from)).collect();
    let mut named: Vec<&String> = targets.iter().flatten().collect();
    named.sort();
    named.dedup();
    match named[..] {
        [] => units.iter().collect(),
        [triple] => {
            choose(triple);
            units.iter().zip(&targets).filter(|(_, t)| t.is_some()).map(|(u, _)| u).collect()
        }
        _ => fail("ftlr checks for one target at a time"),
    }
}

impl Check {
    /// Checks the crates, and gives what was found, as the compiler prints it, and the files that it read.
    fn compile(&self, units: &[Asked]) -> (String, Vec<PathBuf>) {
        let start = SystemTime::now();
        let units = &for_one_target(units);
        if units.is_empty() {
            return (String::new(), vec![]);
        }
        let records = self.dir.join("records");
        std::fs::create_dir_all(&records).unwrap_or_else(|e| fail(&format!("{} cannot be made: {e}", records.display())));
        let files: Vec<PathBuf> = units.iter().map(|u| u.note.clone()).collect();
        let (mut parts, mut checked) = (vec![], false);
        let may_keep = kept::most() > 0;
        note_time(format_args!("{:6.1} ms clearing records", start.elapsed().map_or(0.0, |d| d.as_secs_f64() * 1e3)));
        let mut written = HashSet::new();
        let all: Vec<(String, Note)> = Walk::of_files(&files).collect();
        let linted: HashMap<String, &Asked> = units.iter().filter(|u| u.lint.is_some()).map(|&u| (hash_of(&u.note), u)).collect();
        // As `cargo clippy` does, for the crates that it lints.
        let all: Vec<(String, Note)> = all
            .into_iter()
            .map(|(hash, mut n)| {
                if linted.get(&hash).is_some_and(|u| u.lint.as_ref().is_some_and(|l| l.0 != clippy::RUSTC_ONLY)) {
                    n.args.extend(["--cfg".into(), "clippy".into()]);
                }
                (hash, n)
            })
            .collect();
        let kept_parts = kept::on_all(&all, |(hash, n)| {
            let env = write_record(&records, n, hash);
            may_keep.then(|| part(n, hash.clone(), &env))
        });
        let mut configured = String::new();
        let mut settings = vec![];
        if let Some(c) = &self.clippy {
            for (hash, n) in all.iter().filter(|a| linted.contains_key(&a.0)) {
                let (msrv, root) = linted[hash].lint.as_ref().expect("chosen by it");
                let toml = clippy::toml(Path::new(root));
                configured += &c.line(hash, n, msrv, root, toml.as_deref());
                settings.extend(toml.map(|t| (hash.clone(), t)));
            }
        }
        for ((hash, n), kept_part) in all.iter().zip(kept_parts) {
            written.extend(["args", "env"].map(|e| format!("{}{hash}.{e}", n.name())));
            checked |= n.codegen("overflow-checks").is_some() || n.args.iter().any(|a| a == "overflow-checks=on");
            parts.extend(kept_part);
        }
        note_time(format_args!("{:6.1} ms records", start.elapsed().map_or(0.0, |d| d.as_secs_f64() * 1e3)));
        // Those of crates that are not used any more would be loaded, too.
        sweep(&records, &written);
        // The workspace is where cargo compiles its members.
        let place = [self.dir.ancestors().nth(2).unwrap_or(&self.dir).display().to_string(), Note::read(&units[0].note).args[0].clone()];
        let mut kept = may_keep.then(|| Kept::new(self.dir.clone(), parts, start).at(place.clone(), None));
        if let Some(k) = &mut kept {
            k.adopt();
        }
        let _turn = home::turn();
        let mut c = Command::new(home::ftlr());
        c.arg(home::library()).arg(&records).arg("--check").arg(records.join("out"));
        for name in ["FTL_KEPT", "FTL_CHANGED", "FTL_PATCH", "FTL_KEEP", "FTL_CHECKED", "FTL_CHECK", "FTL_LINT", "FTL_CLIPPY"] {
            c.env_remove(name);
        }
        c.env("FTL_IMAGE", home::image()).env("FTL_STRICT", "1").env("FTL_CHECKALL", "1").env("FTL_TARGET", Target::get().triple());
        if checked {
            c.env("FTL_CHECKED", "1");
        }
        if self.clippy.is_some() {
            let file = records.join("clippy");
            std::fs::write(&file, &configured).unwrap_or_else(|e| fail(&format!("{} cannot be written: {e}", file.display())));
            c.env("FTL_CLIPPY", file);
        }
        let (from, mut to) = kept.as_ref().map_or((None, None), |k| k.find());
        let add = |c: &mut Command, from: &Option<kept::Found>, to: &Option<PathBuf>| {
            if let Some(f) = from {
                c.env("FTL_KEPT", &f.image).env("FTL_CHANGED", &f.open);
                if let Some(p) = &f.patch {
                    let file = records.join("patch");
                    let _ = std::fs::write(&file, p);
                    c.env("FTL_PATCH", file);
                }
            }
            if let Some(image) = to {
                c.env("FTL_KEEP", image);
            }
        };
        add(&mut c, &from, &to);
        note_time(format_args!("{:6.1} ms records and images", start.elapsed().map_or(0.0, |d| d.as_secs_f64() * 1e3)));
        let run = |c: &mut Command| told("checking", "", || output(c)).unwrap_or_else(|e| fail(&format!("ftlr does not start: {e}")));
        let mut r = run(&mut c);
        if from.as_ref().is_some_and(|f| f.patch.is_some()) && !r.status.success() {
            if kept::waits() {
                eprint!("{}", String::from_utf8_lossy(&r.stderr));
            }
            c.env_remove("FTL_PATCH");
            // The image differs in more than bodies from now on, so that a new one is worth having.
            to = to.or_else(|| kept.as_ref()?.place());
            add(&mut c, &None, &to);
            r = run(&mut c);
        }
        if from.is_some() && !r.status.success() {
            // What is wrong may be the image's fault: once more without it.
            ["FTL_KEPT", "FTL_CHANGED", "FTL_PATCH", "FTL_KEEP"].iter().for_each(|n| _ = c.env_remove(n));
            to = kept.as_ref().and_then(|k| k.start_over().1);
            add(&mut c, &None, &to);
            r = run(&mut c);
        }
        eprint!("{}", String::from_utf8_lossy(&r.stderr));
        if !r.status.success() {
            fail(&format!("ftlr crashed while checking ({}); this is a mistake in ftlr, and {} has what it was given", r.status, records.display()));
        }
        let (mut uses, mut read, mut found, mut keeps) = (vec![], vec![], String::new(), false);
        for l in String::from_utf8_lossy(&r.stdout).lines() {
            if crate::tell::no_image(l) {
            } else if l.starts_with("problem\x1f") || l.starts_with("checked\x1f") || l.starts_with("missing\x1f") {
                found += l;
                found.push('\n');
            } else if l.starts_with("library ") {
                note_time(format_args!("  {l}"));
            } else if l == "keeps" {
                keeps = true;
            } else if let Some((of, value)) = l.strip_prefix("baked ").and_then(|l| l.split_once(' ')) {
                if moved::is_in(value, &place) {
                    uses.push(Use::Baked(of.into()));
                }
            } else if let Some((of, path)) = l.strip_prefix("read ").and_then(|l| l.split_once(' ')) {
                // Variables are not noted: with others, `key` names another directory.
                let path = PathBuf::from(path);
                if path.exists() {
                    read.push(path.clone());
                    uses.push(Use::File(of.into(), path));
                }
            }
        }
        // A change of one has to be seen.
        for (hash, toml) in settings {
            read.push(toml.clone());
            uses.push(Use::File(hash, toml));
        }
        if let Some(k) = kept {
            k.done(&uses, to.as_deref().filter(|_| keeps), &HashSet::new());
        }
        let _ = std::fs::write(self.dir.join("output"), &found);
        (found, read)
    }

    /// A line as cargo writes them.
    fn status(&self, what: &str, rest: &str) {
        if !self.quiet {
            let (on, off) = if self.colors { ("\x1b[1m\x1b[92m", "\x1b[0m") } else { ("", "") };
            eprintln!("{on}{what:>12}{off} {rest}");
        }
    }

    fn finish(&self, found: &str, units: &[Asked]) -> ! {
        self.finish_after(found, units, None)
    }

    /// Tells what was found and ends the process. `finished` is the line that cargo ends JSON with.
    fn finish_after(&self, found: &str, units: &[Asked], finished: Option<String>) -> ! {
        let mut of = HashMap::new();
        for u in units {
            let json =
                format!("\"package_id\":{},\"manifest_path\":{},\"target\":{}", crate::tell::quoted(&u.package), crate::tell::quoted(&u.manifest), u.target);
            let src = member(&u.target, "src_path").map(text).unwrap_or_default().into();
            of.insert(hash_of(&u.note), Unit { root: src, name: u.name.clone(), kind: u.kind.clone(), test: u.test, json });
        }
        let root = units.first().map(|u| Note::read(&u.note)).and_then(|n| n.args.first().cloned()).unwrap_or_default();
        let errors = report(found, &of, Path::new(&root), self.format, self.colors);
        let checked = found.lines().find_map(|l| l.strip_prefix("checked\x1f")).unwrap_or_default();
        let (bodies, failed) = checked.split_once('\x1f').unwrap_or(("0", "0"));
        if failed != "0" {
            eprintln!("warning: ftlr could not check {failed} bodies, by a mistake of its own");
        }
        if matches!(self.format, Format::Json(_)) {
            println!("{{\"reason\":\"build-finished\",\"success\":{}}}", errors == 0 && finished.as_ref().is_none_or(|f| f.contains("true")));
        }
        if let Some(c) = &self.clippy {
            c.tell_missing(found);
        }
        if errors == 0 {
            let seconds = self.start.elapsed().as_secs_f64();
            self.status("Checked", &format!("{} local crates, {bodies} bodies anew, in {seconds:.2}s", of.len()));
        }
        exit(if errors == 0 { 0 } else { 101 })
    }
}
