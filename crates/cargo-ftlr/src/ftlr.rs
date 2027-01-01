//! Compiles one program with all that it uses.
//!
//!     ftlr LIBRARY-RECORDS PROGRAM.rs OUTPUT.o
//!     ftlr LIBRARY-RECORDS BUILD-RECORDS CRATE OUTPUT.o
//!
//! The first run makes an image of the compiler's memory with the standard library in it, which
//! later runs start from. It is made again when the compiler or the records change. `FTL_IMAGE`
//! is where it is (`image` among the records of the library if not set), or `0` for none. Programs with
//! overflow checks have another one, with `-checked` after its name; `FTL_CHECKED=1` is for PROGRAM.rs.
//!
//! `FTL_KEEP` is where the build writes an image of its own memory, for later ones to go on from: a copy of the
//! process does that while the rest of the build goes on. It holds `FTL_KEEP` with `.lock` after it for as long.
//!
//! `FTL_KEPT` is such an image. The crates in `FTL_CHANGED` (their hashes, with commas between them) are
//! loaded again, and those that it does not have. As they were they stay in that memory, too, but no other
//! crate sees them. Whoever sets this knows that nothing else changed.
//!
//! `FTL_PATCH` is a list of the files that changed since that image was made, with the hashes of their
//! crates. If nothing but bodies of functions differs in them, nothing is loaded again, and only what
//! depends on those bodies is made. Otherwise it ends with `CANNOT_PATCH`, to be run without this.
//!
//! It stops with an error when it needs more than `FTL_MEMORY` GB, or, without that, when the system
//! has nearly no memory left.
//!
//! With `FTL_SHARED=1`, CRATE is a library for other languages, which has no `main`, and the names
//! that they can use are printed.
//!
//! With `FTL_LIGHT=1`, what is new is only optimized where that pays for itself at once.
//!
//! With `FTL_CHECK=1`, CRATE may be a library: all of its functions are compiled that can be, and what
//! is wrong with the others is told.

mod checking;
// `cargo-ftlr` writes what this only reads.
#[allow(dead_code)]
mod moved;
mod room;
mod share;

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ftl_alloc::image;
use ftl_expand::Session;
use ftl_expand::recorded::{Library, is_checked};
use ftl_lower::Low;
use ftl_resolve::{Resolver, To, VALUE};
use ftl_syntax::Kind;
use ftl_types::items::Cx;

#[global_allocator]
static ALLOC: ftl_alloc::Alloc = ftl_alloc::Alloc;

/// Uses what most programs use, so that it is ready in the image.
const COMMON: &str = include_str!("common.rs");

fn main() {
    if let Ok(t) = std::env::var("FTL_TARGET") {
        ftl_ir::Target::of_triple(&t).expect("cargo-ftlr gives one that it knows").choose();
    }
    ftl_alloc::limit(std::env::var("FTL_MEMORY").ok().and_then(|n| n.parse::<usize>().ok()).map(|gb| gb << 30));
    ftl_lower::answer_questions();
    // As deep as the parser lets syntax nest; only what is used of it takes memory.
    std::thread::Builder::new().stack_size(1 << 32).spawn(run).unwrap().join().unwrap();
}

/// The compiler after the standard library.
struct State {
    session: *mut Session,
    library: Library,
    /// `None` only while the session changes.
    low: Option<Low<'static>>,
}

/// How it ends when a change is not one for `FTL_PATCH`.
const CANNOT_PATCH: i32 = 75;

fn cannot_patch(why: &str) -> ! {
    if std::env::var_os("FTLR_WAIT").or_else(|| std::env::var_os("FTLR_WHY")).is_some() {
        eprintln!("ftlr: not only bodies: {why}");
    }
    std::process::exit(CANNOT_PATCH)
}

/// What a patch leaves to be done.
struct Redone {
    /// The functions to type again, and those of them that have another signature.
    again: std::collections::HashSet<u32>,
    signed: std::collections::HashSet<u32>,
    /// The structs with other fields.
    reshaped: std::collections::HashSet<u32>,
    /// The constants with another value.
    valued: std::collections::HashSet<u32>,
    /// Whether an impl of a trait came.
    implemented: bool,
    /// What is new or has another signature.
    new_items: Vec<u32>,
    /// The crates in which an item came, went, or has another signature.
    touched: Vec<usize>,
    /// The trees that have more nodes now, with how many they had.
    grown: Vec<(u32, usize)>,
    moved: Vec<ftl_expand::patch::Moved>,
    /// How many functions and items that are in all.
    count: usize,
}

/// Whether somebody works on a crate, so that it may change between builds.
fn is_changeable(path: &str, records: &Path) -> bool {
    !["/registry/src/", "/git/checkouts/", "/rust-src/", "/rustlib/src/"].iter().any(|d| path.contains(d)) && !Path::new(path).starts_with(records)
}

/// What `#[global_allocator]` stands for.
const ALLOCATOR: &str = "\
use std::alloc::{GlobalAlloc, Layout};
#[no_mangle]
unsafe fn __rg_alloc(size: usize, align: usize) -> *mut u8 {
    unsafe { GlobalAlloc::alloc(&tested::OWNER, Layout::from_size_align_unchecked(size, align)) }
}
#[no_mangle]
unsafe fn __rg_dealloc(p: *mut u8, size: usize, align: usize) {
    unsafe { GlobalAlloc::dealloc(&tested::OWNER, p, Layout::from_size_align_unchecked(size, align)) }
}
#[no_mangle]
unsafe fn __rg_realloc(p: *mut u8, size: usize, align: usize, new: usize) -> *mut u8 {
    unsafe { GlobalAlloc::realloc(&tested::OWNER, p, Layout::from_size_align_unchecked(size, align), new) }
}
#[no_mangle]
unsafe fn __rg_alloc_zeroed(size: usize, align: usize) -> *mut u8 {
    unsafe { GlobalAlloc::alloc_zeroed(&tested::OWNER, Layout::from_size_align_unchecked(size, align)) }
}
";

impl State {
    fn new(records: &Path, checked: bool) -> State {
        let mut session = Session::default();
        let library = Library::load(&mut session, records, checked);
        State { session: Box::into_raw(Box::new(session)), library, low: None }
    }
    /// Loads more crates.
    fn load(&mut self, f: impl FnOnce(&mut Library, &mut Session)) {
        if let Some(l) = &mut self.low {
            l.c.r.s = Box::leak(Box::default());
        }
        // SAFETY: made by `Box::into_raw`. Only the resolver keeps a reference, and it has another
        // session now.
        f(&mut self.library, unsafe { &mut *self.session });
    }
    /// Takes in the crates that were loaded.
    fn resolve(&mut self) -> &mut Low<'static> {
        // SAFETY: as above; the next change is in `load`, after this reference is gone.
        let s: &'static Session = unsafe { &*self.session };
        let old = self.low.take();
        let mut r = match &old {
            Some(_) => None,
            None => Some(Resolver::new(s)),
        };
        let low = match old {
            Some(mut l) => {
                let from = l.c.r.roots.len();
                l.c.r.s = s;
                l.c.r.extend();
                (from..s.crates.len()).for_each(|k| l.c.r.resolve_crate(k));
                l.c.extend();
                l.extend();
                l
            }
            None => {
                let mut r = r.take().unwrap();
                (0..s.crates.len()).for_each(|k| r.resolve_crate(k));
                Low::new(Cx::new(r))
            }
        };
        self.low.insert(low)
    }
    fn main_of(&mut self, krate: u32) -> Option<u32> {
        let r = &mut self.low.as_mut()?.c.r;
        // Also of `use app::run as main;`.
        let scope = r.defs[r.roots[krate as usize] as usize].scope;
        match r.member(scope, r.s.names.find(b"main")?, VALUE, 0).to() {
            To::Def(d) if r.defs[d as usize].kind == Kind::Fn => Some(d),
            _ => None,
        }
    }
}

