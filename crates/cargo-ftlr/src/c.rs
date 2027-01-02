//! The C compiler and the archiver that build scripts get: this program under the names `ftlr-cc` and
//! `ftlr-ar`, which hands all of it to the real ones, except that
//!
//! - an object that was compiled before from the same preprocessed text is taken from `FTLR_HOME`;
//! - a source is compiled in the background while cargo goes on, and so is the archive with it, unless
//!   it looks like a test of what the compiler can do, see `can_wait`. `OUT.ftlr-job` says how to make
//!   `OUT`, and whoever makes it holds a lock on that file. What links waits for that lock, and does
//!   the work itself if it was not done. Fewer of these compile at once than there are processors.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::SystemTime;

use crate::{fail, home, kept};

/// Sources larger than this are always compiled in the background.
const LARGE: u64 = 1 << 20;
/// What tells that C did not compile.
pub const NOT_MADE: &str = " cannot be made from C: ";
/// Between the records of a job, and between the fields of one.
const END: char = '\x01';
const FIELD: char = '\0';

/// The real compiler.
pub fn cc() -> OsString {
    std::env::var_os("FTLR_CC").or_else(|| std::env::var_os("CC")).unwrap_or_else(|| "cc".into())
}

fn ar() -> OsString {
    std::env::var_os("FTLR_AR").unwrap_or_else(|| "ar".into())
}

/// Ours may be chosen already, by a cargo above this one that perhaps has another home: it would start itself for ever.
fn real(chosen: Option<OsString>, kept: Option<OsString>, ours: &Path, other: &str) -> OsString {
    chosen.filter(|v| Path::new(v).file_name() != ours.file_name()).or(kept).unwrap_or_else(|| other.into())
}

/// Gives the build scripts that cargo runs our names, and returns the variables that this has set.
/// Does nothing if the user chose a compiler in a way that this would not see.
pub fn give(cargo: &mut Command, links: bool) -> Vec<&'static str> {
    let var = |n: &str| std::env::var_os(n);
    let chosen = std::env::vars_os()
        .filter_map(|v| v.0.into_string().ok())
        .any(|n| matches!(&*n, "TARGET_CC" | "HOST_CC" | "TARGET_AR" | "HOST_AR") || (n.starts_with("CC_x86_64") || n.starts_with("AR_x86_64")));
    let has_arguments = [var("CC"), var("AR")].iter().flatten().any(|v| v.to_string_lossy().contains(char::is_whitespace));
    // With another target the compiler for it is not the one for this machine, and `CC` would be taken for both.
    let crosses = var("CARGO_BUILD_TARGET").is_some() || cargo.get_args().any(|a| a == "--target" || a.to_str().is_some_and(|a| a.starts_with("--target=")));
    if var("FTLR_C").is_some_and(|v| v == "0") || chosen || has_arguments || crosses || in_configuration() {
        return vec![];
    }
    let Ok(own) = std::env::current_exe() else { return vec![] };
    let dir = home::dir();
    let link = |name: &str| {
        let at = dir.join(name);
        if std::fs::read_link(&at).ok().as_ref() != Some(&own) {
            let new = dir.join(format!("{name}-{}", std::process::id()));
            std::os::unix::fs::symlink(&own, &new).and_then(|()| std::fs::rename(&new, &at)).ok()?;
        }
        Some(at)
    };
    let (Some(()), Some(our_cc), Some(our_ar)) = (std::fs::create_dir_all(&dir).ok(), link("ftlr-cc"), link("ftlr-ar")) else { return vec![] };
    let real = |name: &str, kept: &str, ours: &Path, other: &str| real(var(name), var(kept), ours, other);
    cargo.env("FTLR_CC", real("CC", "FTLR_CC", &our_cc, "cc")).env("FTLR_AR", real("AR", "FTLR_AR", &our_ar, "ar"));
    cargo.env("CC", our_cc).env("AR", our_ar);
    if !links {
        // Nothing would wait for the work, and its errors would not be seen.
        cargo.env("FTLR_C_DEFER", "0");
    }
    vec!["CC", "AR"]
}

