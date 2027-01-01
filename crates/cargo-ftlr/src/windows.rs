//! How a Windows program is linked: by the gcc of mingw for `-gnu`, by `lld-link` for `-msvc`, or by
//! the linker that cargo gives (`-C linker`).

use std::path::{Path, PathBuf};
use std::process::Command;

use ftl_ir::Target;

/// Among the words for the linker: what `#![windows_subsystem]` says, after this.
pub const SUBSYSTEM: &str = "-Wl,--subsystem,";
/// Among the words for the linker of `-msvc`: the C runtime is part of the program.
pub const CRT_STATIC: &str = "--crt-static";

/// Whether an argument for the linker leaves all code where it was put, so that a program can be patched later.
pub fn keeps_code(arg: &str) -> bool {
    // A library or a file of resources that a build script names.
    if Path::new(arg).is_file() {
        return true;
    }
    let arg = arg.to_ascii_lowercase();
    // Otherwise only libraries, the folders of these, and what does not touch the sections.
    ["-l", "/defaultlib:", "/libpath:", "/nodefaultlib", "/entry:", "/subsystem:", "/stack:", "/manifest"].iter().any(|a| arg.starts_with(a))
}

/// The command that links `objects` into `exe`, which is written as `out`. `link` are the `-L`, `-l` and arguments of the crates.
///
/// A program of some hundred crates has more of them than a command may have arguments, and gcc hands all of its own
/// to the linker in one variable. So the linker reads them from `list`.
pub fn linker(linker: Option<&str>, out: &Path, exe: &Path, objects: &[&Path], link: &[String], list: &Path) -> std::io::Result<Command> {
    if Target::get() == Target::WindowsMsvc {
        return of_msvc(linker, out, exe, objects, link, list);
    }
    let mut seen = std::collections::HashSet::new();
    // Every crate names the folders of all others that it uses; they come before what is looked for in them.
    let (paths, others): (Vec<&String>, Vec<&String>) = link.iter().partition(|l| l.starts_with("-L"));
    let mut text = String::new();
    let mut add = |word: &str| {
        for c in word.chars() {
            if c.is_whitespace() || matches!(c, '\\' | '\'' | '"') {
                text.push('\\');
            }
            text.push(c);
        }
        text.push('\n');
    };
    objects.iter().for_each(|o| add(&o.display().to_string()));
    paths.iter().filter(|&&l| seen.insert(l)).for_each(|l| add(l));
    let mut c = Command::new(linker.unwrap_or("x86_64-w64-mingw32-gcc"));
    c.arg("-o").arg(out);
    // Each is there once, a file of resources must not come twice; a group looks in all of them again.
    add("--start-group");
    for l in others.into_iter().filter(|l| seen.insert(l)) {
        match l.strip_prefix("-Wl,") {
            Some(words) => words.split(',').for_each(&mut add),
            None if l.starts_with("-l") || !l.starts_with('-') => add(l),
            None => _ = c.arg(l),
        }
    }
    add("--end-group");
    // C asks for it, and rustc gives it, too.
    add("-l:libpthread.a");
    std::fs::write(list, text)?;
    // No DLL of mingw is needed; the unwinder is `runtime/unwind_windows.rs`.
    c.arg(format!("-Wl,@{}", list.display())).arg("-static");
    Ok(c)
}

