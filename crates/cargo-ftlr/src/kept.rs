//! Builds after a change.
//!
//! At the end of a build the compiler splits off a process that writes all of its memory to a file, an image (see
//! `FTL_KEEP` in `ftlr.rs`), and a list next to it tells which crates it has. The next build goes on from there: only
//! crates that are different now or new, and those that use them, are compiled. It leaves an image too if the
//! old one has less and less in common with what is worked on.
//!
//! If nothing but the bodies of functions changed since an image was made, the compiler needs not load
//! any crate again, only make what depends on those bodies (`FTL_PATCH`). Such a build leaves no image,
//! and the ones after it compare with the same one.
//!
//! The first build of a program in a directory can start from the image that one in another directory left, as
//! of another worktree, see `adopt`.
//!
//! Cargo decides whether that is done: `incremental = false` in a profile, or `CARGO_INCREMENTAL=0`, turns
//! it off, and it is off for `--release`.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::moved::Place;
use crate::{home, room, tell};

/// How long an image stays when there are too many, for those of one package not to push out each other.
const UNUSED: Duration = Duration::from_secs(600);
/// How much later than a change the time of a file may be, as the system does not look at the clock each time.
const LATE: Duration = Duration::from_millis(20);

/// One crate of a program.
pub struct Part {
    pub hash: String,
    /// The hashes of the crates that it uses.
    pub externs: Vec<String>,
    /// Changes with whatever the crate is made of, see `stamp`.
    pub stamp: String,
    /// Its root file.
    pub root: Option<PathBuf>,
    /// Whether it is one that nobody works on, such as those from crates.io.
    pub is_fixed: bool,
    /// Its arguments and variables.
    pub given: String,
    /// The directory of its package.
    pub package: Option<PathBuf>,
    /// Where its build script writes.
    pub out_dir: Option<PathBuf>,
    /// The program of its macros.
    pub macros: Option<PathBuf>,
}

pub struct Kept {
    /// In the directory for incremental builds that cargo names.
    pub(crate) dir: PathBuf,
    pub(crate) parts: Vec<Part>,
    /// What the last build told about files and variables.
    pub(crate) uses: Vec<Use>,
    /// The target directory and the workspace.
    pub(crate) place: Place,
    /// The hash of the program, if this is about one.
    pub(crate) program: Option<String>,
    /// An image was taken from elsewhere in which some crate is of no use here: a new one is worth having
    /// with this build already, so that the next one can patch.
    pub(crate) differs: bool,
    /// This build took an image of another directory.
    pub taken: bool,
    /// When this build began.
    pub(crate) start: SystemTime,
}

/// Something outside of a crate's own directory that it depends on.
pub enum Use {
    /// By the hash of the crate.
    File(String, PathBuf),
    Variable(String, String),
    /// The crate has a path of this build in its code, so that it is not the same elsewhere.
    Baked(String),
    /// Only code of functions has one: a patch makes them again.
    InBody(String),
}

/// An image that a build can go on from.
pub struct Found {
    pub image: PathBuf,
    /// The hashes of the crates that have to be compiled, with commas between them.
    pub open: String,
    /// The files that changed, if it may be enough to patch some bodies: a line with the hash of the crate
    /// and the path for each.
    pub patch: Option<String>,
}

/// How many programs are kept, in all packages.
pub fn most() -> usize {
    std::env::var("FTLR_KEPT").ok().and_then(|n| n.parse().ok()).unwrap_or(4)
}

/// Changes with a file.
fn about(p: &Path) -> Option<(&Path, u64, Option<SystemTime>)> {
    std::fs::metadata(p).ok().map(|m| (p, m.len(), m.modified().ok()))
}