/// Whether a configuration of cargo sets `CC` or `AR`, which what we set would hide.
fn in_configuration() -> bool {
    let cwd = std::env::current_dir().unwrap_or_default();
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")));
    let dirs = cwd.ancestors().map(|d| d.join(".cargo")).chain(home);
    dirs.flat_map(|d| [d.join("config"), d.join("config.toml")]).filter_map(|f| std::fs::read_to_string(f).ok()).any(|text| {
        text.lines().any(|l| {
            let l = l.trim_start();
            // `target = ..` of `[build]` is another target, too.
            ["CC", "AR", "target"].iter().any(|n| l.strip_prefix(n).is_some_and(|r| r.trim_start().starts_with(['=', '.'])))
        })
    })
}

/// What this process is to do if it was started as one of these, or to finish a job.
pub fn main() -> Option<ExitCode> {
    let mut args = std::env::args_os();
    let name = PathBuf::from(args.next()?);
    let args: Vec<OsString> = args.collect();
    match name.file_name()?.to_str()? {
        "ftlr-cc" => Some(compiler(name.parent()?, &args)),
        "ftlr-ar" => Some(archiver(&args)),
        _ if args.first().is_some_and(|a| a == "--c-job") => Some(match run(Path::new(args.get(1)?)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        }),
        _ if args.first().is_some_and(|a| a == "--c-object") && args.len() > 2 => Some(object(Path::new(&args[1]), &args[2..])),
        _ => None,
    }
}

fn pass(program: OsString, args: &[OsString]) -> ! {
    let e = Command::new(&program).args(args).exec();
    fail(&format!("{} does not start: {e}", program.display()))
}

/// `OUT.ftlr-KIND`.
fn beside(out: &Path, kind: &str) -> PathBuf {
    let mut name = out.as_os_str().to_os_string();
    name.push(".ftlr-");
    name.push(kind);
    name.into()
}

/// A command `-c one_source -o object` that is well understood.
struct Compile {
    source: PathBuf,
    object: PathBuf,
    /// All arguments but the name of the object.
    rest: Vec<String>,
}

fn compilation(args: &[OsString]) -> Option<Compile> {
    let args: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let (mut source, mut object, mut rest, mut only) = (None, None, vec![], false);
    let mut left = args.iter();
    while let Some(&a) = left.next() {
        // Other files are written, or read, than those that are named.
        let odd =
            ["-M", "-x", "@", "-gsplit", "--coverage", "-ftest-coverage", "-fprofile", "-fauto-profile", "-save-temps", "-fdump", "-fplugin", "-specs", "-Wa,"];
        if odd.iter().any(|o| a.starts_with(o)) || matches!(a, "-E" | "-S" | "-") {
            return None;
        }
        if let Some(o) = a.strip_prefix("-o") {
            object = Some(PathBuf::from(if o.is_empty() { left.next()? } else { o }));
            continue;
        }
        rest.push(a.to_string());
        only |= a == "-c";
        let takes = [
            "-I",
            "-D",
            "-U",
            "-include",
            "-imacros",
            "-isystem",
            "-iquote",
            "-idirafter",
            "-isysroot",
            "--sysroot",
            "-arch",
            "--param",
            "-B",
            "-Xassembler",
            "-Xpreprocessor",
        ];
        if takes.contains(&a) {
            rest.push(left.next()?.to_string());
        } else if !a.starts_with('-') {
            let known = Path::new(a).extension().is_some_and(|e| ["c", "S", "cc", "cpp", "cxx"].iter().any(|k| e == *k));
            if !known || source.replace(PathBuf::from(a)).is_some() {
                return None;
            }
        }
    }
    only.then_some(())?;
    Some(Compile { source: source?, object: object?, rest })
}

/// What tells apart all that the object is made of.
fn key(c: &Compile) -> Option<String> {
    let program = PathBuf::from(cc());
    let found = if program.components().count() > 1 {
        program
    } else {
        std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&program)).find(|p| p.is_file())?
    };
    let found = found.canonicalize().ok()?;
    let m = found.metadata().ok()?;
    let out = Command::new(cc()).args(c.rest.iter().filter(|a| *a != "-c")).arg("-E").stderr(Stdio::null()).output().ok()?;
    let text = out.status.success().then_some(out.stdout)?;
    // What the assembler reads by itself is not in the text.
    if text.windows(7).any(|w| w == b".incbin") {
        return None;
    }
    let debug = c.rest.iter().any(|a| a.starts_with("-g") && a != "-g0");
    let out_dir = std::env::var("OUT_DIR").ok().filter(|d| !d.is_empty());
    let args: Vec<String> = c.rest.iter().map(|a| out_dir.as_ref().map_or(a.clone(), |d| a.replace(d, "$OUT_DIR"))).collect();
    let vars = ["GCC_EXEC_PREFIX", "COMPILER_PATH", "SOURCE_DATE_EPOCH"].map(std::env::var_os);
    let mut all = format!("{found:?} {} {} {args:?} {vars:?}\n", m.len(), m.mtime()).into_bytes();
    if debug {
        all.extend(format!("{:?}\n", std::env::current_dir().ok()?).into_bytes());
        all.extend(text);
    } else {
        // Without debuginfo, where the lines are from does not matter.
        for l in text.split_inclusive(|&b| b == b'\n').filter(|l| !l.starts_with(b"# ")) {
            all.extend_from_slice(l);
        }
    }
    Some(crate::blake3::hash(&all).to_string())
}

