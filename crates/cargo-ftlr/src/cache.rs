//! Proc macros and build scripts that were linked before, for any target directory.
//!
//! The key of one made of crates from the registry or from git, whose sources never change, has all that goes
//! into it, so an entry is never out of date; variables that the sources read are compared. One with local
//! crates has their roots in its key and their other files in the entry, which are compared by their contents.
//! All of that without the names of the target directory and the workspace, and it is not kept if the program
//! has one of them in it.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::kept::Use;
use crate::moved::{self, Place};
use crate::{home, kept};

/// How much the entries may take, in MB, if `FTLR_SHARED_MB` does not say otherwise.
const MOST: u64 = 2048;

/// An entry that may or may not be there.
pub struct Entry {
    at: PathBuf,
    /// Files outside of the registry whose content is part of the key.
    covered: Vec<PathBuf>,
    /// With local crates: the target directory and the workspace.
    local: Option<Place>,
}

/// The names that stand for those.
fn anywhere() -> Place {
    ["$T".into(), "$R".into()]
}

fn content(p: &Path) -> Option<String> {
    Some(crate::blake3::hash(&std::fs::read(p).ok()?))
}

fn dir() -> PathBuf {
    home::dir().join("programs")
}

/// A variable and its value, on one line.
fn variable(name: &str) -> String {
    format!("{name} {:?}", std::env::var_os(name))
}

impl Entry {
    /// `made_of` is all that the program is compiled from.
    pub fn new(made_of: &str, covered: Vec<PathBuf>, local: Option<Place>) -> Entry {
        Entry { at: dir().join(crate::blake3::hash(made_of.as_bytes())), covered, local }
    }

    /// The entries for this key, of which there is one for each set of contents of the local files.
    fn all(&self) -> Vec<PathBuf> {
        if self.local.is_none() {
            return vec![self.at.clone()];
        }
        let name = self.at.file_name().unwrap_or_default().to_string_lossy().into_owned() + "-";
        let all = std::fs::read_dir(dir()).into_iter().flatten().flatten();
        all.filter(|e| e.file_name().to_string_lossy().starts_with(&name)).map(|e| e.path()).collect()
    }

    /// Puts the program, and what a macro declares, where the compiler would have, and gives what was read.
    pub fn take(&self, program: &Path, declared: &Path) -> Option<Vec<Use>> {
        let (at, uses) = self.all().into_iter().find_map(|at| Some((at.clone(), self.fits(&at)?)))?;
        if at.join("declared.rs").exists() {
            std::fs::copy(at.join("declared.rs"), declared).ok()?;
        }
        // In one piece, as cargo may run the one that is there.
        let part = program.with_extension("part");
        std::fs::copy(at.join("program"), &part).ok()?;
        std::fs::rename(part, program).ok()?;
        // Tells that it is in use.
        let _ = std::fs::File::options().write(true).open(at.join("read")).and_then(|f| f.set_modified(SystemTime::now()));
        Some(uses)
    }

    /// What was read for an entry, if it is the same here.
    fn fits(&self, at: &Path) -> Option<Vec<Use>> {
        let read = std::fs::read_to_string(at.join("read")).ok()?;
        let mut lines = read.lines();
        let of = lines.next()?;
        lines
            .map(|l| match l.strip_prefix('\t') {
                Some(file) => {
                    let (of, rest) = file.split_once(' ')?;
                    let (was, path) = rest.split_once(' ')?;
                    let path = PathBuf::from(moved::moved(path, &anywhere(), self.local.as_ref()?));
                    (content(&path)? == was).then(|| Use::File(of.into(), path))
                }
                None => {
                    let name = l.split(' ').next()?;
                    (variable(name) == l).then(|| Use::Variable(of.into(), name.into()))
                }
            })
            .collect()
    }

    /// Keeps a program of the crate with this hash. Not if it has read other files, or names the target directory.
    pub fn put(&self, program: &Path, declared: Option<&Path>, of: &str, uses: &[Use]) {
        let mut read = format!("{of}\n");
        for u in uses {
            match u {
                Use::Variable(_, name) => read += &format!("{}\n", variable(name)),
                Use::File(_, p) if self.covered.contains(p) => {}
                Use::File(of, p) => {
                    let (Some(place), Some(path), Some(was)) = (&self.local, p.to_str(), content(p)) else { return };
                    read += &format!("\t{of} {was} {}\n", moved::moved(path, place, &anywhere()));
                }
                Use::Baked(_) | Use::InBody(_) => return,
            }
        }
        let Ok(data) = std::fs::read(program) else { return };
        let target = std::env::var_os("CARGO_TARGET_DIR").unwrap_or_default();
        let has_root = self.local.as_ref().is_some_and(|p| p.iter().any(|d| d.is_empty() || has(&data, d.as_ref())));
        if target.is_empty() || has(&data, &target) || has_root || !kept::has_room(&home::dir(), 1) {
            return;
        }
        let part = dir().join(format!("part-{}", std::process::id()));
        let at = match &self.local {
            Some(_) => {
                self.at.with_file_name(format!("{}-{}", self.at.file_name().unwrap_or_default().to_string_lossy(), crate::blake3::hash(read.as_bytes())))
            }
            None => self.at.clone(),
        };
        let done = std::fs::create_dir_all(&part).is_ok()
            && std::fs::copy(program, part.join("program")).is_ok()
            && declared.is_none_or(|d| std::fs::copy(d, part.join("declared.rs")).is_ok())
            && std::fs::write(part.join("read"), read).is_ok();
        // Others see all of an entry or none of it. One that is there already stays.
        if !done || std::fs::rename(&part, &at).is_err() {
            let _ = std::fs::remove_dir_all(part);
        }
        trim();
    }
}

fn has(data: &[u8], text: &OsStr) -> bool {
    let (text, first) = (text.as_bytes(), text.as_bytes()[0]);
    data.iter().enumerate().any(|(k, &b)| b == first && data[k..].starts_with(text))
}

/// The same for a directory of files, such as the objects of C.
pub fn trim_files(dir: &Path) {
    let most = most();
    let about = |e: std::fs::DirEntry| {
        let m = e.metadata().ok()?;
        Some((m.modified().ok()?, m.len(), e.path()))
    };
    let mut all: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(about).collect();
    all.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut total = 0;
    for (_, size, p) in all {
        total += size;
        if total > most {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn most() -> u64 {
    std::env::var("FTLR_SHARED_MB").ok().and_then(|n| n.parse().ok()).unwrap_or(MOST) << 20
}

/// Removes those that were not used for the longest time, until all are small enough.
fn trim() {
    let most = most();
    let about = |p: PathBuf| {
        let used = std::fs::metadata(p.join("read")).and_then(|m| m.modified()).unwrap_or_else(|_| SystemTime::now());
        let size: u64 = std::fs::read_dir(&p).into_iter().flatten().flatten().filter_map(|f| Some(f.metadata().ok()?.len())).sum();
        (used, size, p)
    };
    let mut all: Vec<_> = std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| about(e.path())).collect();
    all.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut total = 0;
    for (_, size, p) in all {
        total += size;
        if total > most {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}