/// A name that may be a keyword, as code can write it.
fn raw(name: &str) -> String {
    if name.starts_with("r#") { name.into() } else { format!("r#{name}") }
}

impl State {
    /// Takes the new bodies of functions from the files in `list` into the image, and notes what has to be
    /// made again for that.
    /// With `is_check` the image has no types of bodies.
    fn patch(&mut self, list: &str, hashes: &std::collections::HashMap<String, usize>, is_check: bool) -> Result<Redone, String> {
        let mut files = vec![];
        for (hash, path) in list.lines().filter_map(|l| l.split_once(' ')) {
            files.push((*hashes.get(hash).ok_or("a crate is new")?, PathBuf::from(path)));
        }
        let low = self.low.as_mut().ok_or("there is no image")?;
        if is_check {
            // What `impl Trait` in the results stands for, to compare with what it does after the change.
            let trees: std::collections::HashSet<u32> = files.iter().flat_map(|(k, p)| low.c.r.s.trees_of(*k, p)).collect();
            let hiding: Vec<u32> = (0..low.c.r.defs.len() as u32)
                .filter(|&d| {
                    let def = low.c.r.defs[d as usize];
                    def.kind == Kind::Fn && trees.contains(&def.ast) && low.c.r.s.hides_a_type(def.ast, def.node)
                })
                .collect();
            hiding.into_iter().for_each(|d| _ = low.c.tree(d));
        }
        let r = &low.c.r;
        let changed: std::collections::HashSet<usize> = files.iter().map(|f| f.0).collect();
        // By node, the modules around each function, and around what items may be added to.
        let (mut modules, mut containers) = (std::collections::HashMap::new(), std::collections::HashMap::new());
        for (d, def) in r.defs.iter().enumerate() {
            if !matches!(def.kind, Kind::Fn | Kind::Mod | Kind::Impl | Kind::File) || !changed.contains(&(def.krate as usize)) {
                continue;
            }
            let (mut around, mut at) = (vec![], if def.kind == Kind::Mod { d as u32 } else { def.parent });
            while at != 0 && r.defs[at as usize].kind != Kind::File {
                if r.defs[at as usize].kind == Kind::Mod {
                    around.push(r.defs[at as usize].name);
                }
                at = r.defs[at as usize].parent;
            }
            around.reverse();
            // The file of a crate or module has a node of its own.
            let file = match def.kind {
                Kind::File => Some(def.ast),
                Kind::Mod => r.s.inside.get(&(def.ast, def.node)).copied(),
                _ => None,
            };
            if let Some(a) = file {
                let mut x = r.s.asts[a as usize].root;
                while r.s.asts[a as usize].nodes[x as usize].kind == Kind::With {
                    x = r.s.asts[a as usize].nodes[x as usize].b;
                }
                containers.insert((a, x), d as u32);
                modules.insert((a, x), around.clone());
            }
            if def.kind != Kind::File {
                containers.insert((def.ast, def.node), d as u32);
                modules.insert((def.ast, def.node), around);
            }
        }
        let mut patched = None;
        self.load(|_, s| patched = Some(s.patch(&files, &|a, x| modules.get(&(a, x)).cloned())));
        let patched = patched.expect("it was called")?;
        // As `resolve`, with the new bodies in between.
        // SAFETY: as there.
        let s: &'static Session = unsafe { &*self.session };
        let low = self.low.as_mut().expect("there is an image");
        low.c.r.s = s;
        low.c.r.extend();
        patched.grown.iter().for_each(|&(a, old)| low.c.r.grown(a, old));
        let fns = |r: &Resolver, all: &[(u32, u32)]| -> std::collections::HashSet<u32> {
            if all.is_empty() {
                return Default::default();
            }
            let at: std::collections::HashSet<(u32, u32)> = all.iter().copied().collect();
            let trees: std::collections::BTreeSet<u32> = all.iter().map(|a| a.0).collect();
            // Most definitions are in other trees, which is quicker to see than to look up.
            let is = |d: &u32| {
                let def = &r.defs[*d as usize];
                def.kind == Kind::Fn && trees.contains(&def.ast) && at.contains(&(def.ast, def.node))
            };
            (0..r.defs.len() as u32).filter(is).collect()
        };
        let signed = fns(&low.c.r, &patched.signed);
        let valued: std::collections::HashSet<u32> = match &patched.valued[..] {
            [] => Default::default(),
            all => (0..low.c.r.defs.len() as u32)
                .filter(|&d| low.c.r.defs[d as usize].kind == Kind::Const && all.contains(&(low.c.r.defs[d as usize].ast, low.c.r.defs[d as usize].node)))
                .collect(),
        };
        if valued.len() != patched.valued.len() {
            return Err("a constant that is not one definition changed".into());
        }
        let callers = fns(&low.c.r, &patched.callers);
        let retyped = fns(&low.c.r, &patched.retyped);
        let structs: Vec<(u32, u32)> = patched
            .reshaped
            .iter()
            .filter_map(|r| {
                let is = |d: &u32| {
                    let def = low.c.r.defs[*d as usize];
                    matches!(def.kind, Kind::Struct | Kind::Enum) && (def.ast, def.node) == (r.tree, r.node)
                };
                (0..low.c.r.defs.len() as u32).find(is).map(|d| (d, r.old))
            })
            .collect();
        if structs.len() != patched.reshaped.len() {
            return Err("a struct that is not one definition changed".into());
        }
        let reshaped: std::collections::HashSet<u32> = structs.iter().map(|s| s.0).collect();
        let mut again: std::collections::HashSet<u32> = fns(&low.c.r, &patched.bodies);
        // What has other tokens is resolved again. The rest means what it did, and may have items of its
        // own, which would come twice.
        let anew: Vec<u32> = again.iter().chain(&signed).copied().collect();
        again.extend(signed.iter().chain(&callers).chain(&retyped).copied());
        let module = |at: &(u32, u32)| containers.get(at).copied().ok_or("an item came or went where none can");
        // What a `use` brought before it went, and what a new one brings.
        let new: std::collections::HashSet<(u32, u32)> = patched.added.iter().map(|a| a.0).collect();
        let mut added = vec![];
        for &((a, x), around) in &patched.added {
            added.push(low.c.r.add_item(a, x, module(&around)?)?);
        }
        for &(around, name) in &patched.uses {
            low.c.r.used(module(&around)?, name)?;
        }
        anew.iter().chain(&valued).for_each(|&d| low.c.r.walk_again(d));
        let mut came = vec![];
        for &d in &reshaped {
            if low.c.r.defs[d as usize].kind == Kind::Struct {
                low.c.r.walk_again(d);
                continue;
            }
            let had: Vec<u32> = low.c.items(d).collect();
            let (all, new) = low.c.r.new_variants(d, &had)?;
            low.c.other_variants.insert(d, all);
            came.extend(new);
        }
        low.c.extend();
        // The names that an impl of a trait which came gives a meaning, and the crates that see it.
        let mut newly: Vec<(std::collections::HashSet<u32>, Vec<usize>)> = vec![];
        for &d in added.iter().filter(|&&d| d != 0) {
            let def = low.c.r.defs[d as usize];
            if def.kind == Kind::Impl && low.c.r.ast(def.ast).list(low.c.r.ast(def.ast).nodes[def.node as usize].a)[1] != 0 {
                low.c.forget_selections();
                let names = low.c.added_impl(d)?.into_iter().collect();
                let seen = (0..s.crates.len()).filter(|&k| low.c.reaches(k, def.krate as usize)).collect();
                newly.push((names, seen));
            } else if def.kind == Kind::Impl {
                low.c.check_impl(d)?;
            } else if low.c.r.defs[low.c.r.defs[d as usize].parent as usize].kind == Kind::Impl {
                low.c.add_member(d)?;
            }
        }
        // The methods of a new impl have no types yet, as new functions.
        let mut members: Vec<u32> = added.iter().filter(|&&d| d != 0 && low.c.r.defs[d as usize].kind == Kind::Impl).flat_map(|&d| low.c.items(d)).collect();
        members.retain(|&d| matches!(low.c.r.defs[d as usize].kind, Kind::Fn | Kind::Const));
        for (names, seen) in &newly {
            let mut found = s.writing(names, &patched.skip, seen);
            // A `const fn` calls no method of a trait, and constants from it stay.
            found.retain(|&(a, node)| !s.is_const_fn(a, node));
            // So many are as quick to make with the whole crates.
            if found.len() > 4000 {
                return Err("an impl came whose methods are called all over".into());
            }
            for &(a, node) in &found {
                s.only_its_code_as_called(a, node, true)?;
            }
            again.extend(fns(&low.c.r, &found));
        }
        low.c.forget_values(valued.iter().copied());
        low.c.forget_signatures(signed.iter().copied());
        low.extend();
        let parts: Vec<u32> = reshaped.iter().flat_map(|&d| std::iter::once(d).chain(low.c.items(d))).collect();
        parts.iter().for_each(|&d| low.c.forget_fields(d));
        for &(d, was) in &structs {
            low.check_reshape(d, was)?;
        }
        if is_check {
            let hidden = low.before_retype(&again);
            again.iter().for_each(|d| _ = low.c.trees.remove(d));
            low.retype(hidden)?;
        }
        // Those of an impl are checked with it.
        again.extend(members.iter().copied());
        let new_items = signed.iter().chain(&added).chain(&valued).chain(&reshaped).chain(&came).copied().filter(|&d| d != 0).collect();
        Ok(Redone {
            count: again.len() + new.len(),
            implemented: !newly.is_empty(),
            again,
            signed,
            reshaped,
            valued,
            new_items,
            touched: patched.touched,
            grown: patched.grown,
            moved: patched.moved,
        })
    }
    /// Loads a program that uses the crate which was wanted, and gives its `main`.
    fn more(&mut self, f: impl FnOnce(&mut Library, &mut Session) -> Option<usize>) -> Option<u32> {
        let mut number = None;
        let known = self.low.as_ref().map_or((0, 0), |l| (l.c.r.errors.len(), l.c.r.s.errors.len()));
        self.load(|l, s| number = f(l, s));
        let r = &self.resolve().c.r;
        for e in r.s.errors[known.1..].iter().chain(&r.errors[known.0..]) {
            eprintln!("error: {e:?}");
        }
        number.and_then(|n| self.main_of(n as u32))
    }
    /// The function that a program starts with. For tests that is one which runs them.
    fn entry(&mut self, krate: usize, output: &Path) -> Option<u32> {
        // SAFETY: nothing changes the session now.
        if !unsafe { &*self.session }.crates[krate].unit.test {
            return self.main_of(krate as u32);
        }
        let source = output.with_extension("harness.rs");
        std::fs::write(&source, self.harness(krate as u32)).unwrap();
        self.more(|l, s| l.harness(s, krate, &source))
    }
    /// The same for a crate with macros: another program asks this one to run them, which it declares in a file.
    fn server(&mut self, krate: usize, output: &Path) -> Option<u32> {
        let (mut declared, mut table) = (String::new(), String::new());
        // SAFETY: as above.
        for (k, m) in unsafe { &*self.session }.procedural_functions(krate).into_iter().enumerate() {
            let (sort, name, function) = (m.sort, m.name, m.function);
            let helpers: String = m.helpers.iter().map(|h| format!(", {h}")).collect();
            declared += &format!("#[ftl_proc({sort}, {k}{helpers})]\n#[macro_export]\nmacro_rules! {name} {{ () => {{}} }}\n");
            let of = sort[..1].to_uppercase() + &sort[1..];
            table += &format!("        ({name:?}, proc_macro::Macro::{of}(tested::{})),\n", raw(&function));
        }
        std::fs::write(output.with_extension("declared.rs"), declared).unwrap();
        let source = output.with_extension("harness.rs");
        std::fs::write(&source, format!("fn main() {{\n    proc_macro::serve(&[\n{table}    ]);\n}}\n")).unwrap();
        self.more(|l, s| l.server(s, krate, &source))
    }
    /// The crate and the path of the `#[global_allocator]` of a program.
    fn allocator(&self, krate: usize) -> Option<(usize, String)> {
        let low = self.low.as_ref()?;
        let r = &low.c.r;
        // The crates of the library come first.
        let first = r.s.crates.iter().position(|c| c.unit.name == "std").map_or(0, |k| k + 1);
        let from = *r.roots.get(first)?;
        let d = (from..r.defs.len() as u32).find(|&d| {
            let def = r.defs[d as usize];
            def.kind == Kind::Static && def.attrs != 0 && low.attribute(d, "global_allocator").is_some() && low.c.reaches(krate, def.krate as usize)
        })?;
        let (mut path, mut at) = (vec![], d);
        while r.defs[at as usize].kind != Kind::File {
            path.push(raw(r.s.names.get(r.defs[at as usize].name)));
            at = r.defs[at as usize].parent;
        }
        path.reverse();
        Some((r.defs[d as usize].krate as usize, path.join("::")))
    }
    /// The source of a program that runs the tests of a crate. No name in it is private to the resolver.
    fn harness(&self, krate: u32) -> String {
        let low = self.low.as_ref().unwrap();
        let r = &low.c.r;
        let mut all = vec![];
        for d in r.roots[krate as usize]..r.defs.len() as u32 {
            let def = r.defs[d as usize];
            if def.krate != krate || def.kind != Kind::Fn || !r.s.tests.contains(&(def.ast, def.node)) {
                continue;
            }
            // Those inside of functions cannot be named.
            let (mut path, mut at) = (vec![], d);
            while r.defs[at as usize].kind != Kind::File {
                if at != d && r.defs[at as usize].kind != Kind::Mod {
                    path.clear();
                    break;
                }
                path.push(r.s.names.get(r.defs[at as usize].name));
                at = r.defs[at as usize].parent;
            }
            if path.is_empty() {
                continue;
            }
            path.reverse();
            all.push((path, d));
        }
        all.sort();
        let abort = if r.s.crates[krate as usize].unit.cfg.contains(&("panic".into(), Some("abort".into()))) { "_abort" } else { "" };
        let mut s = format!(
            "extern crate test;\n// Without a test, nothing else would name the crate, and its impls would not be there.\nextern crate tested as _;\nfn main() -> std::process::ExitCode {{\n    test::test_main_env_args{abort}(&[\n"
        );
        for (path, d) in all {
            let call = path.iter().map(|n| raw(n)).collect::<Vec<_>>().join("::");
            let at = r.s.locate(r.ast(r.defs[d as usize].ast).tokens.start[r.ast(r.defs[d as usize].ast).nodes[r.defs[d as usize].node as usize].tok as usize]);
            let (file, line) = at.rsplit_once(':').unwrap_or((&at, "0"));
            let ignore = low.attribute(d, "ignore");
            let message = ignore.as_ref().filter(|m| !m.is_empty()).map_or("None".into(), |m| format!("Some({m:?})"));
            let panics = match low.attribute_text(d, "should_panic") {
                None => "No".into(),
                Some(t) => match t.split_once('=') {
                    Some((_, m)) => {
                        let text = ftl_types::format::unescape(m.trim().trim_end_matches([')', ' ', ',', '\n']));
                        format!("YesWithMessage({:?})", String::from_utf8_lossy(&text))
                    }
                    None => "Yes".into(),
                },
            };
            let run = if low.attribute(d, "bench").is_some() {
                format!("test::StaticBenchFn(|b| test::assert_test_result(tested::{call}(b)))")
            } else {
                format!("test::StaticTestFn(|| test::assert_test_result(tested::{call}()))")
            };
            s += &format!(
                "        &test::TestDescAndFn {{ desc: test::TestDesc {{ name: test::StaticTestName({:?}), ignore: {}, ignore_message: {message}, source_file: {file:?}, start_line: {line}, start_col: 0, end_line: {line}, end_col: 0, should_panic: test::ShouldPanic::{panics}, compile_fail: false, no_run: false, test_type: test::TestType::UnitTest }}, testfn: {run} }},\n",
                path.join("::"),
                ignore.is_some()
            );
        }
        s + "    ])\n}\n"
    }
}

