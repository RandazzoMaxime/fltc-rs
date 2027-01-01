//! The first build of a program in a directory starts from the image that one in another directory left, as of
//! another worktree of the same sources.
//!
//! The list of an image says what it was made of in words that hold anywhere: the arguments and variables of
//! each crate without the names of the directories, the contents of its files, and which crates have such a
//! name in their code. A crate for which all of that is the same here is taken as it is; one of which only
//! sources differ is patched or compiled again like after a change; all others are compiled again.
//!
//! The image and its objects get a second name in this directory, so that whoever made them may remove them,
//! and from then on it is one of its own. `FTLR_ADOPT=0` turns this off.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::kept::{self, Kept, Part, Use};
use crate::moved::{self, Place};
use crate::unit::{note_time, told};
use crate::{blake3, room, tell};

/// The names that stand for the target directory and the workspace.
fn anywhere() -> Place {
    ["$T".into(), "$R".into()]
}

/// The size and hash of a file.
fn content(p: &Path) -> Option<String> {
    let data = std::fs::read(p).ok()?;
    Some(format!("{}:{}", data.len(), blake3::hash(&data)))
}

/// Whether a file has this content, which its size often settles already.
fn has_content(p: &Path, was: &str) -> bool {
    let size = std::fs::metadata(p).map(|m| m.len().to_string()).ok();
    was.split_once(':').is_some_and(|w| size.as_deref() == Some(w.0)) && content(p).as_deref() == Some(was)
}

fn variable(name: &str) -> String {
    let mut h = std::hash::DefaultHasher::new();
    std::env::var_os(name).hash(&mut h);
    format!("{:016x}", h.finish())
}

/// The files below a directory with their contents: all of them, or those of a package that are not sources.
pub(crate) fn files_below(dir: &Path, of_package: bool, out: &mut String) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            let is_other = of_package && (name == "target" || name.starts_with('.') || path.join("Cargo.toml").exists());
            if !is_other {
                files_below(&path, of_package, out);
            }
        } else {
            // Libraries in C are only read by the linker; `.rs` files of a package are looked at by themselves.
            let is_skipped = if of_package {
                name.ends_with(".rs") || name.starts_with('.')
            } else {
                name.ends_with(".a") || name.ends_with(".o") || name.contains(".ftlr-")
            };
            if !is_skipped {
                let _ = write!(out, "\0{name}\0{}", content(&path).unwrap_or_default());
            }
        }
    }
}

/// The lines of a list that start with `file ` or `more `, by their first word.
fn lines<'a>(list: &'a str, start: &'a str) -> impl Iterator<Item = &'a str> {
    list.lines().filter_map(move |l| l.strip_prefix(start))
}

/// What a list says about an image of another directory, as far as it is of use here.
struct Theirs {
    image: PathBuf,
    list: String,
    place: Place,
}

/// What this build takes of it.
struct Taken {
    theirs: Theirs,
    uses: Vec<Use>,
    list: String,
    /// How many crates of this build are as in the image, and whether some is another one.
    same: usize,
    /// A line for each that is not as it was, for `FTLR_TIMES`.
    why: String,
    differs: bool,
}

impl Kept {
    /// What makes a crate, with the names of the directories taken out. A crate with macros that may read files
    /// which the compiler is not told of also has the files of its package that are not sources.
    fn portable(&self, p: &Part, macros: &HashSet<&str>) -> String {
        let mut text = moved::moved(&p.given, &self.place, &anywhere());
        if let Some(m) = &p.macros {
            text += &content(m).unwrap_or_default();
        }
        if let Some(d) = &p.out_dir {
            files_below(d, false, &mut text);
        }
        if !p.is_fixed
            && p.externs.iter().any(|e| macros.contains(&**e))
            && let Some(d) = &p.package
        {
            files_below(d, true, &mut text);
        }
        blake3::hash(text.as_bytes())
    }

