//! Reads and parses files before they are asked for, on other threads. The roots of the crates are
//! known at the start. A thread goes on with the modules that have no condition; the session asks for
//! the others when it goes through the tree.
//!
//! A thread has names of its own. The session takes them over in the order in which they were met, so
//! it numbers them as if it had read the file itself.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use ftl_syntax::lex::{DOC, IDENT, LIFETIME, kw};
use ftl_syntax::{As, Ast, Names, What, parse_file, parse_signatures};

/// How a file is to be parsed.
#[derive(Clone, Copy, PartialEq)]
pub struct How {
    /// The 2015 edition.
    pub old: bool,
    /// Only signatures, for files that are never looked into.
    pub signatures: bool,
}

/// A file that was read: its text, its tree at place 0, and the names of that.
pub struct File {
    pub text: String,
    pub ast: Ast,
    pub names: Own,
}

/// The names of one file without the keywords: all of their text, and where each ends.
pub struct Own(String, Vec<u32>);

enum State {
    Waiting(How),
    Running,
    Done(How, Box<File>),
    /// Taken, or not to be read.
    Gone,
}

#[derive(Default)]
struct Files {
    queue: VecDeque<PathBuf>,
    states: HashMap<PathBuf, State>,
    /// Taken files, which the threads free, so that they get their memory back.
    used: Vec<(String, Own)>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    files: Mutex<Files>,
    /// There is something in the queue, or the end.
    work: Condvar,
    done: Condvar,
    /// Whether all files of crates.io and git are parsed for their signatures.
    only_signatures: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Files> {
        self.files.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The threads that read ahead. They end when this is dropped.
pub struct Ahead {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

/// Whether the bodies of a file are never looked into, if the program only wants signatures.
pub fn is_fixed(path: &Path) -> bool {
    let path = path.to_string_lossy();
    ["/registry/src/", "/git/checkouts/"].iter().any(|d| path.contains(d))
}

pub fn read(path: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(path)?;
    // Also inside of literals.
    Ok(if text.contains("\r\n") { text.replace("\r\n", "\n") } else { text })
}

impl Ahead {
    /// Starts to read the roots of crates and whether each is of the 2015 edition. `None` if there is
    /// no other core to do it.
    pub fn start(roots: Vec<(PathBuf, bool)>, only_signatures: bool) -> Option<Ahead> {
        let given = std::env::var("FTL_THREADS").ok().and_then(|n| n.parse().ok());
        let cores = given.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
        let count = cores.saturating_sub(1).min(3);
        if count == 0 || roots.is_empty() {
            return None;
        }
        let shared = Arc::new(Shared { only_signatures, ..Shared::default() });
        {
            let mut files = shared.lock();
            for (root, old) in roots {
                let how = How { old, signatures: only_signatures && is_fixed(&root) };
                files.states.insert(root.clone(), State::Waiting(how));
                files.queue.push_back(root);
            }
        }
        let threads = (0..count)
            .filter_map(|_| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .stack_size(1 << 28)
                    .spawn(move || {
                        work(&shared);
                        // For what it freed to be used again, which an image would keep otherwise.
                        ftl_alloc::depart();
                    })
                    .ok()
            })
            .collect();
        Some(Ahead { shared, threads })
    }

    /// The file, if a thread has read it or is about to. Otherwise no thread will.
    pub fn take(&self, path: &Path, how: How) -> Option<File> {
        let mut files = self.shared.lock();
        while let Some(State::Running) = files.states.get(path) {
            files = self.shared.done.wait(files).unwrap_or_else(|e| e.into_inner());
        }
        match files.states.insert(path.into(), State::Gone) {
            Some(State::Done(as_, file)) if as_ == how => Some(*file),
            _ => None,
        }
    }

    pub fn give_back(&self, text: String, names: Own) {
        self.shared.lock().used.push((text, names));
    }

    /// Has files read before all others, as the session comes to them next.
    pub fn next(&self, found: Vec<PathBuf>, old: bool) {
        queue(&self.shared, found, old);
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.work.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Where the files of the modules `mod name;` of a file are, as far as the file alone tells: not
/// those with a condition or a `#[path]`, which the session asks for once it knows.
fn modules(path: &Path, ast: &Ast, names: &Names) -> Vec<PathBuf> {
    let Some(here) = path.parent() else { return vec![] };
    let own = path.file_name().is_some_and(|n| n == "lib.rs" || n == "main.rs" || n == "mod.rs");
    let dir = if own { here.to_path_buf() } else { path.with_extension("") };
    let t = &ast.tokens;
    let decides = |&x: &u32| {
        let at = ast.nodes[x as usize].tok as usize;
        t.kind[at] != DOC && t.kind[at + 1] == IDENT && ["cfg", "cfg_attr", "path"].contains(&names.get(t.data[at + 1]))
    };
    let mut depth = 0;
    let mut found = vec![];
    for e in &ast.events {
        match e.what {
            What::Open => depth += 1,
            What::Close => depth -= 1,
            What::File if depth == 0 && !ast.list(e.attrs).iter().any(decides) => {
                let name = names.get(t.data[ast.nodes[e.node as usize].tok as usize]).trim_start_matches("r#");
                let flat = dir.join(format!("{name}.rs"));
                found.push(if flat.exists() { flat } else { dir.join(name).join("mod.rs") });
            }
            _ => {}
        }
    }
    found
}

/// Puts files before all others, as the session comes to them next.
fn queue(shared: &Shared, found: Vec<PathBuf>, old: bool) {
    let mut files = shared.lock();
    for path in found.into_iter().rev() {
        if !files.states.contains_key(&path) {
            let how = How { old, signatures: shared.only_signatures && is_fixed(&path) };
            files.states.insert(path.clone(), State::Waiting(how));
            files.queue.push_front(path);
            shared.work.notify_one();
        }
    }
}

fn work(shared: &Shared) {
    loop {
        let (path, how) = {
            let mut files = shared.lock();
            let used = std::mem::take(&mut files.used);
            if !used.is_empty() {
                drop(files);
                drop(used);
                files = shared.lock();
            }
            loop {
                if files.stop {
                    return;
                }
                let Some(path) = files.queue.pop_front() else {
                    files = shared.work.wait(files).unwrap_or_else(|e| e.into_inner());
                    continue;
                };
                if let Some(&State::Waiting(how)) = files.states.get(&path) {
                    files.states.insert(path.clone(), State::Running);
                    break (path, how);
                }
            }
        };
        // The session reads a file that fails here, and says what is wrong with it.
        let file = std::panic::catch_unwind(|| parse(&path, how)).ok().flatten();
        if let Some((_, ast, names)) = &file {
            queue(shared, modules(&path, ast, names), how.old);
        }
        let state = file.map_or(State::Gone, |(text, ast, names)| State::Done(how, Box::new(File { text, ast, names: own(&names) })));
        shared.lock().states.insert(path, state);
        shared.done.notify_all();
    }
}

fn own(names: &Names) -> Own {
    let mut own = Own(String::new(), vec![]);
    for k in kw::ALL.len() as u32..names.len() as u32 {
        own.0.push_str(names.get(k));
        own.1.push(own.0.len() as u32);
    }
    own
}

fn parse(path: &Path, how: How) -> Option<(String, Ast, Names)> {
    let text = read(path).ok()?;
    let mut names = Names::default();
    let parse = if how.signatures { parse_signatures } else { parse_file };
    let mut ast = parse(&text, 0, As::Items, how.old, &mut names).ok()?;
    ast.shrink();
    Some((text, ast, names))
}

/// Moves a tree that was parsed on its own to where its text is, and gives its names the numbers of
/// the session.
pub fn adopt(ast: &mut Ast, own: &Own, base: u32, names: &mut Names) {
    let first = kw::ALL.len() as u32;
    let mut from = 0;
    let numbers: Vec<u32> = own.1.iter().map(|&to| names.intern(&own.0.as_bytes()[std::mem::replace(&mut from, to as usize)..to as usize])).collect();
    let t = &mut ast.tokens;
    for (kind, data) in t.kind.iter().zip(&mut t.data) {
        if matches!(*kind, IDENT | LIFETIME) && *data >= first {
            *data = numbers[(*data - first) as usize];
        }
    }
    t.start.iter_mut().for_each(|s| *s += base);
}