/// Tells apart what an image can be of.
fn id(records: &Path, more: u64) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    more.hash(&mut h);
    let mut add = |p: &Path| {
        if let Ok(m) = std::fs::metadata(p) {
            (p, m.len(), m.modified().ok()).hash(&mut h);
        }
    };
    add(&std::env::current_exe().unwrap_or_default());
    let mut all: Vec<PathBuf> = std::fs::read_dir(records).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.retain(|p| p.extension().is_some_and(|e| e == "args" || e == "env"));
    all.sort();
    all.iter().for_each(|p| add(p));
    h.finish()
}

/// The library image for programs with overflow checks is another one.
fn image_for(common: &Path, checked: bool) -> PathBuf {
    if checked { PathBuf::from(format!("{}-checked", common.display())) } else { common.into() }
}

fn make_image(records: &Path, file: &Path, checked: bool) {
    let source = file.with_extension("common.rs");
    std::fs::write(&source, COMMON).unwrap();
    // SAFETY: what this thread has from before lives until the process ends.
    if !unsafe { image::begin() } {
        return eprintln!("the memory for the library image is taken");
    }
    let mut state = Box::new(State::new(records, checked));
    let mut krate = 0;
    state.load(|l, s| krate = l.file(s, "ftl_common", &source));
    state.resolve();
    let main = state.main_of(krate as u32).unwrap();
    let low = state.low.as_mut().unwrap();
    // The types in all bodies of the library, as rustc has them in its metadata.
    for d in 1..low.c.r.defs.len() as u32 {
        if low.has_body(d) {
            low.c.tree(d);
        }
    }
    low.program(Some(main));
    low.prepare();
    low.problems.clear();
    low.reserve(8, 1);
    state.load(|_, s| s.reserve(1));
    state.resolve();
    if let Err(e) = image::save(file, id(records, checked as u64), Box::into_raw(state) as *mut u8) {
        eprintln!("the library image cannot be written: {e}");
    }
}