/// What a crate is made of, as far as cargo knows it, too: `given` are its arguments and variables. The
/// part before the `.` changes with all but the contents of `files`.
pub fn stamp(given: impl Hash, files: &[PathBuf], out_dir: Option<&Path>) -> String {
    let mut h = std::hash::DefaultHasher::new();
    given.hash(&mut h);
    files.hash(&mut h);
    let mut of_files = std::hash::DefaultHasher::new();
    files.iter().for_each(|f| about(f).hash(&mut of_files));
    let mut add = |p: &Path| about(p).hash(&mut h);
    // Build scripts write there.
    let mut left: Vec<PathBuf> = out_dir.map(Into::into).into_iter().collect();
    while let Some(d) = left.pop() {
        let mut all: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().collect();
        all.sort_by_key(|e| e.file_name());
        for e in all {
            let path = e.path();
            // Only the linker reads libraries in C, which may still be in the making.
            let of_c = path.extension().is_some_and(|e| e == "a" || e == "o") || e.file_name().to_string_lossy().contains(".ftlr-");
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                left.push(path);
            } else if !of_c {
                add(&path);
            }
        }
    }
    format!("{:016x}.{:016x}", h.finish(), of_files.finish())
}

/// `f` of each, on all cores: there are thousands of files to look at.
pub fn on_all<T: Sync, R: Send>(all: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    std::thread::scope(|s| {
        let parts: Vec<_> = all.chunks(all.len().div_ceil(threads).max(1)).map(|c| s.spawn(|| c.iter().map(&f).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|p| p.join().expect("no panic")).collect()
    })
}

/// What a list says of a file.
pub(crate) fn told(p: &Path) -> String {
    let m = std::fs::metadata(p).ok();
    let time = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
    format!("{}:{}", m.map_or(0, |m| m.len()), time.map_or(0, |t| t.as_nanos()))
}

/// The compiler and the library that an image is of.
pub(crate) fn version() -> String {
    home::image().file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The crates of a build by their hashes: the stamp, and whether others have found functions of it by their names.
type Parts = HashMap<String, (String, bool)>;

/// The files of each crate of a list that may change, with what it says of them.
fn read_files(file: &Path) -> Vec<(String, String, PathBuf)> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let one = |l: &str| {
        let mut words = l.strip_prefix("file ")?.splitn(3, ' ');
        Some((words.next()?.to_string(), words.next()?.to_string(), words.next()?.into()))
    };
    text.lines().filter_map(one).collect()
}

/// Reads what `Kept::list` gives, if it is from this version.
fn read_list(file: &Path) -> Option<Parts> {
    let text = std::fs::read_to_string(file).ok()?;
    let (first, list) = text.split_once('\n')?;
    let one = |l: &str| {
        let mut words = l.split(' ');
        Some((words.next()?.to_string(), (words.next()?.to_string(), words.next().is_some())))
    };
    let is_crate = |l: &&str| !l.starts_with("file ") && !l.starts_with("more ");
    (first == version()).then(|| list.lines().filter(is_crate).filter_map(one).collect())
}

/// The images in a directory, the newest first, by their lists. One may be on its way.
pub(crate) fn images(dir: &Path) -> Vec<PathBuf> {
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut all: Vec<(SystemTime, PathBuf)> = files.filter(|p| p.extension().is_some_and(|e| e == "list")).map(|p| (time(&p), p)).collect();
    all.sort();
    all.into_iter().rev().map(|(_, p)| p.with_extension("")).collect()
}
/// The crates of an image from another place in which functions have a path of that place in their code.
fn in_bodies(image: &Path) -> HashSet<String> {
    if crate::moved::read(image).is_none() {
        return HashSet::new();
    }
    let text = std::fs::read_to_string(image.with_extension("list")).unwrap_or_default();
    text.lines().filter_map(|l| l.strip_prefix("more inbody ")).map(String::from).collect()
}

/// Removes all images of a program but one, with all that belongs to them. Whoever reads another one now goes on with it.
fn remove_images(dir: &Path, but: Option<&Path>) {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().split('.').next().unwrap().to_string()).unwrap_or_default();
    let but = but.map(name);
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if name(&p).starts_with("image-") && Some(name(&p)) != but {
            let _ = std::fs::remove_file(&p);
        }
    }
}

