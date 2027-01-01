//! What `cargo ftlr check` runs: with `FTL_CHECKALL=1`, the records are those of all crates that somebody
//! checks, and the bodies and items of the local ones are checked. No code is made.
//!
//! The image of such a run (`FTL_KEEP`) is taken before the bodies are typed, so that it is small and written
//! while they are. What was found is in a file next to it, `.problems` (see `Old`). The next run goes on from
//! there, checks what was loaded again or patched, and repeats the rest: of crates in which nothing is found
//! anew, only the lines are read that were told of them.
//!
//! Printed for `cargo-ftlr`: a line `problem` for each, with its parts after `\x1f`, `read` and `asked` lines
//! as for a build, and `keeps` if there is a new image.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, Read, Seek};
use std::path::{Path, PathBuf};

use ftl_check::{At, Problem};
use ftl_lint::{Config, Fact, Finding};
use ftl_lower::Low;

use crate::share;
use crate::{Redone, State, cannot_patch, is_changeable};

/// Between the parts of a line.
const SEP: char = '\x1f';

/// Stands for a body that a check broke down on.
const FAILED: &str = "failed";

/// What a lint found, as a problem: the level is after the name. Facts are not told.
fn found_by_lint(f: Finding) -> Problem {
    let code = match f.code {
        ftl_lint::FACT => f.code,
        code => format!("{code}!{}", if f.level >= ftl_lint::Level::Deny { 'e' } else { 'w' }).leak(),
    };
    let mut p = Problem::new(code, f.at, f.text);
    p.notes = f.notes;
    p
}

fn is_error(p: &Problem) -> bool {
    p.code != ftl_lint::FACT && !p.code.contains('!')
}

/// A problem, with the crate and definition that it is in; 0 for the items of a crate, `u32::MAX` for what is
/// found anew in each run.
struct Kept {
    krate: String,
    def: u32,
    problem: Problem,
}

fn plain(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace(SEP, " ")
}
fn unplain(s: &str) -> String {
    if !s.contains('\\') {
        return s.into();
    }
    let mut out = String::new();
    let mut c = s.chars();
    while let Some(x) = c.next() {
        out.push(match x {
            '\\' if c.clone().next() == Some('n') => {
                c.next();
                '\n'
            }
            '\\' => c.next().unwrap_or('\\'),
            x => x,
        });
    }
    out
}

fn write_kept(all: &[Kept]) -> String {
    let at = |(a, x): At, text: &str| format!("{a}{SEP}{x}{SEP}{}", plain(text));
    let one = |k: &Kept| {
        let p = &k.problem;
        let notes: String = p.notes.iter().map(|(n, t)| format!("{SEP}{}", at(*n, t))).collect();
        format!("{}{SEP}{}{SEP}{}{SEP}{}{notes}\n", k.def, k.krate, p.code, at(p.at, &p.text))
    };
    all.iter().map(one).collect()
}

fn read_kept(text: &str) -> Vec<Kept> {
    let one = |l: &str| {
        let w: Vec<&str> = l.split(SEP).collect();
        let at = |k: usize| Some(((w.get(k)?.parse().ok()?, w.get(k + 1)?.parse().ok()?), unplain(w.get(k + 2)?)));
        let (place, text) = at(3)?;
        let mut problem = Problem::new(String::from(*w.get(2)?).leak(), place, text);
        problem.notes = (6..w.len()).step_by(3).map_while(at).collect();
        Some(Kept { def: w[0].parse().ok()?, krate: w[1].into(), problem })
    };
    text.lines().filter_map(one).collect()
}

/// What the first line of a kept file starts with, see `head`.
const KEPT: &str = "ftlr problems 3";

/// The first line of a kept file, which changes with what is linted and how: what was found with other levels
/// or settings is not what would be found now. `given` are the lines of `FTL_CLIPPY`, whose directories of the
/// packages do not count, as they are others in another worktree.
fn head(given: &str) -> String {
    let one = |l: &str| {
        let mut w: Vec<String> = l.split('\t').map(String::from).collect();
        if w.len() > 3 {
            w[1].clear();
            if !w[3].is_empty() {
                w[3] = std::fs::read_to_string(&w[3]).unwrap_or_default();
            }
        }
        w
    };
    let mut all: Vec<Vec<String>> = given.lines().map(one).collect();
    all.sort();
    let mut h = std::hash::DefaultHasher::new();
    all.hash(&mut h);
    format!("{KEPT} {:016x}", h.finish())
}