unsafe extern "C" {
    fn fork() -> i32;
    fn setsid() -> i32;
    fn dup2(from: i32, to: i32) -> i32;
    fn nice(more: i32) -> i32;
    fn _exit(code: i32) -> !;
}

/// Where the image of this build goes, if it can have one: the file, and one that is locked while it is written.
fn place_to_keep() -> Option<(PathBuf, std::fs::File)> {
    let file = PathBuf::from(std::env::var_os("FTL_KEEP")?);
    let lock = std::fs::File::create(file.with_extension("lock")).ok()?;
    lock.try_lock().ok()?;
    Some((file, lock))
}

/// Whether there is memory for all of a program at once: if not, how much it takes and how much there is,
/// as given with `FTL_MEMORY` or else by the system. Without that, what is not needed any more is given back
/// on the way, and nothing is left to be kept.
fn may_stay() -> Result<(), (usize, usize)> {
    /// How much is needed for each byte so far, in halves.
    const MORE: usize = 3;
    let (now, given) = (ftl_alloc::resident(), std::env::var("FTL_MEMORY").ok().and_then(|n| n.parse::<usize>().ok()));
    let (need, have) = match given {
        Some(gb) => (now / 2 * MORE, gb << 30),
        None => (now / 2 * (MORE - 2) + (1 << 30), ftl_alloc::available().unwrap_or(usize::MAX)),
    };
    if need < have { Ok(()) } else { Err((need, have)) }
}

/// Whether this build can leave its image; if not, `cargo-ftlr` is told why. `old` is what it goes on from,
/// or empty: the new one has what that has, and what is in memory now.
fn can_keep(image: &Path, old: &Path) -> bool {
    if let Err((need, have)) = may_stay() {
        println!("nomemory {need} {have}");
        return false;
    }
    let dir = image.parent().unwrap_or(Path::new("."));
    let (need, free) = (room::needed(room::used(old) + ftl_alloc::resident() as u64), room::free(dir));
    // Tests are to do the same everywhere.
    if free >= need || std::env::var_os("FTLR_WAIT").is_some() {
        return true;
    }
    println!("noroom {need} {free} {}", dir.display());
    false
}

/// In the process that wrote an image, or could not: notes why for the next build to tell, and ends.
fn wrote(image: &Path, done: std::io::Result<()>) -> ! {
    let code = match done {
        Ok(()) => 0,
        Err(e) => {
            // With a full disk this may be an empty file, which says enough.
            let _ = std::fs::write(image.with_file_name("not-written"), e.to_string());
            1
        }
    };
    // SAFETY: ends this process without anything that the other one still has to do.
    unsafe { _exit(code) }
}

/// A file that belongs to an image, or to the object of a program.
fn beside(p: &Path, ending: &str) -> PathBuf {
    let mut name = p.as_os_str().to_owned();
    name.push(ending);
    name.into()
}
/// The objects that an image refers to, which are linked with whatever is built from it.
fn objects(image: &Path, many: usize) -> Vec<PathBuf> {
    let all = (0..many).flat_map(|k| [".o", ".asm.o"].map(|e| beside(image, &format!(".{k}{e}"))));
    all.enumerate().filter(|(k, p)| k % 2 == 0 || p.exists()).map(|(_, p)| p).collect()
}

/// What the process that writes an image has to know.
struct Stays {
    image: PathBuf,
    id: u64,
    aside: ftl_lower::Aside,
    /// The name of the object with what is new, and where that is in it.
    object: String,
    places: Vec<(u32, ftl_x64::Place)>,
}

/// For the half that writes an image: cargo waits until nobody has its pipes any more, and Ctrl-C is not meant
/// for this.
fn detach() {
    if let Ok(none) = std::fs::File::options().read(true).write(true).open("/dev/null") {
        // SAFETY: only change what this process has open, and its place among others.
        unsafe {
            (0..3).for_each(|k| _ = dup2(std::os::fd::AsRawFd::as_raw_fd(&none), k));
            setsid();
            nice(10);
        }
    }
}

/// Splits off a process that writes an image of all this to a file. Nobody waits for it.
fn keep(state: &mut Box<State>, stays: &mut Option<Stays>) {
    // SAFETY: this process has no other threads now, so that nothing is in the middle of something.
    if unsafe { fork() } != 0 {
        return;
    }
    detach();
    let low = state.low.as_mut().unwrap();
    let Stays { image, id, aside, object, places } = stays.take().unwrap();
    low.stay(aside, Some(object), &places);
    low.reserve(0, 4);
    state.load(|_, s| s.reserve(4));
    let low = state.low.as_mut().unwrap();
    // SAFETY: as in `resolve`.
    low.c.r.s = unsafe { &*state.session };
    // The memory that this has belongs to the image.
    wrote(&image, image::save(&image, id, &raw mut **state as *mut u8))
}