impl Kept {
    pub fn new(dir: PathBuf, mut parts: Vec<Part>, start: SystemTime) -> Kept {
        parts.sort_by(|a, b| a.hash.cmp(&b.hash));
        let read = |l: &str| match l.splitn(3, ' ').collect::<Vec<_>>()[..] {
            ["read", h, p] => Some(Use::File(h.into(), p.into())),
            ["asked", h, n] => Some(Use::Variable(h.into(), n.into())),
            ["baked", h] => Some(Use::Baked(h.into())),
            ["inbody", h] => Some(Use::InBody(h.into())),
            _ => None,
        };
        let uses = std::fs::read_to_string(dir.join("uses")).unwrap_or_default().lines().filter_map(read).collect();
        Kept { dir, parts, uses, place: Default::default(), program: None, differs: false, taken: false, start }
    }
    /// Where the files are, and for the build of a program its hash: what the images of others are found by.
    pub fn at(self, place: Place, program: Option<String>) -> Kept {
        Kept { place, program, ..self }
    }
    /// The stamp of each crate, with what it uses.
    pub(crate) fn stamps(&self, uses: &[Use]) -> Vec<String> {
        let mut more: HashMap<&str, std::hash::DefaultHasher> = HashMap::new();
        let mut vars: HashMap<&str, std::hash::DefaultHasher> = HashMap::new();
        let files: Vec<&Path> = uses.iter().filter_map(|u| if let Use::File(_, f) = u { Some(&**f) } else { None }).collect();
        let mut looked = on_all(&files, |f| about(f)).into_iter();
        for u in uses {
            match u {
                Use::File(of, _) => {
                    let h = more.entry(of).or_default();
                    let what = looked.next().expect("one for each file");
                    what.hash(h);
                    // The compiler may have seen it as it was before that.
                    if what.and_then(|w| w.2).is_some_and(|t| t + LATE >= self.start) {
                        self.start.hash(h);
                    }
                }
                Use::Variable(of, n) => (n, std::env::var_os(n)).hash(vars.entry(of).or_default()),
                Use::Baked(_) | Use::InBody(_) => {}
            }
        }
        let of = |m: &HashMap<&str, std::hash::DefaultHasher>, h: &str| m.get(h).cloned().unwrap_or_default().finish();
        let one = |p: &Part| {
            let (given, files) = p.stamp.split_once('.').unwrap_or((&p.stamp, ""));
            format!("{given}:{:016x}.{files}:{:016x}", of(&vars, &p.hash), of(&more, &p.hash))
        };
        self.parts.iter().map(one).collect()
    }
    fn list(&self, stamps: &[String], uses: &[Use], lent: &HashSet<String>) -> String {
        let one = |(p, s): (&Part, &String)| format!("{} {s}{}\n", p.hash, if lent.contains(&p.hash) { " lent" } else { "" });
        let mut out = format!("{}\n{}", version(), self.parts.iter().zip(stamps).map(one).collect::<String>());
        let roots = self.parts.iter().filter(|p| !p.is_fixed).filter_map(|p| Some((&p.hash, p.root.as_ref()?)));
        let read = uses.iter().filter_map(|u| if let Use::File(h, p) = u { Some((h, p)) } else { None });
        let mut seen = HashSet::new();
        let all: Vec<(&String, &PathBuf)> = roots.chain(read).filter(|f| seen.insert(*f)).collect();
        let start = self.start;
        let lines = on_all(&all, |(h, p)| {
            // One that changed while it was read is another one the next time.
            let late = about(p).and_then(|w| w.2).is_some_and(|t| t + LATE >= start);
            format!("file {h} {} {}\n", if late { "late".into() } else { told(p) }, p.display())
        });
        out.extend(lines);
        out
    }
    /// The files that changed since a list was made, if no crate differs from it in another way.
    fn may_patch(&self, image: &Path, stamps: &[String], list: &Parts) -> Option<String> {
        let given = |s: &str| s.split_once('.').map(|p| p.0.to_string());
        let mut touched = HashSet::new();
        for (p, s) in self.parts.iter().zip(stamps) {
            let was = &list.get(&p.hash)?.0;
            if was != s {
                if p.is_fixed || given(was) != given(s) {
                    return None;
                }
                touched.insert(&*p.hash);
            }
        }
        let mut out = String::new();
        for (h, was, path) in read_files(&image.with_extension("list")) {
            if touched.contains(&*h) && was != told(&path) {
                out += &format!("{h} {}\n", path.display());
            }
        }
        (!touched.is_empty() && !out.is_empty() || touched.is_empty() && !in_bodies(image).is_empty()).then_some(out)
    }
    /// The crates of a build that have to be compiled if the functions in them that have a path of another place
    /// cannot be made again, and those that use them.
    fn elsewhere(&self, image: &Path) -> HashSet<&str> {
        let of = in_bodies(image);
        self.with_users(self.parts.iter().map(|p| &*p.hash).filter(|h| of.contains(*h)).collect())
    }
    /// The hashes of the crates that are not as in a list, and of those that use them.
    fn stale(&self, stamps: &[String], list: &Parts) -> HashSet<&str> {
        let is_same = |p: &Part, s: &String| list.get(&p.hash).is_some_and(|l| l.0 == *s);
        self.with_users(self.parts.iter().zip(stamps).filter(|(p, s)| !is_same(p, s)).map(|(p, _)| &*p.hash).collect())
    }
    fn with_users<'a>(&'a self, mut all: HashSet<&'a str>) -> HashSet<&'a str> {
        loop {
            let more: Vec<&str> =
                self.parts.iter().filter(|p| !all.contains(&*p.hash) && p.externs.iter().any(|e| all.contains(&**e))).map(|p| &*p.hash).collect();
            if more.is_empty() {
                return all;
            }
            all.extend(more);
        }
    }
    /// The image to go on from, and where a new one goes if that helps the builds to come.
    pub fn find(&self) -> (Option<Found>, Option<PathBuf>) {
        tell::not_written(&self.dir);
        let stamps = self.stamps(&self.uses);
        let own = images(&self.dir);
        // Its process may still write it, which takes less time than to do without.
        if let Some(first) = own.first().filter(|i| !i.exists()) {
            drop(home::lock(&first.with_extension("lock"), true));
        }
        let mut best: Option<(usize, PathBuf, HashSet<&str>)> = None;
        // One that only bodies are to be patched in is better than all others.
        let mut patch = None;
        // Other programs, and this one with other dependencies, share many crates.
        let others = self.dir.parent().and_then(|p| std::fs::read_dir(p).ok()).into_iter().flatten().flatten().map(|e| e.path());
        let others: Vec<PathBuf> = others.filter(|d| *d != self.dir).flat_map(|d| images(&d)).collect();
        for i in own.iter().chain(&others) {
            let Some(list) = i.exists().then(|| read_list(&i.with_extension("list"))).flatten() else { continue };
            let open = self.stale(&stamps, &list);
            // Others in the image would go on to use what they found by its name.
            if list.iter().any(|(h, l)| l.1 && (open.contains(&**h) || !self.parts.iter().any(|p| p.hash == *h))) {
                continue;
            }
            // Not one that is older than an image with nothing to do.
            if patch.is_none() && own.contains(i) && best.as_ref().is_none_or(|b| !b.2.is_empty()) {
                patch = self.may_patch(i, &stamps, &list).map(|files| (i.clone(), files));
            }
            let mut same = self.parts.len() - open.len();
            if patch.as_ref().is_some_and(|p| p.0 == *i) {
                same = usize::MAX;
            }
            if best.as_ref().is_none_or(|b| same > b.0) && (same > 0 || own.contains(i)) {
                best = Some((same, i.clone(), open));
            }
        }
        remove_images(&self.dir, best.as_ref().map(|b| &*b.1));
        let is_wanted = self.differs
            || best.as_ref().is_none_or(|(_, image, open)| {
                // What did not change since the last build will not change in the next one either.
                let now = read_list(&self.dir.join("last")).map(|l| self.stale(&stamps, &l));
                !own.contains(image)
                    || now.is_none_or(|now| open.iter().any(|o| !now.contains(o)))
                    || self.parts.iter().any(|p| p.is_fixed && open.contains(&*p.hash))
            });
        let found = best.map(|(_, image, mut open)| {
            let _ = std::fs::write(image.parent().unwrap().join("used"), "");
            let patch = patch.filter(|p| p.0 == image).map(|p| p.1);
            // Without a patch, which makes these functions again, their crates are compiled.
            open.extend(self.elsewhere(&image));
            Found { image, open: open.into_iter().collect::<Vec<_>>().join(","), patch }
        });
        (found, if is_wanted { self.place() } else { None })
    }
    /// The same if what there is does not work: a new one takes its place.
    pub fn start_over(&self) -> (Option<Found>, Option<PathBuf>) {
        remove_images(&self.dir, None);
        (None, self.place())
    }
    /// The name of a new image, if this program may have one. Whether there is room for it is known to the
    /// compiler only, which sees how large it gets.
    pub fn place(&self) -> Option<PathBuf> {
        std::fs::create_dir_all(&self.dir).ok()?;
        let mut h = std::hash::DefaultHasher::new();
        (self.start, std::process::id()).hash(&mut h);
        has_place(&self.dir).then(|| self.dir.join(format!("image-{:016x}", h.finish())))
    }
    /// After a build. `made` is the image that it leaves, and `lent` are crates that others have found functions of.
    pub fn done(self, uses: &[Use], made: Option<&Path>, lent: &HashSet<String>) {
        let text = |u: &Use| match u {
            Use::File(h, p) => format!("read {h} {}\n", p.display()),
            Use::Variable(h, n) => format!("asked {h} {n}\n"),
            Use::Baked(h) => format!("baked {h}\n"),
            Use::InBody(h) => format!("inbody {h}\n"),
        };
        let mut list = self.list(&self.stamps(uses), uses, lent);
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("uses"), uses.iter().map(text).collect::<String>());
        let _ = std::fs::write(self.dir.join("last"), &list);
        if let Some(image) = made {
            // Only an image can be taken elsewhere, so this is not needed with each build.
            list += &self.more(&list, uses);
            let _ = std::fs::write(image.with_extension("list"), list);
            only_some(&self.dir);
            if waits() {
                drop(home::lock(&image.with_extension("lock"), true));
            }
        }
    }
}