/// The same for `lld-link`, or `link.exe`, with the libraries and options that rustc gives.
fn of_msvc(linker: Option<&str>, out: &Path, exe: &Path, objects: &[&Path], link: &[String], list: &Path) -> std::io::Result<Command> {
    let mut seen = std::collections::HashSet::new();
    let folders: Vec<&str> = link.iter().filter_map(|l| l.strip_prefix("-L")).filter(|d| seen.insert(*d)).collect();
    // What the folders have, each in the first that has it.
    let mut there: std::collections::HashMap<String, PathBuf> = std::collections::HashMap::new();
    for e in folders.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()) {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".lib") || name.ends_with(".a") {
            there.entry(name).or_insert_with(|| e.path());
        }
    }
    // A static library of a build script may have the name of either system.
    let library = |name: &str| {
        // `core` names its C runtime as an option, verbatim.
        if name.starts_with('/') {
            return name.into();
        }
        let own = format!("{name}.lib");
        match there.contains_key(&own) {
            true => own,
            false => there.get(&format!("lib{name}.a")).map_or(own, |p| p.display().to_string()),
        }
    };
    let mut words = vec!["/NOLOGO".to_string()];
    words.extend(objects.iter().map(|o| o.display().to_string()));
    words.extend(folders.iter().map(|d| format!("/LIBPATH:{d}")));
    let mut whole = false;
    let is_static = link.iter().any(|l| l == CRT_STATIC);
    // `core` and `libc` are compiled here as for the C runtime in its DLL, whatever the program asks.
    let of_the_dll = |l: &str| ["-l/defaultlib:msvcrt", "-lmsvcrt"].contains(&l);
    for l in link.iter().filter(|l| !l.starts_with("-L") && !(is_static && (of_the_dll(l) || *l == CRT_STATIC))) {
        let word = match l.as_str() {
            "-Wl,--whole-archive" | "-Wl,--no-whole-archive" => {
                whole = l == "-Wl,--whole-archive";
                continue;
            }
            l => match (l.strip_prefix(SUBSYSTEM), l.strip_prefix("-l")) {
                // The entry is that of a program with `main`, whatever the window.
                (Some(kind), _) => {
                    words.extend([format!("/SUBSYSTEM:{kind}"), "/ENTRY:mainCRTStartup".into()]);
                    continue;
                }
                (None, Some(name)) if whole => format!("/WHOLEARCHIVE:{}", library(name)),
                (None, Some(name)) => library(name),
                // Files and what `-C link-arg` says.
                (None, None) => l.into(),
            },
        };
        // A file of resources must not come twice.
        if seen.insert(l) {
            words.push(word);
        }
    }
    let crt = if is_static { "libcmt" } else { "msvcrt" };
    words.extend([format!("/DEFAULTLIB:{crt}"), "/NXCOMPAT".into(), "/OPT:REF,NOICF".into()]);
    // A file for debuggers, which the program names without its folder. It has no lines, and no names of
    // functions that are local to their object.
    words.extend(["/DEBUG".into(), "/PDBALTPATH:%_PDB%".into(), format!("/OUT:{}", out.display())]);
    if out != exe {
        words.push(format!("/PDB:{}", exe.with_extension("pdb").display()));
    }
    std::fs::write(list, words.iter().map(|w| quoted(w) + "\n").collect::<String>())?;
    let linker = linker.unwrap_or("lld-link");
    let mut c = Command::new(linker);
    if Path::new(linker).file_stem().is_some_and(|n| n == "rust-lld" || n == "lld") {
        c.args(["-flavor", "link"]);
    }
    c.arg(format!("@{}", list.display()));
    Ok(c)
}

/// A word in a file of arguments, as Windows reads them: a `\` means itself, but not before a `"`.
fn quoted(word: &str) -> String {
    if !word.is_empty() && !word.contains(|c: char| c.is_whitespace() || c == '"') {
        return word.into();
    }
    let (mut out, mut slashes) = (String::from("\""), 0);
    for c in word.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// What to add to the messages of a linker for `-msvc` that did not find the libraries of Microsoft.
pub fn hint(messages: &str) -> &'static str {
    let libraries = ["msvcrt.lib", "libcmt.lib", "kernel32.lib", "ntdll.lib"];
    let missing = messages.lines().any(|l| l.contains("could not open") && libraries.iter().any(|n| l.contains(n)));
    match missing && Target::get() == Target::WindowsMsvc {
        true => {
            "\nThe libraries of Microsoft are not found. cargo-xwin gets them, under Microsoft's licence:\n    \
             cargo install cargo-xwin\n    eval \"$(cargo xwin env --target x86_64-pc-windows-msvc)\"\n"
        }
        false => "",
    }
}