/// What a kept file says of a crate. The file is a table with a line for each, an empty line, and then for
/// each the lines to tell and what was found, with the facts of its definitions.
#[derive(Default)]
struct Section {
    krate: String,
    /// Whether it has errors, and some outside of bodies.
    errors: bool,
    item_errors: bool,
    /// Lints that it asks for and that we do not have.
    missing: Vec<String>,
    /// Other crates in which its notes have a place: the lines move with them.
    points_to: Vec<String>,
    /// Where the lines to tell begin in the file, how long they are, and how long what follows them is.
    start: u64,
    told: usize,
    entries: usize,
}

/// The kept file of the run before.
struct Old {
    file: std::io::BufReader<std::fs::File>,
    sections: Vec<Section>,
}

impl Old {
    fn open(path: &Path, head: &str) -> Option<Old> {
        let mut file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        let mut line = String::new();
        let mut next = |file: &mut std::io::BufReader<std::fs::File>| {
            line.clear();
            (file.read_line(&mut line).ok()? > 0).then(|| line.trim_end_matches('\n').to_string())
        };
        if next(&mut file)? != head {
            return None;
        }
        let mut sections = vec![];
        let names = |t: &str| t.split(',').filter(|n| !n.is_empty()).map(String::from).collect::<Vec<_>>();
        loop {
            let l = next(&mut file)?;
            if l.is_empty() {
                break;
            }
            let w: Vec<&str> = l.split(SEP).collect();
            let &[krate, errors, item_errors, told, entries, missing, points_to] = &w[..] else { return None };
            let (told, entries) = (told.parse().ok()?, entries.parse().ok()?);
            sections.push(Section {
                krate: krate.into(),
                errors: errors == "1",
                item_errors: item_errors == "1",
                missing: names(missing),
                points_to: names(points_to),
                start: 0,
                told,
                entries,
            });
        }
        let mut at = file.stream_position().ok()?;
        for s in &mut sections {
            s.start = at;
            at += (s.told + s.entries) as u64;
        }
        (at == file.get_ref().metadata().ok()?.len()).then_some(Old { file, sections })
    }

    fn read(&mut self, from: u64, length: usize) -> Option<String> {
        self.file.seek(std::io::SeekFrom::Start(from)).ok()?;
        let mut all = vec![0; length];
        self.file.read_exact(&mut all).ok()?;
        String::from_utf8(all).ok()
    }
}

/// The line that `cargo-ftlr` reads.
fn told(low: &Low, k: &Kept) -> String {
    // These are about the method itself.
    let whole = !matches!(k.problem.code, "" | "E0599" | "E0624" | "E0061" | "E0107" | "E0282" | "E0283");
    let place = |(a, x): At, text: &str| {
        if (a, x) == ftl_lint::NOWHERE {
            return format!("{}{SEP}{SEP}0{SEP}0{SEP}0{SEP}0", plain(text));
        }
        let (file, [line, column, end_line, end_column]) = low.c.r.s.extent(a, x, whole);
        format!("{}{SEP}{}{SEP}{line}{SEP}{column}{SEP}{end_line}{SEP}{end_column}", plain(text), plain(&file))
    };
    let p = &k.problem;
    let notes: String = p.notes.iter().map(|(n, t)| format!("{SEP}{}", place(*n, t))).collect();
    format!("problem{SEP}{}{SEP}{}{SEP}{}{notes}\n", k.krate, p.code, place(p.at, &p.text))
}

/// Errors in loading and resolving, which are lines of the form `file:line:column: message`.
pub fn told_early(errors: &[String]) -> String {
    let one = |e: &String| {
        let (first, more) = e.split_once('\n').unwrap_or((e, ""));
        let split = first.find(": ").and_then(|end| {
            let mut parts = first[..end].rsplitn(3, ':');
            let (column, line) = (parts.next()?.parse::<u32>().ok()?, parts.next()?.parse::<u32>().ok()?);
            Some((parts.next()?, line, column, &first[end + 2..]))
        });
        let (file, line, column, mut text) = match split {
            Some((f, l, c, t)) => (f, l, c, t.to_string()),
            None => ("", 0, 0, first.to_string()),
        };
        // Which macro wrote it says nothing to whom the place is shown.
        if let Some(k) = text.find(" (from `") {
            text.truncate(k);
        }
        if !more.is_empty() {
            text = format!("{text}\n{more}");
        }
        format!("problem{SEP}{SEP}{SEP}{}{SEP}{}{SEP}{line}{SEP}{column}{SEP}{line}{SEP}{column}\n", plain(&text), plain(file))
    };
    errors.iter().map(one).collect()
}