/// The crates that most macros are made of. An image that one macro leaves serves others which
/// have the same of these; all other crates of theirs are compiled from their sources.
pub const SHARED: [&str; 5] = ["proc_macro", "proc_macro2", "quote", "syn", "unicode_ident"];
/// How many such images stay, with a few hundred MB for each. A package can have several versions of
/// `syn` with different features, each with an image of its own.
const SETS: usize = 6;

/// What a macro does about the image for the crates that it shares with others.
pub enum Shared {
    /// It is there.
    From(PathBuf),
    /// Nobody has made it, or is making it: this build does, and holds the claim on it until then.
    /// The name is a new one, so that nothing that somebody may still read is written over.
    Make(PathBuf, std::fs::File),
}

/// `key` changes with all that the shared crates are made of. `None` while another one makes the image:
/// waiting would take about as long as doing without it.
pub fn shared(key: &str) -> Option<Shared> {
    let dir = home::dir().join("macros");
    std::fs::create_dir_all(&dir).ok()?;
    let ready = dir.join(format!("{key}.ready"));
    let claim = dir.join(format!("{key}.claim"));
    // One that is being written, or could not be, names nothing.
    if let Some(name) = std::fs::read_to_string(&ready).ok().filter(|n| n.starts_with("image-")) {
        let image = dir.join(&name);
        if image.is_file() {
            // Tells that it is in use. Not by writing it again, which others could see half done.
            let _ = std::fs::File::options().write(true).open(ready).and_then(|f| f.set_modified(SystemTime::now()));
            return Some(Shared::From(image));
        }
        // The process that writes it may still be at it.
        home::lock(&image.with_extension("lock"), false)?;
    }
    let claim = home::lock(&claim, false)?;
    let mut h = std::hash::DefaultHasher::new();
    (SystemTime::now(), std::process::id()).hash(&mut h);
    Some(Shared::Make(dir.join(format!("image-{key}-{:016x}", h.finish())), claim))
}