/// Puts a copy of a file in one piece.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let part = beside(to, &format!("copy-{}", std::process::id()));
    std::fs::copy(from, &part)?;
    std::fs::rename(part, to)
}

/// Waits for an earlier job for this file and forgets it.
fn claim(out: &Path) {
    let job = beside(out, "job");
    if let Ok(f) = File::open(&job) {
        let _ = f.lock();
        let _ = std::fs::remove_file(&job);
    }
}

/// Whether what called us is a build script itself, whose objects `ftlr-ar` or our linking will see.
/// `make` or `cmake` may archive them with another program.
fn by_build_script() -> bool {
    let parent = std::fs::read_to_string(format!("/proc/{}/comm", std::os::unix::process::parent_id())).unwrap_or_default();
    parent.starts_with("build-script") || parent.starts_with("build_script")
}

/// Whether the build script does not need to see how the compilation goes. It does when it tries what
/// the compiler can do: such sources are written into `OUT_DIR` (the flags of the `cc` crate) or
/// compiled with warnings as errors. Large ones are never tests.
fn can_wait(c: &Compile) -> bool {
    let generated = std::env::var_os("OUT_DIR").is_some_and(|d| c.source.starts_with(d));
    std::fs::metadata(&c.source).is_ok_and(|m| m.len() > LARGE || !generated && !c.rest.iter().any(|a| a.starts_with("-Werror")))
}

fn compiler(home: &Path, args: &[OsString]) -> ExitCode {
    let Some(c) = compilation(args) else {
        if !args.iter().any(|a| a == "-c" || a == "-S" || a == "-E") {
            // It links, maybe with what is still being made.
            if let Err(e) = wait_all(args.iter().filter_map(|a| a.to_str())) {
                fail(&e);
            }
        }
        pass(cc(), args)
    };
    claim(&c.object);
    let later = std::env::var_os("FTLR_C_DEFER").is_none_or(|v| v != "0") && by_build_script() && can_wait(&c);
    let shared = std::env::var_os("FTLR_SHARED").is_none_or(|v| v != "0");
    let dir = if shared { home.join("c") } else { PathBuf::new() };
    let mut command: Vec<OsString> = c.rest.iter().map(Into::into).collect();
    command.extend(["-o".into(), c.object.clone().into_os_string()]);
    if !later {
        return object(&dir, &command);
    }
    // The linker refuses this if it ever sees it.
    std::fs::write(&c.object, "ftlr: not compiled yet (\n").unwrap_or_else(|e| fail(&format!("{}: {e}", c.object.display())));
    let own = std::env::current_exe().unwrap_or_default().into_os_string();
    command.splice(0..0, [own, "--c-object".into(), dir.into()]);
    match enqueue(&c.object, &command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&format!("no job for {}: {e}", c.object.display())),
    }
}

/// Takes the object from `dir`, or compiles it and keeps it there. Without a `dir`, only compiles.
fn object(dir: &Path, args: &[OsString]) -> ExitCode {
    let parsed = compilation(args).filter(|_| !dir.as_os_str().is_empty());
    let Some((c, entry)) = parsed.and_then(|c| key(&c).map(|k| (c, dir.join(k)))) else { pass(cc(), args) };
    if copy(&entry.with_extension("o"), &c.object).is_ok() {
        // Some build scripts try a flag and look for warnings.
        eprint!("{}", std::fs::read_to_string(entry.with_extension("err")).unwrap_or_default());
        let _ = File::options().write(true).open(entry.with_extension("o")).and_then(|f| f.set_modified(SystemTime::now()));
        return ExitCode::SUCCESS;
    }
    let r = Command::new(cc()).args(args).stdin(Stdio::inherit()).output().unwrap_or_else(|e| fail(&format!("the C compiler does not start: {e}")));
    let _ = std::io::Write::write_all(&mut std::io::stdout(), &r.stdout);
    let _ = std::io::Write::write_all(&mut std::io::stderr(), &r.stderr);
    if r.status.success() && std::fs::create_dir_all(dir).is_ok() && kept::has_room(dir, 1) {
        // The warnings first, so that who finds the object finds them too.
        if r.stderr.is_empty() || std::fs::write(entry.with_extension("err"), &r.stderr).is_ok() {
            let _ = copy(&c.object, &entry.with_extension("o"));
        }
        crate::cache::trim_files(dir);
    }
    ExitCode::from(r.status.code().unwrap_or(1) as u8)
}