/// A line for each file and variable that may be different the next time, with the hash of the crate that uses it.
/// `in_bodies` tells apart what only the code of functions has: a build makes those again elsewhere.
fn what_was_read(library: &Library, s: &Session, in_bodies: bool) -> String {
    let crates: std::collections::HashMap<usize, &str> = library.hashes().map(|(h, k)| (k, h)).collect();
    let is_fixed = |p: &str| ["/registry/src/", "/git/checkouts/", "/rust-src/", "/rustlib/src/"].iter().any(|d| p.contains(d));
    let mut out = String::new();
    for (k, p) in s.read.borrow().iter() {
        // Without making a `String` of each, as there are thousands.
        let path = p.to_string_lossy();
        // Without the crates that others took the place of.
        if let Some(h) = crates.get(k)
            && !is_fixed(&path)
        {
            out += &format!("read {h} {path}\n");
        }
    }
    for (k, name) in s.asked.borrow().iter() {
        if let Some(h) = crates.get(k) {
            out += &format!("asked {h} {name}\n");
        }
    }
    let mut baked: Vec<(&str, usize, String)> = s.baked_values().into_iter().map(|(k, v)| ("baked", k, v)).collect();
    let word = if in_bodies { "inbody" } else { "baked" };
    baked.extend(s.baked_bodies().into_iter().map(|(k, _, v)| (word, k, v)));
    for (word, k, value) in baked {
        if let Some(h) = crates.get(&k).filter(|_| !value.contains('\n')) {
            out += &format!("{word} {h} {value}\n");
        }
    }
    out
}

/// Ends after telling what `ftl-check` finds in these crates.
fn lint(low: &mut Low, crates: &[u32]) -> ! {
    low.c.spans = true;
    let mut all = vec![];
    for &krate in crates {
        ftl_check::items(low, krate, &mut all);
        for d in low.c.r.roots[krate as usize]..low.c.r.defs.len() as u32 {
            if low.c.r.defs[d as usize].krate == krate && low.has_body(d) {
                ftl_check::body(low, d, &mut all);
            }
        }
    }
    let place = |(a, x): ftl_check::At| {
        let (file, line, column) = low.c.r.s.place_of(a, x);
        format!("{file}:{line}:{column}")
    };
    for p in &all {
        let code = if p.code.is_empty() { String::new() } else { format!("[{}]", p.code) };
        eprintln!("error{code}: {}\n --> {}", p.text, place(p.at));
        p.notes.iter().for_each(|(at, text)| eprintln!("  = {}: {text}", place(*at)));
    }
    std::process::exit(if all.is_empty() { 0 } else { 1 })
}

/// The rest of a run of `cargo ftlr check`, see `checking`.
fn check_all(mut state: Box<State>, run: checking::Run, from: Option<(PathBuf, u64)>, may_keep: bool, times: [f64; 3], start: Instant) -> ! {
    let r = &state.low.as_ref().expect("it is resolved").c.r;
    let mut place = None;
    let (mut out, problems) = if r.s.errors.is_empty() {
        let unknown: Vec<String> = r.errors.iter().map(|e| e.to_string()).collect();
        // Before the bodies are typed: that way it has only what was loaded.
        if may_keep
            && unknown.is_empty()
            && let Some((old, id)) = &from
            && let Some((file, lock)) = place_to_keep().filter(|(file, _)| can_keep(file, old))
        {
            save_aside(&mut state, &file, *id);
            drop(lock);
            place = Some(file);
        }
        let (found, problems) = checking::run(&mut state, run);
        // Names that a build would refuse are never passed over, even if no check knows what rustc says.
        let missed = if unknown.is_empty() || found.starts_with("problem") { String::new() } else { checking::told_early(&unknown) };
        (missed + &found, problems)
    } else {
        // Where code is missing, much else would only follow from that.
        (checking::told_early(&r.s.errors.iter().map(|e| e.to_string()).collect::<Vec<_>>()), String::new())
    };
    if std::env::var_os("FTL_PROGRESS").is_some() {
        let low = state.low.as_ref().expect("it is resolved");
        let mut all = low.weights();
        all.sort_by_key(|x| std::cmp::Reverse(x.1));
        all.iter().filter(|x| x.1 >> 20 > 0).for_each(|(what, n)| eprintln!("{:6} MB {what}", n >> 20));
        eprintln!("{:6} MB in all of {}", all.iter().map(|x| x.1).sum::<usize>() >> 20, ftl_alloc::resident() >> 20);
    }
    // SAFETY: nothing changes the session now.
    out += &what_was_read(&state.library, unsafe { &*state.session }, false);
    if let Some(file) = &place {
        match std::fs::write(file.with_extension("problems"), problems) {
            Ok(()) => out += "keeps\n",
            Err(e) => eprintln!("error: {}: {e}", file.display()),
        }
    }
    let [mapped, loaded, resolved] = times;
    let end = start.elapsed().as_secs_f64() * 1e3;
    out += &format!("library {mapped:.0} ms, loading {:.0} ms, resolving {:.0} ms, checking {:.0} ms\n", loaded - mapped, resolved - loaded, end - resolved);
    print!("{out}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if !may_keep {
        told_all();
    }
    if let Some((p, id)) = from
        && let Err(e) = image::learn(&p, id)
    {
        eprintln!("what the image needs cannot be noted: {e}");
    }
    // Without giving back the memory piece by piece.
    std::process::exit(0)
}

/// Splits off a process that writes an image of what was loaded to a file. Nobody waits for it.
fn save_aside(state: &mut Box<State>, file: &Path, id: u64) {
    // SAFETY: this process has no other threads now, so that nothing is in the middle of something.
    if unsafe { fork() } != 0 {
        return;
    }
    detach();
    state.low.as_mut().expect("it is resolved").reserve(0, 4);
    state.load(|_, s| s.reserve(4));
    let low = state.low.as_mut().expect("it is resolved");
    // SAFETY: as in `resolve`.
    low.c.r.s = unsafe { &*state.session };
    low.c.spans = true;
    // The memory that this has belongs to the image.
    wrote(file, image::save(file, id, &raw mut **state as *mut u8))
}

/// Ends with the errors in a crate, or the first of them if there are many.
fn give_up(name: &str, errors: &[String]) -> ! {
    const SHOWN: usize = 20;
    for e in errors.iter().take(SHOWN) {
        eprintln!("error: {e}");
    }
    if errors.len() > SHOWN {
        eprintln!("error: .. and {} more", errors.len() - SHOWN);
    }
    eprintln!("note: if `cargo check` finds nothing wrong with `{name}`, this is a mistake in ftlr");
    std::process::exit(1)
}