    fn all_portable(&self) -> Vec<String> {
        let macros: HashSet<&str> = self.parts.iter().filter(|p| p.macros.is_some()).map(|p| &*p.hash).collect();
        kept::on_all(&self.parts, |p| self.portable(p, &macros))
    }

    /// The lines of a list that are for other directories.
    pub(crate) fn more(&self, list: &str, uses: &[Use]) -> String {
        let mut out = format!("more root {}\t{}\n", self.place[1], self.place[0]);
        for (p, given) in self.parts.iter().zip(self.all_portable()) {
            let _ = writeln!(out, "more given {} {given}", p.hash);
        }
        // The files as the list has them; one that changed while it was compiled has no content to go by.
        let files: Vec<(&str, &str)> = lines(list, "file ").filter_map(|l| l.split_once(' ')?.1.split_once(' ')).filter(|f| f.0 != "late").collect();
        // Also not one that changed since the list was made: the image has what it was before.
        let now = |f: &(&str, &str)| content(Path::new(f.1)).filter(|_| kept::told(Path::new(f.1)) == f.0);
        for ((_, file), content) in files.iter().zip(kept::on_all(&files, now)) {
            if let Some(c) = content {
                let _ = writeln!(out, "more content {c} {file}");
            }
        }
        for u in uses {
            let _ = match u {
                Use::File(h, p) => writeln!(out, "more read {h} {}", p.display()),
                Use::Variable(h, n) => writeln!(out, "more asked {h} {} {n}", variable(n)),
                Use::Baked(h) => writeln!(out, "more baked {h}"),
                Use::InBody(h) => writeln!(out, "more inbody {h}"),
            };
        }
        out
    }

    /// Takes the image of another directory, if this one never had one. `find` then goes on as with its own.
    pub fn adopt(&mut self) {
        let has_been = self.dir.join("last").exists() || !kept::images(&self.dir).is_empty();
        if has_been || kept::most() == 0 || std::env::var_os("FTLR_ADOPT").is_some_and(|v| v == "0") {
            return;
        }
        let Some(taken) = told("looking for images of other directories", "", || self.best()) else { return };
        if let Err(why) = told("taking an image", &taken.theirs.image.display().to_string(), || self.take(&taken)) {
            note_time(format_args!("   no image taken: {why}"));
            return;
        }
        note_time(format_args!("   {} of {} crates are as in the image{}", taken.same, self.parts.len(), taken.why));
        (self.uses, self.differs, self.taken) = (taken.uses, taken.differs, true);
        kept::only_some(&self.dir);
    }

    /// The image of another directory with the most crates of this build.
    fn best(&self) -> Option<Taken> {
        let name = |d: &Path| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let is_check = |d: &Path| d.parent().is_some_and(|p| name(p) == "check");
        // As `name-hash.ftlr`, for the build of a program.
        let own = name(&self.dir);
        let start = own.rsplit_once('-').map_or(String::new(), |n| format!("{}-", n.0));
        let of_same = |d: &Path| match self.program {
            Some(_) => name(d).starts_with(&start) && name(d).ends_with(".ftlr"),
            None => is_check(d),
        };
        let dirs = kept::listed().into_iter().filter(|d| *d != self.dir && of_same(d));
        let mut found: Vec<(usize, std::time::SystemTime, Theirs)> = dirs
            .filter_map(|d| {
                let image = kept::images(&d).into_iter().find(|i| i.exists())?;
                let list = std::fs::read_to_string(image.with_extension("list")).ok()?;
                let (version, rest) = list.split_once('\n')?;
                let (root, target) = lines(rest, "more root ").next()?.split_once('\t')?;
                let theirs: HashSet<&str> = rest.lines().filter_map(|l| l.split(' ').next()).collect();
                let shared = self.parts.iter().filter(|p| theirs.contains(&*p.hash)).count();
                // The same program, with the same features and profile; or a check of nearly the same crates.
                let is_it = match &self.program {
                    Some(h) => theirs.contains(&**h),
                    None => shared * 10 >= self.parts.len() * 9,
                };
                let time = std::fs::metadata(image.with_extension("list")).and_then(|m| m.modified()).ok()?;
                let place = [target.to_string(), root.to_string()];
                (version == kept::version() && is_it).then_some((shared, time, Theirs { image, list, place }))
            })
            .collect();
        found.sort_by_key(|f| std::cmp::Reverse((f.0, f.1)));
        found.truncate(3);
        let portable = self.all_portable();
        let mut best: Option<Taken> = None;
        for (shared, _, theirs) in found {
            if best.as_ref().is_some_and(|b| b.same >= shared) {
                break;
            }
            let taken = self.compare(theirs, &portable);
            if taken.same > best.as_ref().map_or(0, |b| b.same) {
                best = Some(taken);
            }
        }
        best
    }