/// One of as many locks as there are processors, for one compilation in the background.
fn slot() -> Option<File> {
    // One processor stays for the compiler, which is on the critical path. A lower priority for C
    // would let it starve on a busy machine, and then linking waits for it.
    let most = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1));
    let dir = home::dir().join("c-turns");
    std::fs::create_dir_all(&dir).ok()?;
    let mine = std::process::id() as usize % most;
    let at = |k: usize| dir.join(((mine + k) % most).to_string());
    // Any that is free, and else wait without asking again and again.
    (0..most).find_map(|k| home::lock(&at(k), false)).or_else(|| home::lock(&at(0), true))
}

fn archiver(args: &[OsString]) -> ExitCode {
    let text: Option<Vec<&str>> = args.iter().map(|a| a.to_str()).collect();
    let Some(text) = text else { pass(ar(), args) };
    let Some(at) = text.iter().position(|a| a.ends_with(".a")) else { pass(ar(), args) };
    let out = Path::new(text[at]);
    let job = beside(out, "job");
    let pending = |a: &&str| beside(Path::new(a), "job").exists();
    let operation = text[0].trim_start_matches('-');
    // It only adds members or their index.
    let adds = at == 1 && operation.chars().all(|c| "cqrsDuvS".contains(c));
    let members = &text[2.min(text.len())..];
    if adds && !out.exists() {
        claim(out);
    }
    if !adds || !job.exists() && !members.iter().any(pending) {
        if let Err(e) = wait_all(text.iter().copied()) {
            fail(&e);
        }
        pass(ar(), args);
    }
    let mut command = vec![ar()];
    command.extend(args.iter().cloned());
    let base = beside(out, "base");
    if !job.exists() {
        let _ = std::fs::remove_file(&base);
        let _ = std::fs::rename(out, &base);
        // An archive with nothing in it.
        std::fs::write(out, "!<arch>\n").unwrap_or_else(|e| fail(&format!("{}: {e}", out.display())));
    }
    if let Err(e) = enqueue(out, &command) {
        fail(&format!("no job for {}: {e}", out.display()));
    }
    ExitCode::SUCCESS
}

/// Adds a command to the job that makes `out`, and starts it if nobody does that job.
fn enqueue(out: &Path, command: &[OsString]) -> std::io::Result<()> {
    let _queue = home::lock(&beside(out, "lock"), true);
    let job = beside(out, "job");
    let fields = |all: &mut dyn Iterator<Item = String>| all.collect::<Vec<_>>().join(&FIELD.to_string());
    let mut text = match std::fs::read_to_string(&job) {
        Ok(t) => t,
        Err(_) => {
            let env = std::env::vars().filter(|v| v.0 != "CARGO_MAKEFLAGS" && v.0 != "MAKEFLAGS").map(|(n, v)| format!("{n}={v}"));
            let cwd = std::env::current_dir()?.display().to_string();
            format!("{}{END}{cwd}{END}{}", out.display(), fields(&mut env.into_iter()))
        }
    };
    text.push(END);
    text += &fields(&mut command.iter().map(|a| a.to_string_lossy().into_owned()));
    // In place, as the lock is on this file.
    std::fs::write(&job, text)?;
    let held = File::open(&job)?;
    if held.try_lock().is_ok() {
        let log = File::create(beside(out, "log"))?;
        // The lock is the child's too, as it has the same open file as its input.
        Command::new(std::env::current_exe()?).arg("--c-job").arg(&job).stdin(held).stdout(log.try_clone()?).stderr(log).process_group(0).spawn()?;
    }
    Ok(())
}