/// Writes the object with the imports of the functions that the module refers to, if it has any.
fn imports(m: &ftl_ir::Module, crates: &[ftl_expand::Crate], to: &Path) -> Result<Option<PathBuf>, String> {
    let wanted: std::collections::HashSet<&str> = m.syms.iter().map(|s| &*s.name).collect();
    let mut libraries = std::collections::BTreeMap::<&str, std::collections::BTreeSet<&str>>::new();
    for (dll, given) in crates.iter().flat_map(|c| &c.raw_imports) {
        let used: Vec<&str> = given.iter().map(String::as_str).filter(|n| wanted.contains(n)).collect();
        if !used.is_empty() {
            libraries.entry(dll).or_default().extend(used);
        }
    }
    if libraries.is_empty() {
        return Ok(None);
    }
    let libraries: Vec<(String, Vec<String>)> = libraries.into_iter().map(|(d, f)| (d.into(), f.into_iter().map(Into::into).collect())).collect();
    std::fs::write(to, ftl_x64::import_object(&libraries)?).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(Some(to.into()))
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let records = Path::new(&args[0]);
    if args[1] == "--image" {
        return make_image(records, Path::new(&args[2]), args.len() > 3);
    }
    // Not for the library image, which is for all programs.
    if std::env::var_os("FTL_LIGHT").is_some_and(|v| v != "0") {
        ftl_opt::lighten();
    }
    // For `cargo-ftlr`: what is not right is an error, told where people see it.
    let strict = std::env::var_os("FTL_STRICT").is_some();
    let start = Instant::now();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let given = std::env::var("FTL_IMAGE").unwrap_or_default();
    let file = args[1].ends_with(".rs");
    let all = std::env::var_os("FTL_CHECKALL").is_some();
    let checked = if file || all { std::env::var_os("FTL_CHECKED").is_some() } else { is_checked(Path::new(&args[1]), &args[2]) };
    let common = image_for(&if given.is_empty() { records.join("image") } else { PathBuf::from(&given) }, checked);
    let id = id(records, checked as u64);
    let mut state = None;
    // SAFETY: `id` is that of this executable, whose images have a `State`.
    let load = |p: &Path, id: u64| unsafe { image::load(p, id, Some(&common)).map(|p| Box::from_raw(p as *mut State)) };
    let own = std::env::var_os("FTL_KEPT").map(PathBuf::from).unwrap_or_default();
    let changed = std::env::var("FTL_CHANGED").unwrap_or_default();
    if !own.as_os_str().is_empty() {
        state = load(&own, id);
    }
    let kept = state.is_some();
    let patch = std::env::var_os("FTL_PATCH").map(|f| std::fs::read_to_string(f).unwrap_or_default());
    if patch.is_some() && !kept {
        cannot_patch("the image cannot be used");
    }
    if given != "0" && !kept {
        state = load(&common, id);
        // One makes it while the others wait.
        let lock = if state.is_none() { std::fs::File::create(format!("{}.lock", common.display())).ok().filter(|f| f.lock().is_ok()) } else { None };
        if lock.is_some() {
            state = load(&common, id);
        }
        if state.is_none() {
            let t = Instant::now();
            // In another process, because this one has memory of its own already.
            let _ = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&args[0], "--image"])
                .arg(&common)
                .args(checked.then_some("checked"))
                .status();
            println!("the library image took {:.0} ms", ms(t));
            state = load(&common, id);
        }
    }
    let from = if state.is_none() {
        None
    } else if kept {
        Some((own.clone(), id))
    } else {
        Some((common.clone(), id))
    };
    let mut state = state.unwrap_or_else(|| Box::new(State::new(records, checked)));
    // The image of another directory, see `adopt`.
    // Its functions that have a path of the other place are made again with the patch.
    let mut elsewhere: Vec<(usize, u32)> = vec![];
    if kept && let Some((from, to)) = moved::read(&own) {
        state.load(|_, s| {
            elsewhere = s.baked_bodies().into_iter().filter(|b| moved::is_in(&b.2, &from)).map(|b| (b.0, b.1)).collect();
            s.moved(&|p| moved::moved(p, &from, &to));
        });
    }
    let mapped = ms(start);
    // Its buffer is used until the end.
    let _ = std::io::stdout();
    let mark = ftl_alloc::mark();
    let mut krate = 0;
    // SAFETY: nothing changes the session now.
    let first = unsafe { &*state.session }.crates.len();
    let mut parts = vec![];
    state.load(|l, s| {
        s.only_signatures = all && std::env::var_os("FTL_LINT_ALL").is_none();
        if file {
            let path = Path::new(&args[1]);
            // As rustc does it without `--crate-name`.
            let name = path.file_stem().map_or("main".into(), |n| n.to_string_lossy().replace('-', "_"));
            krate = l.file(s, &name, path);
        } else {
            // With a patch nothing is loaded again, so the records need not be read.
            let known = patch.as_ref().and_then(|_| l.loaded(Path::new(&args[1])));
            parts = known.unwrap_or_else(|| l.build(s, Path::new(&args[1]), |r| !kept || patch.is_none() && changed.split(',').any(|c| r.hash == c)));
            krate = match all {
                true => parts.last().copied().unwrap_or(0),
                false => l.of_hash(&args[2]).or_else(|| s.crates.iter().rposition(|c| c.unit.name == args[2])).unwrap(),
            };
        }
    });
    if std::env::var_os("FTL_MACROS").is_some() {
        // SAFETY: nothing changes the session now.
        for m in unsafe { &*state.session }.procedural_functions(krate) {
            println!("macro {} {} {}", m.sort, m.name, m.function);
        }
        std::process::exit(0);
    }
    let loaded = ms(start);
    if kept {
        let mut gone = vec![true; first];
        state.library.own.iter().chain(&parts).filter(|&&k| k < first).for_each(|&k| gone[k] = false);
        elsewhere.retain(|e| gone.get(e.0) == Some(&false));
        state.low.as_mut().expect("an image has it").go_on_without(gone);
    }
    state.resolve();
    let mut patched = None;
    if let Some(list) = &patch {
        // SAFETY: nothing changes the session now.
        if parts.iter().any(|&k| k >= first) || !all && unsafe { &*state.session }.crates[krate].unit.test {
            cannot_patch("a crate is new, or it is a test");
        }
        let hashes = state.library.hashes().map(|(h, k)| (h.to_string(), k)).collect();
        // SAFETY: as above.
        unsafe { &mut *state.session }.no_harness = all;
        let private = |state: &State| state.low.as_ref().and_then(|l| l.c.r.private.as_ref()).map_or(0, |p| p.len());
        let before = private(&state);
        patched = Some(state.patch(list, &hashes, all).unwrap_or_else(|e| cannot_patch(&e)));
        if private(&state) != before {
            cannot_patch("something private is used");
        }
    }
    if all {
        if patch.is_some() && !state.low.as_ref().is_some_and(|l| l.c.r.errors.is_empty() && l.c.r.s.errors.is_empty()) {
            cannot_patch("there are errors");
        }
        let run = checking::Run { parts: &parts, first, patched, from: kept.then(|| own.clone()), records };
        let times = [mapped, loaded, ms(start)];
        check_all(state, run, from, patch.is_none(), times, start);
    }
    let patched = match patched {
        Some(mut p) => {
            let more = elsewhere.iter().filter(|e| p.again.insert(e.1)).count();
            p.count += more;
            state.low.as_mut().expect("it is resolved").redo(p.again, &p.signed, &p.valued, &p.reshaped, &p.moved).unwrap_or_else(|e| cannot_patch(&e));
            p.count
        }
        None => 0,
    };
    let r = &state.low.as_ref().expect("it is resolved").c.r;
    let name = r.s.crates[krate].unit.name.clone();
    if patch.is_some() && !(r.s.errors.is_empty() && r.errors.is_empty()) {
        cannot_patch("there are errors");
    }
    if strict {
        // What follows from these would only hide them.
        let all: Vec<String> = r.s.errors.iter().chain(&r.errors).map(|e| e.to_string()).collect();
        if !all.is_empty() {
            give_up(&name, &all);
        }
    }
    for e in r.s.errors.iter().chain(&r.errors) {
        println!("error: {e:?}");
    }
    let resolved = ms(start);
    let is_shared = std::env::var_os("FTL_SHARED").is_some();
    // Such a program has a function for C with that name.
    // SAFETY: nothing changes the session now.
    let no_main = is_shared || unsafe { &*state.session }.has_attribute(krate, "no_main");
    let output = Path::new(args.last().unwrap());
    // SAFETY: as above.
    let (makes_macros, is_test) = {
        let u = unsafe { &(&(*state.session).crates)[krate].unit };
        (u.makes_macros, u.test)
    };
    let main = if no_main && !is_test {
        None
    } else if makes_macros && !is_test && strict {
        state.server(krate, output)
    } else {
        state.entry(krate, output)
    };
    if let Some((k, path)) = state.allocator(krate) {
        let source = output.with_extension("allocator.rs");
        std::fs::write(&source, ALLOCATOR.replace("OWNER", &path)).unwrap();
        state.more(|l, s| l.harness(s, k, &source));
    }
    if std::env::var_os("FTL_LINT").is_some() {
        lint(state.low.as_mut().unwrap(), &[krate as u32]);
    }
    let check = std::env::var_os("FTL_CHECK").is_some();
    if main.is_none() && !check && !no_main {
        if strict {
            eprintln!("error: there is no `main` function")
        } else {
            println!("error: there is no `main`")
        }
        std::process::exit(1);
    }
    let low = state.low.as_mut().unwrap();
    if let Some(main) = main {
        // The crate that came last may be the one with the allocator, which does not see all others.
        low.c.i.krate = low.c.r.defs[main as usize].krate;
    } else if no_main {
        low.c.i.krate = krate as u32;
    }
    let full = std::env::var_os("FTL_NOOPT").is_none() && std::env::var_os("FTL_QUICK").is_none();
    // Only what was loaded, and what came after it, is where an image can be.
    let place = if full && !check && main.is_some() && from.is_some() && patch.is_none() { place_to_keep() } else { None };
    low.stays = place.is_some();
    if low.stays {
        let s = low.c.r.s;
        low.changeable = s.crates.iter().map(|c| is_changeable(&c.unit.root.display().to_string(), records)).collect();
    }
    low.unwinds = !low.c.r.s.crates[krate].unit.cfg.contains(&("panic".into(), Some("abort".into())));
    if !full {
        low.start_over();
    }
    low.light = std::env::var("FTLR_OPT").ok().and_then(|o| match &*o {
        "full" => Some(false),
        "light" => Some(true),
        _ => None,
    });
    // Not where a panic ends the program, which the optimizer is only told at the end.
    low.ahead = match std::env::var("FTL_EARLY").ok().and_then(|n| n.parse().ok()) {
        _ if !full || check || patch.is_some() || !low.unwinds => 0,
        Some(n) => n,
        // One core makes the functions, and one in part finishes them.
        None => ftl_ir::threads().saturating_sub(1),
    };
    let mut seen = match main {
        _ if !check => low.program(main),
        _ => low.library(krate as u32),
    };
    if std::env::var_os("FTL_PROGRESS").is_some() {
        let mut all = low.weights();
        low.counts();
        all.sort_by_key(|x| std::cmp::Reverse(x.1));
        all.iter().filter(|x| x.1 >> 20 > 0).for_each(|(what, n)| eprintln!("{:6} MB {what}", n >> 20));
        eprintln!(
            "{:6} MB in all of {}, an expression has {} bytes",
            all.iter().map(|x| x.1).sum::<usize>() >> 20,
            ftl_alloc::resident() >> 20,
            size_of::<ftl_types::tree::Expr>()
        );
    }
    let globals = low.global_assembly();
    let problems = std::mem::take(&mut low.problems);
    if patch.is_some() && !(full && problems.is_empty()) {
        cannot_patch(&format!("something cannot be made: {:?}", problems.keys().next()));
    }
    // With a place for an image, all is optimized before the process splits, so that both have it.
    let mut before = None;
    let place = place.filter(|(image, _)| problems.is_empty() && can_keep(image, &own));
    let failed = |e: String| -> ! {
        eprintln!("error: {e}");
        std::process::exit(1)
    };
    let ready;
    // The object with all that later builds link again, if there is one: its file, its name, and where things are in it.
    let mut stays = None;
    let (mut m, done, syms, assembly) = if place.is_some() || kept && full && problems.is_empty() {
        let lowered = ms(start);
        let aside = low.make_ready().unwrap_or_else(|e| cannot_patch(&e));
        ready = aside.ready;
        let assembly = low.assembly(|s| aside.asm.contains(&s));
        let mut syms = (aside.wanted.clone(), aside.apart.clone());
        if let Some((image, lock)) = place {
            let places = ftl_x64::places(&low.m, &low.parts, &aside.wanted).unwrap_or_else(|e| failed(e));
            let many = low.parts.objects.len();
            for from in objects(&own, many) {
                let name = from.display().to_string();
                let to = beside(&image, &name[own.display().to_string().len()..]);
                if std::fs::hard_link(&from, &to).is_err()
                    && let Err(e) = std::fs::copy(&from, &to)
                {
                    failed(format!("{}: {e}", to.display()));
                }
            }
            low.globals = globals.clone();
            let object = image.file_name().unwrap().to_string_lossy().into_owned();
            stays = Some((image.clone(), object.clone(), places.clone()));
            before = Some(ms(start) - lowered);
            keep(&mut state, &mut Some(Stays { image, id, aside, object, places }));
            drop(lock);
        } else {
            syms.0.append(&mut syms.1);
            syms.0.sort_unstable();
            before = Some(ms(start) - lowered);
        }
        (state.low.as_mut().unwrap().finish_ready(), vec![], syms, assembly)
    } else {
        low.complete(&mut seen);
        let assembly = low.assembly(|s| seen.get(s.idx()) == Some(&true));
        // What objects of earlier builds have is written again.
        (low.parts.places, low.parts.objects) = Default::default();
        let (m, done) = low.finish(&seen);
        ready = done.iter().zip(&m.syms).filter(|(d, s)| d.is_some() && s.def.is_function()).count();
        let all = (0..m.syms.len() as u32).collect();
        (m, done, (all, vec![]), assembly)
    };
    if ftl_ir::Target::get().is_windows() {
        // SAFETY: as above.
        if let Some(kind) = unsafe { &*state.session }.attribute_value(krate, "windows_subsystem") {
            println!("subsystem {kind}");
        }
        // For what is imported without an import library, an object that stands for one.
        // SAFETY: nothing changes the session now.
        let crates = &unsafe { &*state.session }.crates;
        match imports(&m, crates, &output.with_extension("imports.o")) {
            Ok(Some(o)) => println!("object {}", o.display()),
            Ok(None) => {}
            Err(e) => failed(e),
        }
    }
    let low = state.low.as_mut().unwrap();
    let names = low.names(syms.0.iter().chain(&syms.1).copied().filter(|&k| m.syms[k as usize].def.is_function()));
    let code = std::mem::take(&mut low.parts);
    let is_new = std::mem::take(&mut low.globals) != globals || !kept || before.is_none();
    let exports = if is_shared { std::mem::take(&mut low.exports) } else { vec![] };
    let mut links: Vec<String> = low.c.r.s.crates.iter().enumerate().filter(|c| !low.is_gone(c.0 as u32)).flat_map(|c| c.1.links.clone()).collect();
    // A crate's own come before those of the crates that it uses.
    let mut seen = std::collections::HashSet::new();
    links.retain(|l| seen.insert(l.clone()));
    links.reverse();
    let mut read = if strict { what_was_read(&state.library, unsafe { &*state.session }, true) } else { String::new() };
    if stays.is_some() {
        state.library.hashes().filter(|h| low.lent.contains(&(h.1 as u32))).for_each(|h| read += &format!("lent {}\n", h.0));
        read += "keeps\n";
    }
    // The process ends soon, and gives everything back at once.
    let (low, session) = (&raw mut *low, state.session);
    std::mem::forget(state);
    let lowered = ms(start) - before.unwrap_or(0.0);
    if strict && !problems.is_empty() {
        // An unknown type is what an earlier error left behind, also in the functions of the standard library.
        let library = records.join("").display().to_string();
        let follows = |p: &String| {
            p.split(|c: char| c != '_' && !c.is_alphanumeric()).any(|w| matches!(w, "ERROR" | "VAR")) || p.contains("/rust-src/") || p.starts_with(&library)
        };
        let (after, first): (Vec<String>, Vec<String>) = problems.iter().map(|p| p.0.to_string()).partition(follows);
        give_up(&name, if first.is_empty() { &after } else { &first });
    }
    for (p, n) in &problems {
        println!("{n:6} {p}");
    }
    print!("{read}");
    if strict && check {
        std::process::exit(0);
    }
    let functions = syms.0.iter().chain(&syms.1).filter(|&&k| m.syms[k as usize].def.is_function()).count();
    let early = std::mem::take(&mut unsafe { &mut *low }.early);
    let mut rest = (done, syms, code, (assembly, globals), names, (exports, links), early);
    if before.is_none() && (functions - ready.min(functions) > ftl_lower::MANY || std::env::var_os("FTL_PACK").is_some()) {
        // What needs the most goes first, so that there is room for the copies.
        // SAFETY: nothing uses the session or what was made with it any more.
        unsafe {
            (*low).give_back();
            (*session).text = String::new();
        }
        // SAFETY: of what was made since the mark, only the module and `rest` are used from here on, and the
        // copies have all of their parts. The names that a build is known by are older.
        (m, rest) = unsafe {
            mark.release(|| {
                let new = (m.clone(), rest.clone());
                std::mem::forget((m, rest, problems));
                new
            })
        };
    }
    let (done, syms, mut code, (assembly, globals), names, (exports, links), early) = rest;
    if std::env::var_os("FTL_VERIFY").is_some() {
        for s in &m.syms {
            let r = match &s.def {
                ftl_ir::Def::Func(f) => ftl_ir::verify(f),
                ftl_ir::Def::Packed(p) => ftl_ir::verify(&p.unpack()),
                _ => Ok(()),
            };
            if let Err(e) = r {
                println!("{}: {e}", s.name);
            }
        }
    }
    let dump = |m: &ftl_ir::Module, var: &str| {
        let Ok(name) = std::env::var(var) else { return };
        for (k, s) in m.syms.iter().enumerate() {
            if s.name.starts_with(&name) {
                match &s.def {
                    ftl_ir::Def::Func(f) => println!("@{k} {}:\n{f}", s.name),
                    ftl_ir::Def::Packed(p) => println!("@{k} {}:\n{}", s.name, p.unpack()),
                    d => println!("@{k} {}: {d:?}", s.name),
                }
            }
        }
    };
    dump(&m, "FTL_DUMP");
    if before.is_none() && std::env::var_os("FTL_NOOPT").is_none() {
        ftl_opt::optimize_rest(&mut m, if full { ftl_opt::Level::Full } else { ftl_opt::Level::Quick }, &done, &early);
    }
    std::mem::forget(early);
    dump(&m, "FTL_DUMP_OPT");
    let optimized = ms(start);
    let optimizing = before.unwrap_or(optimized - lowered);
    let write = |to: &Path, wanted: &ftl_x64::Wanted| {
        let file = std::fs::File::create(to).map_err(|e| e.to_string());
        file.and_then(|f| ftl_x64::write_program(&m, wanted, &names, f)).unwrap_or_else(|e| failed(format!("{}: {e}", to.display())));
    };
    let assembled = |text: &str, to: PathBuf| {
        assemble(text, &to).unwrap_or_else(|e| failed(e));
        println!("object {}", to.display());
    };
    let base = stays.as_ref().map_or(&own, |s| &s.0);
    if let Some((image, name, places)) = &stays {
        let at = format!(".{}", code.objects.len());
        write(&beside(image, &(at.clone() + ".o")), &ftl_x64::Wanted { parts: &code, syms: &syms.0, name: Some(name) });
        if !assembly.is_empty() {
            assemble(&assembly, &beside(image, &(at + ".asm.o"))).unwrap_or_else(|e| failed(e));
        }
        code.places.resize(m.syms.len(), Default::default());
        places.iter().for_each(|&(k, p)| code.places[k as usize] = p);
        code.objects.push(name.clone());
    } else if !assembly.is_empty() {
        assembled(&assembly, output.with_extension("asm.o"));
    }
    write(output, &ftl_x64::Wanted { parts: &code, syms: if stays.is_some() { &syms.1 } else { &syms.0 }, name: None });
    objects(base, code.objects.len()).iter().for_each(|o| println!("object {}", o.display()));
    // Functions of these objects that were made again: `cargo-ftlr` writes jumps into the program.
    ftl_x64::jumps(&code.objects, &code.moved).for_each(|j| println!("jump {} {} {}", j.base, j.at, j.new));
    if patch.is_some() {
        println!("patched {patched}");
    }
    if !globals.is_empty() {
        let kept_one = beside(base, ".global.o");
        match (stays.is_some(), is_new) {
            (false, true) => assembled(&globals, output.with_extension("global.o")),
            (true, _) => assembled(&globals, kept_one),
            (false, false) => println!("object {}", kept_one.display()),
        }
    }
    exports.iter().for_each(|e| println!("export {e}"));
    links.iter().for_each(|l| println!("link {l}"));
    if kept {
        println!("kept");
    }
    println!(
        "library {mapped:.0} ms, loading {:.0} ms, resolving {:.0} ms, bodies {:.0} ms, optimizing {:.0} ms, code {:.0} ms; {functions} functions, {ready} of them ready",
        loaded - mapped,
        resolved - loaded,
        lowered - resolved,
        optimizing,
        ms(start) - optimized
    );
    std::mem::forget((m, code));
    if patch.is_some() {
        told_all();
    }
    if let Some((p, id)) = from
        && let Err(e) = image::learn(&p, id)
    {
        eprintln!("what the image needs cannot be noted: {e}");
    }
}