    /// The list of an image as it reads here, and what this build knows of files and variables from it.
    fn compare(&self, theirs: Theirs, portable: &[String]) -> Taken {
        let list = &theirs.list;
        let at = |s: &str| moved::moved(s, &theirs.place, &self.place);
        let pairs = |start: &'static str| lines(list, start).filter_map(|l| l.split_once(' '));
        let given: HashMap<&str, &str> = pairs("more given ").collect();
        let contents: HashMap<String, &str> = pairs("more content ").map(|(c, p)| (at(p), c)).collect();
        // The files that are not as they were, or of which that is not known.
        let files: Vec<(&str, String)> = pairs("file ").filter_map(|(h, l)| Some((h, at(l.split_once(' ')?.1)))).collect();
        // The time is looked at first, so that a change after the contents were read is seen.
        let is_same = kept::on_all(&files, |(_, p)| {
            let told = kept::told(Path::new(p));
            contents.get(p).is_some_and(|c| has_content(Path::new(p), c)).then_some(told)
        });
        let changed: HashSet<&str> = files.iter().zip(&is_same).filter(|f| f.1.is_none()).map(|f| f.0.0).collect();
        // Those that are another crate here, whatever their sources say.
        let mut other: HashMap<&str, &str> = lines(list, "more baked ").map(|h| (h, "has a path of the build in its code")).collect();
        for (h, l) in pairs("more asked ") {
            if l.split_once(' ').is_none_or(|(was, name)| variable(name) != was) {
                other.insert(h, "a variable that it reads has another value");
            }
        }
        for (p, now) in self.parts.iter().zip(portable) {
            if given.get(&*p.hash) != Some(&&**now) {
                other.insert(&p.hash, "its arguments, variables or generated files differ, or it is new");
            }
        }
        // A file that is gone cannot be patched.
        other.extend(files.iter().filter(|f| !Path::new(&f.1).exists()).map(|f| (f.0, "a file of it is gone")));
        let mut uses: Vec<Use> = pairs("more read ").map(|(h, p)| Use::File(h.into(), at(p).into())).collect();
        uses.sort_by(|a, b| match (a, b) {
            (Use::File(a, p), Use::File(b, q)) => (a, p).cmp(&(b, q)),
            _ => std::cmp::Ordering::Equal,
        });
        uses.extend(pairs("more asked ").filter_map(|(h, l)| Some(Use::Variable(h.into(), l.split_once(' ')?.1.into()))));
        uses.extend(lines(list, "more baked ").map(|h| Use::Baked(h.into())));
        uses.extend(lines(list, "more inbody ").map(|h| Use::InBody(h.into())));
        let stamps = self.stamps(&uses);
        let now: HashMap<&str, &String> = self.parts.iter().map(|p| &*p.hash).zip(&stamps).collect();
        let lent: HashSet<&str> = list.lines().skip(1).filter_map(|l| l.strip_suffix(" lent")?.split(' ').next()).collect();
        let mut out = format!("{}\n", kept::version());
        let mut same = 0;
        for l in list.lines().skip(1).filter(|l| !l.starts_with("file ") && !l.starts_with("more ")) {
            let mut words = l.split(' ');
            let (Some(hash), Some(was)) = (words.next(), words.next()) else { continue };
            let stamp = match now.get(hash) {
                None => was.to_string(),
                Some(_) if other.contains_key(hash) => "0:0.0:0".to_string(),
                // As after a change of these files.
                Some(s) if changed.contains(hash) => format!("{}.moved:0", s.split_once('.').map_or(&***s, |s| s.0)),
                Some(s) => {
                    same += 1;
                    s.to_string()
                }
            };
            let _ = writeln!(out, "{hash} {stamp}{}", if lent.contains(hash) { " lent" } else { "" });
        }
        for ((h, p), same) in files.iter().zip(is_same) {
            let told = same.unwrap_or_else(|| "late".into());
            let _ = writeln!(out, "file {h} {told} {p}");
        }
        let _ = writeln!(out, "more root {}\t{}", self.place[1], self.place[0]);
        // What the image was made of stays what it was, wherever it is.
        for l in lines(list, "more ").filter(|l| !l.starts_with("root ")) {
            let _ = writeln!(out, "more {}", at(l));
        }
        let differs = self.parts.iter().any(|p| other.contains_key(&*p.hash));
        let why = self.parts.iter().filter_map(|p| {
            let why = other.get(&*p.hash).copied().or_else(|| changed.contains(&*p.hash).then_some("its sources differ"))?;
            Some(format!("\n      {}: {why}", p.root.as_deref().unwrap_or(Path::new(&p.hash)).display()))
        });
        let why = why.collect();
        Taken { theirs, uses, list: out, same, differs, why }
    }