/// Does a job. The caller holds its lock.
fn run(job: &Path) -> Result<(), String> {
    let mut done = 0;
    loop {
        let queue = job.to_string_lossy().strip_suffix("job").map(|s| PathBuf::from(format!("{s}lock")));
        let queue = queue.and_then(|q| home::lock(&q, true));
        let text = std::fs::read_to_string(job).map_err(|e| format!("{}: {e}", job.display()))?;
        let records: Vec<Vec<&str>> = text.split(END).map(|r| r.split(FIELD).collect()).collect();
        let [out, cwd, env, commands @ ..] = &records[..] else { return Err(format!("{} is cut short", job.display())) };
        let (out, cwd) = (Path::new(out[0]), Path::new(cwd[0]));
        let full = cwd.join(out);
        let (part, base) = (beside(&full, "part"), beside(&full, "base"));
        let is_archive = out.extension().is_some_and(|e| e == "a");
        if done == commands.len() {
            // A build script that runs again has removed the archive: this one is of no use then.
            if !is_archive || full.exists() {
                std::fs::rename(&part, &full).map_err(|e| format!("{}: {e}", full.display()))?;
            }
            let _ = std::fs::remove_file(base);
            let _ = std::fs::remove_file(beside(&full, "log"));
            let _ = std::fs::remove_file(job);
            return Ok(());
        }
        drop(queue);
        if done == 0 {
            let _ = std::fs::remove_file(&part);
            if base.exists() {
                std::fs::copy(&base, &part).map_err(|e| format!("{}: {e}", part.display()))?;
            }
        }
        for command in &commands[done..] {
            // Members that are still being compiled.
            for a in command.iter().skip(1).filter(|a| cwd.join(a) != full) {
                wait(&cwd.join(a))?;
            }
            let mut c = Command::new(command[0]);
            c.args(command[1..].iter().map(|a| if cwd.join(a) == full { part.as_os_str() } else { OsStr::new(a) }));
            c.current_dir(cwd).env_clear().envs(env.iter().filter_map(|e| e.split_once('='))).stdin(Stdio::null());
            let turn = command.get(1).is_some_and(|a| *a == "--c-object").then(slot);
            let r = c.output().map_err(|e| format!("{} does not start: {e}", command[0]))?;
            drop(turn);
            eprint!("{}", String::from_utf8_lossy(&r.stderr));
            if !r.status.success() {
                return Err(format!("`{}` failed ({})\n{}", command.join(" "), r.status, String::from_utf8_lossy(&r.stderr)));
            }
            done += 1;
        }
    }
}

/// Returns when `out` is what it has to be.
fn wait(out: &Path) -> Result<(), String> {
    let job = beside(out, "job");
    loop {
        let Ok(held) = File::open(&job) else { return Ok(()) };
        held.lock().map_err(|e| format!("{}: {e}", job.display()))?;
        // Done, or another one took its place.
        if std::fs::metadata(&job).is_ok_and(|m| m.ino() == held.metadata().map_or(0, |h| h.ino())) {
            // It was killed, or it failed: once more, here.
            // An archive says nothing more than the object that it waits for.
            return run(&job).map_err(|e| if e.contains(NOT_MADE) { e } else { format!("{}{NOT_MADE}{e}", out.display()) });
        }
    }
}

/// Waits for all that a linker with these arguments may read.
pub fn wait_all<'a>(args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    // Every crate names the folders of all others that it uses, which is some ten thousand times in all.
    let mut seen = std::collections::HashSet::new();
    for a in args.filter(|a| seen.insert(*a)) {
        match a.strip_prefix("-L") {
            Some(dir) => {
                for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = e.path();
                    if let Some(out) = path.to_str().and_then(|p| p.strip_suffix(".ftlr-job")) {
                        wait(Path::new(out))?;
                    }
                }
            }
            None => wait(Path::new(a))?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cargo_above_this_one_does_not_make_it_call_itself() {
        let (os, ours) = (|s: &str| Some(OsString::from(s)), Path::new("/home/1/ftlr-cc"));
        assert_eq!(real(None, None, ours, "cc"), "cc");
        assert_eq!(real(os("clang"), None, ours, "cc"), "clang");
        for above in ["/home/1/ftlr-cc", "/home/2/ftlr-cc"] {
            assert_eq!(real(os(above), os("clang"), ours, "cc"), "clang");
            assert_eq!(real(os(above), None, ours, "cc"), "cc");
        }
    }
}