/// Says that all there is to tell was told, so that who started this need not wait for it to end: giving back
/// the memory of an image takes a while.
fn told_all() {
    println!("end");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if let Ok(none) = std::fs::File::options().read(true).write(true).open("/dev/null") {
        // SAFETY: only changes what this process has open.
        (0..3).for_each(|k| _ = unsafe { dup2(std::os::fd::AsRawFd::as_raw_fd(&none), k) });
    }
}

/// Assembler code without `// ..`, which only the assembler of LLVM takes for a comment.
fn without_comments(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("//") {
        return text.into();
    }
    let line = |l: &str| {
        let (mut quoted, mut k) = (false, 0);
        let b = l.as_bytes();
        while k < b.len() {
            match b[k] {
                b'"' => quoted = !quoted,
                b'\\' if quoted => k += 1,
                b'/' if !quoted && b.get(k + 1) == Some(&b'/') => return format!("{}\n", &l[..k]),
                _ => {}
            }
            k += 1;
        }
        format!("{l}\n")
    };
    text.lines().map(line).collect::<String>().into()
}

/// Lets the system's assembler translate what `asm!` needs it for.
fn assemble(text: &str, object: &Path) -> Result<(), String> {
    // `CC` may be what `cargo ftlr` gives to build scripts.
    let mut cc = std::env::var_os("FTLR_CC").or_else(|| std::env::var_os("CC")).unwrap_or_else(|| "cc".into());
    // COFF objects, which both linkers for Windows take. The assembler of mingw refuses `.pushsection`, which
    // crates for `-msvc` may well use: clang, which is there to compile their C, does not.
    let mut first = vec![];
    match ftl_ir::Target::get() {
        ftl_ir::Target::Linux => {}
        ftl_ir::Target::WindowsGnu => cc = "x86_64-w64-mingw32-gcc".into(),
        ftl_ir::Target::WindowsMsvc => {
            cc = "clang".into();
            first.push("--target=x86_64-pc-windows-msvc");
        }
    }
    let source = object.with_extension("s");
    std::fs::write(&source, &*without_comments(text)).map_err(|e| format!("{}: {e}", source.display()))?;
    let r = std::process::Command::new(&cc).args(first).arg("-c").arg("-o").arg(object).arg(&source).output();
    let r = r.map_err(|e| format!("{} cannot be started: {e}", cc.display()))?;
    if !r.status.success() {
        return Err(format!("the assembler refuses the code of an `asm!`:\n{}", String::from_utf8_lossy(&r.stderr)));
    }
    if std::env::var_os("FTL_ASM").is_none() {
        let _ = std::fs::remove_file(&source);
    }
    Ok(())
}