/// The key in the name of an image.
fn key_of(image: &Path) -> Option<&str> {
    image.file_name()?.to_str()?.strip_prefix("image-")?.split(['-', '.']).next()
}

/// After the object of a new image is complete. The image itself may still be on its way. Removes what is not
/// used: the sets that are too many, images that a newer one took the place of, and what builds left that
/// ended before they could publish.
pub fn publish(image: &Path) {
    let (Some(dir), Some(key), Some(name)) = (image.parent(), key_of(image), image.file_name()) else { return };
    let ready = dir.join(format!("{key}.ready"));
    // Others see all of it or nothing.
    let part = dir.join(format!("{key}.part"));
    if std::fs::write(&part, name.as_encoded_bytes()).and_then(|()| std::fs::rename(part, &ready)).is_err() {
        return;
    }
    let all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    let time = |p: &&PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut sets: Vec<&PathBuf> = all.iter().filter(|p| **p != ready && p.extension().is_some_and(|e| e == "ready")).collect();
    sets.sort_by_key(|p| std::cmp::Reverse(time(p)));
    sets.iter().skip(SETS - 1).for_each(|p| _ = std::fs::remove_file(p));
    for p in &all {
        let Some(of) = key_of(p) else { continue };
        let named = std::fs::read_to_string(dir.join(format!("{of}.ready"))).unwrap_or_default();
        // Nobody makes one with this key while its claim is free; this build holds its own.
        let is_left = p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with(&named) || named.is_empty());
        if is_left && (of == key || home::lock(&dir.join(format!("{of}.claim")), false).is_some()) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Removes a shared image that does not work. Whoever reads it now goes on with it.
pub fn forget(image: &Path) {
    let (Some(dir), Some(key), Some(name)) = (image.parent(), key_of(image), image.file_name().and_then(|n| n.to_str())) else { return };
    let ready = dir.join(format!("{key}.ready"));
    if std::fs::read_to_string(&ready).is_ok_and(|n| n == name) {
        let _ = std::fs::remove_file(ready);
    }
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(name)) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// For tests: whether a build ends only when the next one can go on from it.
pub fn waits() -> bool {
    std::env::var_os("FTLR_WAIT").is_some()
}

/// Whether there is enough space on the disk: so many GB.
pub fn has_room(dir: &Path, needed: u64) -> bool {
    // Tests are to do the same everywhere.
    waits() || room::free(dir) >> 30 >= needed
}

/// The programs that have an image, each with the time since it was made or used.
fn kept() -> Vec<(PathBuf, Duration)> {
    let list = std::fs::read_to_string(home::dir().join("kept")).unwrap_or_default();
    let age = |p: PathBuf| std::fs::metadata(p).ok()?.modified().ok().map(|t| t.elapsed().unwrap_or_default());
    let one = |l: &str| {
        let dir = PathBuf::from(l);
        let made = age(images(&dir).first()?.with_extension("list"))?;
        Some((dir.clone(), age(dir.join("used")).map_or(made, |u| u.min(made))))
    };
    list.lines().filter_map(one).collect()
}

/// The programs that are listed to have an image, whatever became of them.
pub(crate) fn listed() -> Vec<PathBuf> {
    std::fs::read_to_string(home::dir().join("kept")).unwrap_or_default().lines().map(PathBuf::from).collect()
}

/// Tells images apart: directories that took the image of another one have a link to it, which costs nothing.
fn file_of(dir: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(images(dir).first()?).ok()?;
    Some((m.dev(), m.ino()))
}

/// Whether a program may have an image, too.
fn has_place(dir: &Path) -> bool {
    let all = kept();
    let files: HashSet<_> = all.iter().map(|a| file_of(&a.0)).collect();
    files.len() < most() || all.iter().any(|(d, unused)| d == dir || *unused > UNUSED)
}

/// Notes that a program has an image, and removes those that were not used for the longest time.
pub(crate) fn only_some(dir: &Path) {
    let mut all = kept();
    all.retain(|a| a.0 != dir);
    all.sort_by_key(|a| a.1);
    let mut files: HashSet<_> = [file_of(dir)].into_iter().collect();
    all.retain(|(old, _)| {
        let file = file_of(old);
        let stays = files.contains(&file) || files.len() < most().max(1);
        if stays {
            files.insert(file);
        } else {
            remove_images(old, None);
        }
        stays
    });
    all.push((dir.into(), Duration::ZERO));
    let _ = std::fs::write(home::dir().join("kept"), all.iter().map(|a| format!("{}\n", a.0.display())).collect::<String>());
}