/// What this run is about.
pub struct Run<'a> {
    /// The numbers of the crates in the records.
    pub parts: &'a [usize],
    /// The first crate that was loaded now.
    pub first: usize,
    /// With a patch, what it changed.
    pub patched: Option<Redone>,
    /// The image that this run goes on from, and where records of the library are.
    pub from: Option<PathBuf>,
    pub records: &'a Path,
}

/// For work on the checker: which body each process is at, in a file for each.
fn trace(to: &std::ffi::OsStr, low: &Low, d: u32) {
    let def = low.c.r.defs[d as usize];
    let ast = low.c.r.ast(def.ast);
    let at = low.c.r.s.locate(ast.tokens.start[ast.nodes[def.node as usize].tok as usize]);
    let _ = std::fs::write(Path::new(to).join(std::process::id().to_string()), &at);
}

/// Checks the local crates, and gives the lines to print and the file for the next run.
pub fn run(state: &mut State, run: Run) -> (String, String) {
    let numbers: HashMap<usize, String> = state.library.hashes().map(|(h, k)| (k, h.to_string())).collect();
    let low = state.low.as_mut().expect("it is resolved");
    let r = &low.c.r;
    // For work on the checker: the crates from crates.io and git, too, all of which rustc accepts.
    let every = std::env::var_os("FTL_LINT_ALL").is_some();
    let local = |k: usize| {
        let unit = &r.s.crates[k].unit;
        run.parts.contains(&k) && unit.server.is_none() && (every || is_changeable(&unit.root.display().to_string(), run.records))
    };
    // For `cargo ftlr clippy`: the crates to lint, and how.
    let given = std::env::var_os("FTL_CLIPPY").and_then(|f| std::fs::read_to_string(f).ok());
    let head = head(given.as_deref().unwrap_or_default());
    let mut old = run.from.as_ref().and_then(|i| Old::open(&i.with_extension("problems"), &head));
    // Without what was found before, all is checked, also what the image has.
    let fresh = old.is_none();
    if fresh && run.patched.is_some() {
        cannot_patch("what was found before is not known, or was found with other lints");
    }
    let again = |k: usize| local(k) && run.patched.is_none() && (k >= run.first || fresh);
    let has_body = |d: &u32| r.defs[*d as usize].kind != ftl_syntax::Kind::Use;
    let patched: HashSet<u32> = run.patched.iter().flat_map(|p| p.again.iter().chain(&p.new_items)).copied().filter(has_body).collect();
    let touched: Vec<&String> = run.patched.iter().flat_map(|p| &p.touched).filter_map(|k| numbers.get(k)).collect();
    let by_hash: HashMap<&str, usize> = numbers.iter().map(|(&k, h)| (h.as_str(), k)).collect();
    let config = given.as_deref().map(Config::read).unwrap_or_default();
    let linted: HashMap<usize, &ftl_lint::Settings> =
        run.parts.iter().filter(|&&k| local(k)).filter_map(|&k| Some((k, config.crates.get(numbers.get(&k)?)?))).collect();
    let parts: HashSet<usize> = run.parts.iter().copied().collect();
    // Where something is found anew, so is what needs the whole crate.
    let krate_of = |d: u32| numbers.get(&(r.defs[d as usize].krate as usize));
    let moved = run.patched.iter().flat_map(|p| &p.moved).filter_map(|m| numbers.get(&m.krate));
    let changed: HashSet<&String> = patched.iter().filter_map(|&d| krate_of(d)).chain(touched.iter().copied()).chain(moved).collect();
    let dirty = |k: usize| again(k) || numbers.get(&k).is_some_and(|h| changed.contains(h));
    // Of the run before: what is told again as it was, and what was found in the crates that change.
    let mut all: Vec<Kept> = vec![];
    let mut same: HashMap<usize, (Section, String, String)> = HashMap::new();
    if let Some(mut o) = old.take() {
        for s in std::mem::take(&mut o.sections) {
            // What is outside of the bodies is only looked at with the whole crate, and may be in one of
            // these. An item that went takes its errors along.
            let in_patched = s.item_errors && patched.iter().any(|&d| krate_of(d) == Some(&s.krate));
            // A new impl of a trait may also be what another crate lacked.
            if in_patched || s.errors && (touched.contains(&&s.krate) || run.patched.as_ref().is_some_and(|p| p.implemented)) {
                cannot_patch("the crate has errors that may have gone with an item");
            }
            let Some(&n) = by_hash.get(&*s.krate).filter(|&&n| parts.contains(&n) && !again(n)) else { continue };
            let anew = dirty(n) || s.points_to.iter().any(|h| changed.contains(h) || by_hash.get(&**h).is_some_and(|&m| again(m)));
            // A run that writes a new file has to copy what it does not read.
            let told = if anew { Some(String::new()) } else { o.read(s.start, s.told) };
            let entries = if anew || run.patched.is_none() { o.read(s.start + s.told as u64, s.entries) } else { Some(String::new()) };
            let (Some(told), Some(entries)) = (told, entries) else { cannot_patch("the file of what was found is broken") };
            if anew {
                let alive = |d: u32| {
                    let def = r.defs.get(d as usize).copied();
                    d == 0 || !patched.contains(&d) && def.is_some_and(|x| x.node == 0 || !r.s.is_dead(x.ast, r.ast(x.ast).nodes[x.node as usize].tok))
                };
                all.extend(read_kept(&entries).into_iter().filter(|k| alive(k.def)).map(|k| Kept { krate: s.krate.clone(), ..k }));
            } else {
                same.insert(n, (s, told, entries));
            }
        }
    }
    let anew = |k: usize| !same.contains_key(&k);
    let crates: Vec<u32> = run.parts.iter().filter(|&&k| again(k)).map(|&k| k as u32).collect();
    let defs: Vec<u32> = (1..r.defs.len() as u32)
        .filter(|&d| {
            let k = r.defs[d as usize].krate as usize;
            if run.patched.is_some() { patched.contains(&d) && local(k) } else { again(k) }
        })
        .collect();
    low.c.spans = true;
    let mut found = vec![];
    if let Some(p) = &run.patched {
        for &d in &p.new_items {
            ftl_check::items::one(low, d, &mut found);
        }
        for &(a, from) in &p.grown {
            ftl_check::arity::tree(low, a, from, &mut found);
        }
        if !found.is_empty() {
            cannot_patch("there are errors outside of functions");
        }
    }
    // The items of a crate, or some of the bodies.
    enum Part<'a> {
        Items(u32),
        Bodies(&'a [u32]),
    }
    let parts: Vec<Part> = crates.iter().map(|&k| Part::Items(k)).chain(defs.chunks((defs.len() / 4000).max(100)).map(Part::Bodies)).collect();
    low.c.spans = true;
    let mut work = |k: usize| {
        let mut all = vec![];
        match parts[k] {
            Part::Items(krate) => {
                ftl_check::items(low, krate, &mut found);
                all.extend(found.drain(..).map(|problem| Kept { krate: numbers[&(krate as usize)].clone(), def: 0, problem }));
            }
            Part::Bodies(defs) => {
                for &d in defs {
                    let settings = linted.get(&(low.c.r.defs[d as usize].krate as usize));
                    let mut lints = vec![];
                    if let Some(s) = settings
                        && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ftl_lint::item(low, d, s, &mut lints))).is_err()
                    {
                        lints.clear();
                        found.push(Problem::new(FAILED, (0, 0), ""));
                        (low.c.i, low.c.revealing) = (Default::default(), false);
                    }
                    if !low.has_body(d) {
                        let krate = &numbers[&(low.c.r.defs[d as usize].krate as usize)];
                        let lints = lints.into_iter().map(found_by_lint);
                        all.extend(found.drain(..).chain(lints).map(|problem| Kept { krate: krate.clone(), def: d, problem }));
                        continue;
                    }
                    if let Some(to) = std::env::var_os("FTL_LINT_TRACE") {
                        trace(&to, low, d);
                    }
                    // A mistake in a check is not one in the program.
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ftl_check::body(low, d, &mut found))).is_err() {
                        found = vec![Problem::new(FAILED, (0, 0), "")];
                        // What the panic left of the inference would be in the way of all bodies after it.
                        (low.c.i, low.c.revealing) = (Default::default(), false);
                    }
                    if let Some(s) = settings
                        && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ftl_lint::body(low, d, s, &mut lints))).is_err()
                    {
                        lints.clear();
                        found.push(Problem::new(FAILED, (0, 0), ""));
                        (low.c.i, low.c.revealing) = (Default::default(), false);
                    }
                    let krate = &numbers[&(low.c.r.defs[d as usize].krate as usize)];
                    let lints = lints.into_iter().map(found_by_lint);
                    all.extend(found.drain(..).chain(lints).map(|problem| Kept { krate: krate.clone(), def: d, problem }));
                }
            }
        }
        write_kept(&all)
    };
    let copies = std::thread::available_parallelism().map_or(1, |n| n.get()).min(parts.len());
    let done: Vec<Option<String>> = if parts.len() < 8 || copies < 2 {
        (0..parts.len()).map(|k| Some(work(k))).collect()
    } else {
        // SAFETY: only this thread is there, as `save_aside` needs it too.
        unsafe { share::split(parts.len(), copies, work) }
    };
    let mut failed = 0;
    for (part, text) in parts.iter().zip(done) {
        match text {
            Some(text) => all.extend(read_kept(&text)),
            None => failed += if let Part::Bodies(l) = part { l.len() } else { 1 },
        }
    }
    let known = all.len();
    all.retain(|k| k.problem.code != FAILED);
    failed += known - all.len();
    // What needs a whole crate, from what its definitions left.
    let mut whole: HashMap<&str, Vec<Kept>> = HashMap::new();
    let mut crates: Vec<&usize> = linted.keys().filter(|&&k| anew(k)).collect();
    crates.sort_unstable();
    let mut of_crate: HashMap<&str, Vec<&Kept>> = HashMap::new();
    for k in &all {
        of_crate.entry(&k.krate).or_default().push(k);
    }
    for &krate in crates {
        let hash = &numbers[&krate];
        let of = of_crate.get(hash.as_str()).map_or(&[][..], |v| v);
        let facts: Vec<Fact> = of.iter().filter(|k| k.problem.code == ftl_lint::FACT).map(|k| Fact { def: k.def, text: k.problem.text.clone() }).collect();
        let mut lints = vec![];
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ftl_lint::finish(low, krate as u32, &facts, linted[&krate], &mut lints))).is_err() {
            failed += 1;
            (low.c.i, low.c.revealing) = (Default::default(), false);
        }
        lints.retain(|f| f.code != ftl_lint::FACT);
        let found = lints.into_iter().map(|f| Kept { krate: hash.clone(), def: u32::MAX, problem: found_by_lint(f) });
        whole.entry(hash).or_default().extend(found);
    }
    let low = &*low;
    let r = &low.c.r;
    // The lines to print and the file for the next run, crate by crate.
    let writes = run.patched.is_none();
    let mut out = String::new();
    let (mut table, mut blobs) = (String::new(), String::new());
    let mut missing = std::collections::BTreeSet::new();
    let mut order = run.parts.to_vec();
    order.sort_unstable();
    order.dedup();
    for n in order {
        let Some(hash) = numbers.get(&n) else { continue };
        let (section, lines, entries) = match same.remove(&n) {
            Some(s) => s,
            None => {
                let of = of_crate.get(hash.as_str()).map_or(&[][..], |v| v);
                let of_whole = whole.get(hash.as_str()).map_or(&[][..], |v| v);
                if of.is_empty() && of_whole.is_empty() {
                    continue;
                }
                let mut s = Section { krate: hash.clone(), ..Section::default() };
                let (mut lines, mut entries) = (String::new(), String::new());
                let mut points_to = std::collections::BTreeSet::new();
                for &k in of {
                    s.errors |= is_error(&k.problem);
                    s.item_errors |= k.def == 0 && is_error(&k.problem);
                    s.missing.extend(k.problem.text.strip_prefix("missing ").filter(|_| k.problem.code == ftl_lint::FACT).map(String::from));
                    if writes {
                        let Kept { def, ref problem, .. } = *k;
                        entries += &write_kept(&[Kept { krate: String::new(), def, problem: problem.clone() }]);
                    }
                }
                for &k in of.iter().filter(|k| k.problem.code != ftl_lint::FACT).chain(of_whole.iter().collect::<Vec<_>>().iter()) {
                    lines += &told(low, k);
                    for &((a, _), _) in &k.problem.notes {
                        let other = (a != u32::MAX).then(|| r.s.crates.iter().position(|c| c.asts.contains(&a))).flatten();
                        points_to.extend(other.filter(|&m| m != n).and_then(|m| numbers.get(&m)).cloned());
                    }
                }
                s.points_to = points_to.into_iter().collect();
                (s, lines, entries)
            }
        };
        missing.extend(section.missing.iter().cloned());
        out += &lines;
        if writes {
            let flag = |b: bool| if b { "1" } else { "0" };
            let fields = [
                hash,
                flag(section.errors),
                flag(section.item_errors),
                &lines.len().to_string(),
                &entries.len().to_string(),
                &section.missing.join(","),
                &section.points_to.join(","),
            ];
            table += &fields.join("\x1f");
            table.push('\n');
            blobs += &lines;
            blobs += &entries;
        }
    }
    out.extend(missing.iter().map(|name| format!("missing{SEP}{name}\n")));
    out += &format!("checked{SEP}{}{SEP}{failed}\n", defs.len());
    let file = if writes { format!("{head}\n{table}\n{blobs}") } else { String::new() };
    (out, file)
}