    /// Gives the image and what belongs to it a name in this directory.
    fn take(&self, taken: &Taken) -> Result<(), String> {
        let from = &taken.theirs.image;
        let (Some(dir), Some(name)) = (from.parent(), from.file_name().and_then(|n| n.to_str())) else { return Err("it has no name".into()) };
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let image = self.dir.join(name);
        // Names that the other one removes on the way.
        let link = |from: &Path, to: &Path| match std::fs::hard_link(from, to) {
            Ok(()) => Ok(()),
            Err(e) if !from.exists() => Err(format!("{}: {e}", from.display())),
            // On another disk: a copy takes room of its own.
            Err(_) => {
                let (need, free) = (room::needed(room::used(from)), room::free(&self.dir));
                if !kept::waits() && free < need {
                    tell::not_copied(&self.dir, need, free);
                    return Err("no room for a copy".into());
                }
                std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string())
            }
        };
        // What the image was made of has its paths.
        let mut made_at = taken.theirs.place.clone();
        for e in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
            let Some(ending) = e.file_name().to_str().and_then(|n| n.strip_prefix(name)).map(str::to_string) else { continue };
            let Some(kind) = ending.strip_prefix('.') else { continue };
            let to = self.dir.join(format!("{name}{ending}"));
            match kind {
                // Written again in place by later builds: a file of its own.
                "global.o" | "hot" | "problems" => _ = std::fs::copy(e.path(), to).map_err(|e| e.to_string())?,
                "moved" => made_at = moved::read(from).ok_or("its paths are not known")?.0,
                k if k.ends_with('o') => link(&e.path(), &to)?,
                _ => {}
            }
        }
        moved::write(&image, &made_at, &self.place).map_err(|e| e.to_string())?;
        link(from, &image)?;
        let uses: String = taken
            .uses
            .iter()
            .map(|u| match u {
                Use::File(h, p) => format!("read {h} {}\n", p.display()),
                Use::Variable(h, n) => format!("asked {h} {n}\n"),
                Use::Baked(h) => format!("baked {h}\n"),
                Use::InBody(h) => format!("inbody {h}\n"),
            })
            .collect();
        for (file, text) in [(self.dir.join("uses"), &uses), (self.dir.join("last"), &taken.list), (image.with_extension("list"), &taken.list)] {
            std::fs::write(file, text).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
