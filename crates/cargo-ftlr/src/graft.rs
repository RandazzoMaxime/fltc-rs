//! Writes what a build has made anew straight into the program that an earlier build linked, instead of linking
//! again.
//!
//! Such a program is linked with a reserve: room for code and data, unwind entries that the search table of the
//! program can be turned to, relative relocations that can be given other targets, and symbols that can be given
//! names. A journal next to the program says what it is made of, and what every byte was that has been written
//! since. The next build takes back what was written and writes its own objects. Whatever is not foreseen here is
//! an error, and the program is linked as usual.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::home;
use crate::jump::Jump;

type Result<T> = std::result::Result<T, String>;

const MARK: &[u8] = b"ftlr graft 1\n";
// Sizes of the reserve.
const TEXT: u64 = 4 << 20;
const RODATA: u64 = 2 << 20;
const DATA: u64 = 2 << 20;
/// Functions that can be written: as many unwind entries and names.
const FUNCTIONS: u64 = 1 << 14;
/// Addresses that the loader can be asked to fill in.
const ADDRESSES: u64 = 1 << 15;
/// The size of the objects from which a program gets the reserve.
const WORTH_IT: u64 = 32 << 20;
/// Objects up to this size are known by what is in them, larger ones by their file.
const BY_CONTENT: u64 = 4 << 20;

pub fn is_on() -> bool {
    std::env::var_os("FTLR_GRAFT").is_none_or(|v| v != "0") && home::linker().is_some()
}

/// Whether linking these takes long enough that a program is to have the reserve, which makes its file larger.
/// `FTLR_GRAFT=1` asks for it whatever the size.
pub fn is_worth_it(of: &Inputs) -> bool {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    std::env::var_os("FTLR_GRAFT").is_some() || of.objects.iter().map(|o| size(o)).sum::<u64>() + size(of.fresh) >= WORTH_IT
}

/// What a program is linked from.
pub struct Inputs<'a> {
    /// The object that each build writes anew.
    pub fresh: &'a Path,
    /// The others.
    pub objects: &'a [PathBuf],
    /// The arguments of the linker that are not these.
    pub link: &'a [String],
}

/// The object with the reserve, made once.
pub fn reserve() -> Result<PathBuf> {
    // Each function needs an entry in the search table of its own, so each has an empty one here, at the end of
    // the room for code, where they are behind all that is written.
    let mut s = format!(
        ".section .ftlr.text,\"axR\",@progbits\n.balign 4096\n.fill {TEXT},1,0xcc\n.rept {FUNCTIONS}\n.cfi_startproc\nint3\n.cfi_endproc\n.endr\nend:\n"
    );
    for k in 0..FUNCTIONS {
        s += &format!(".type ftlr.slot.{k},@function\nftlr.slot.{k} = end\n");
    }
    s += &format!(
        ".section .ftlr.rodata,\"aR\",@progbits\n.balign 4096\n.fill {RODATA},1,0\n\
         .section .ftlr.data,\"awR\",@progbits\n.balign 4096\n.fill {DATA},1,0\n\
         .section .ftlr.table,\"awR\",@progbits\n.balign 8\ntable:\n.rept {ADDRESSES}\n.quad table\n.endr\n\
         .section .note.GNU-stack,\"\",@progbits\n"
    );
    // By its text, so that one of another build of ftlr is not taken for it.
    let name = format!("reserve-{}", &crate::blake3::hash(s.as_bytes())[..16]);
    let dir = home::dir();
    let object = dir.join(format!("{name}.o"));
    if object.exists() {
        return Ok(object);
    }
    let part = dir.join(format!("{name}.{}", std::process::id()));
    let source = part.with_extension("s");
    std::fs::write(&source, s).map_err(|e| e.to_string())?;
    let made = Command::new(crate::c::cc()).arg("-c").arg("-o").arg(&part).arg(&source).status();
    let _ = std::fs::remove_file(&source);
    if !made.is_ok_and(|s| s.success()) {
        return Err("the reserve cannot be assembled".into());
    }
    std::fs::rename(&part, &object).map_err(|e| e.to_string())?;
    Ok(object)
}

fn journal(exe: &Path) -> PathBuf {
    exe.with_extension("graft")
}

/// A second name of the program: cargo removes the first one before it has it built again.
fn second_name(exe: &Path) -> PathBuf {
    exe.with_extension("grafted")
}

fn keep_a_name(exe: &Path) -> Result<()> {
    let _ = std::fs::remove_file(second_name(exe));
    std::fs::hard_link(exe, second_name(exe)).map_err(|e| e.to_string())
}

/// Before the program is linked: what is known of it does not hold any more.
pub fn forget(exe: &Path) {
    let _ = std::fs::remove_file(journal(exe));
    let _ = std::fs::remove_file(second_name(exe));
}

/// What the journal holds.
struct Journal {
    stamp: String,
    key: String,
    /// The objects of the link but the fresh one.
    base: Vec<String>,
    /// What is in unusual sections of the fresh object of the link.
    special: String,
    /// Jumps that the link got: place in the file, and what was there.
    jumps: Vec<(u64, Vec<u8>)>,
    /// What was written since, in order: place, and what was there.
    undo: Vec<(u64, Vec<u8>)>,
    /// The length of the file before that.
    length: u64,
}

fn put(out: &mut Vec<u8>, b: &[u8]) {
    out.extend((b.len() as u64).to_le_bytes());
    out.extend(b);
}
fn take<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (n, rest) = b.split_first_chunk::<8>()?;
    let n = usize::try_from(u64::from_le_bytes(*n)).ok().filter(|&n| n <= rest.len())?;
    let (one, rest) = rest.split_at(n);
    *b = rest;
    Some(one)
}

impl Journal {
    fn write(&self, exe: &Path) -> Result<()> {
        let mut out = MARK.to_vec();
        for s in [&self.stamp, &self.key, &self.special] {
            put(&mut out, s.as_bytes());
        }
        put(&mut out, self.base.join("\n").as_bytes());
        put(&mut out, &self.length.to_le_bytes());
        for list in [&self.jumps, &self.undo] {
            out.extend((list.len() as u64).to_le_bytes());
            for (at, was) in list {
                out.extend(at.to_le_bytes());
                put(&mut out, was);
            }
        }
        out.extend(MARK);
        let part = exe.with_extension("graft-part");
        std::fs::write(&part, out).and_then(|()| std::fs::rename(&part, journal(exe))).map_err(|e| e.to_string())
    }
    fn read(exe: &Path) -> Option<Journal> {
        let all = std::fs::read(journal(exe)).ok()?;
        let mut b = all.strip_prefix(MARK)?.strip_suffix(MARK)?;
        let b = &mut b;
        let mut text = || Some(String::from_utf8_lossy(take(b)?).into_owned());
        let (stamp, key, special, base) = (text()?, text()?, text()?, text()?);
        let length = u64::from_le_bytes(take(b)?.try_into().ok()?);
        let mut list = || {
            let (n, rest) = b.split_first_chunk::<8>()?;
            *b = rest;
            let one = |_| {
                let (at, rest) = b.split_first_chunk::<8>()?;
                *b = rest;
                Some((u64::from_le_bytes(*at), take(b)?.to_vec()))
            };
            (0..u64::from_le_bytes(*n)).map(one).collect::<Option<Vec<_>>>()
        };
        let (jumps, undo) = (list()?, list()?);
        Some(Journal { stamp, key, base: base.lines().map(Into::into).collect(), special, jumps, undo, length })
    }
}

fn stamp(exe: &Path) -> Result<String> {
    let m = std::fs::metadata(exe).map_err(|e| e.to_string())?;
    // Nothing is synced to the disk, so after the machine has stopped the journal may be there without all that
    // it tells of.
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|e| e.to_string())?;
    Ok(format!("{} {} {} {} {} {}", m.len(), m.mtime(), m.mtime_nsec(), m.ino(), m.dev(), boot.trim()))
}

fn identity(object: &Path) -> Result<String> {
    let m = std::fs::metadata(object).map_err(|e| format!("{}: {e}", object.display()))?;
    Ok(if m.len() <= BY_CONTENT {
        crate::blake3::hash(&std::fs::read(object).map_err(|e| e.to_string())?).to_string()
    } else {
        format!("{} {} {} {} {}", m.len(), m.mtime(), m.mtime_nsec(), m.ino(), m.dev())
    })
}

/// The arguments of the linker, and the files that they stand for.
fn key(link: &[String]) -> String {
    let about = |p: &Path| std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| (m.len(), m.mtime(), m.mtime_nsec()));
    let mut all = String::new();
    let (mut libraries, mut folders, mut seen) = (HashSet::new(), vec![], HashSet::new());
    // Every crate names the folders of all others that it uses: each is there a thousand times.
    for l in link.iter().filter(|l| seen.insert(l.as_str())) {
        all += l;
        match l.strip_prefix("-L") {
            Some(d) => folders.push(d),
            None => all += &format!(" {:?}", about(Path::new(l))),
        }
        all.push('\n');
        libraries.extend(l.strip_prefix("-l").into_iter().flat_map(|n| [format!("lib{n}.a"), format!("lib{n}.so")]));
    }
    for d in folders {
        let inside = std::fs::read_dir(d).into_iter().flatten().flatten();
        let mut found: Vec<PathBuf> = inside.filter(|e| e.file_name().to_str().is_some_and(|n| libraries.contains(n))).map(|e| e.path()).collect();
        found.sort();
        for f in found {
            all += &format!("{} {:?}\n", f.display(), about(&f));
        }
    }
    all
}

/// After a link with the reserve: notes what the program is made of. `jumps` are those that it got.
pub fn start(exe: &Path, of: &Inputs, jumps: Vec<(u64, Vec<u8>)>) {
    let note = || -> Result<()> {
        let data = std::fs::read(of.fresh).map_err(|e| e.to_string())?;
        let special = Object::read(&data)?.special();
        let base = of.objects.iter().map(|o| identity(o)).collect::<Result<_>>()?;
        let length = std::fs::metadata(exe).map_err(|e| e.to_string())?.len();
        keep_a_name(exe)?;
        Journal { stamp: stamp(exe)?, key: key(of.link), base, special, jumps, undo: vec![], length }.write(exe)
    };
    // Without a journal the next build links, too.
    if note().is_err() {
        forget(exe);
    }
}

fn number(b: &[u8], at: usize, n: usize) -> u64 {
    let mut x = [0; 8];
    if let Some(from) = b.get(at..at + n) {
        x[..n].copy_from_slice(from);
    }
    u64::from_le_bytes(x)
}
fn name_at(strings: &[u8], at: u64) -> &[u8] {
    let from = strings.get(at as usize..).unwrap_or_default();
    &from[..from.iter().position(|&c| c == 0).unwrap_or(from.len())]
}

#[derive(Clone, Copy)]
struct Section {
    name: u64,
    kind: u64,
    flags: u64,
    at: u64,
    offset: u64,
    size: u64,
    link: u64,
    info: u64,
    align: u64,
}
fn section(s: &[u8]) -> Section {
    let n = |at, len| number(s, at, len);
    Section { name: n(0, 4), kind: n(4, 4), flags: n(8, 8), at: n(16, 8), offset: n(24, 8), size: n(32, 8), link: n(40, 4), info: n(44, 4), align: n(48, 8) }
}
const WRITE: u64 = 1;
const ALLOC: u64 = 2;
const EXEC: u64 = 4;
const TLS: u64 = 0x400;

struct Symbol<'a> {
    name: &'a [u8],
    bind: u8,
    kind: u8,
    hidden: bool,
    section: usize,
    value: u64,
    size: u64,
}
fn symbol<'a>(s: &[u8], strings: &'a [u8]) -> Symbol<'a> {
    Symbol {
        name: name_at(strings, number(s, 0, 4)),
        bind: s[4] >> 4,
        kind: s[4] & 15,
        hidden: s[5] & 3 == 2,
        section: number(s, 6, 2) as usize,
        value: number(s, 8, 8),
        size: number(s, 16, 8),
    }
}
const LOCAL: u8 = 0;
const WEAK: u8 = 2;

/// The symbol of a function that was made again.
fn is_new_version(name: &[u8]) -> bool {
    name.strip_prefix(b"ftl.r").is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
}

/// A relocatable object.
struct Object<'a> {
    data: &'a [u8],
    sections: Vec<Section>,
    names: &'a [u8],
    symbols: Vec<Symbol<'a>>,
    /// By section: offset, type, symbol, addend.
    relocs: Vec<Vec<(u64, u32, usize, i64)>>,
}

impl<'a> Object<'a> {
    fn read(data: &'a [u8]) -> Result<Object<'a>> {
        let bad = || "an object is not as expected".to_string();
        let part = |at: u64, n: u64| data.get(at as usize..at.checked_add(n)? as usize);
        if data.len() < 64 || &data[..6] != b"\x7fELF\x02\x01" {
            return Err(bad());
        }
        let count = number(data, 0x3c, 2);
        let headers = part(number(data, 0x28, 8), 64 * count).ok_or_else(bad)?;
        let sections: Vec<Section> = headers.as_chunks::<64>().0.iter().map(|h| section(h)).collect();
        let body = |s: &Section| part(s.offset, s.size).ok_or_else(bad);
        let names = body(sections.get(number(data, 0x3e, 2) as usize).ok_or_else(bad)?)?;
        let mut symbols = vec![];
        let mut relocs = vec![vec![]; sections.len()];
        for s in &sections {
            match s.kind {
                2 => {
                    let strings = body(sections.get(s.link as usize).ok_or_else(bad)?)?;
                    symbols = body(s)?.as_chunks::<24>().0.iter().map(|x| symbol(x, strings)).collect();
                }
                4 => {
                    let one = |r: &[u8]| (number(r, 0, 8), number(r, 8, 4) as u32, number(r, 12, 4) as usize, number(r, 16, 8) as i64);
                    *relocs.get_mut(s.info as usize).ok_or_else(bad)? = body(s)?.as_chunks::<24>().0.iter().map(|r| one(r)).collect();
                }
                // Relocations without addends, and groups of sections.
                9 | 17 => return Err("an object has sections that are not handled".into()),
                _ => {}
            }
        }
        for s in sections.iter().filter(|s| s.flags & ALLOC != 0 && s.kind != 8) {
            body(s)?;
        }
        Ok(Object { data, sections, names, symbols, relocs })
    }
    fn name(&self, s: &Section) -> &'a [u8] {
        name_at(self.names, s.name)
    }
    fn bytes(&self, s: &Section) -> &'a [u8] {
        if s.kind == 8 { &[] } else { &self.data[s.offset as usize..][..s.size as usize] }
    }
    /// Whether only what refers to its symbols sees a section, so that it can be anywhere.
    fn is_usual(&self, s: &Section) -> bool {
        const USUAL: [&[u8]; 8] = [b".text", b".rodata", b".data", b".data.rel.ro", b".bss", b".eh_frame", b".gcc_except_table", b".tbss"];
        let name = self.name(s);
        USUAL.contains(&name) || name == b".tdata"
    }
    /// The symbols in the other sections, as those that run at the start.
    fn special(&self) -> String {
        let mut all: Vec<String> = self
            .symbols
            .iter()
            .filter(|s| self.sections.get(s.section).is_some_and(|x| x.flags & ALLOC != 0 && !self.is_usual(x)) && s.kind != 3)
            .map(|s| format!("{} {}", String::from_utf8_lossy(self.name(&self.sections[s.section])), String::from_utf8_lossy(s.name)))
            .collect();
        all.sort();
        all.join(";")
    }
}

/// The linked program.
struct Program {
    file: File,
    header: Vec<u8>,
    segments: Vec<u8>,
    sections: Vec<Section>,
    names: Vec<u8>,
    length: u64,
}

impl Program {
    fn read_at(&self, at: u64, n: u64) -> Result<Vec<u8>> {
        if at.checked_add(n).is_none_or(|end| end > self.length) {
            return Err("the program is cut off".into());
        }
        let mut b = vec![0; n as usize];
        self.file.read_exact_at(&mut b, at).map_err(|e| e.to_string())?;
        Ok(b)
    }
    fn read(file: File) -> Result<Program> {
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        let mut p = Program { file, header: vec![], segments: vec![], sections: vec![], names: vec![], length };
        p.header = p.read_at(0, 64)?;
        if &p.header[..6] != b"\x7fELF\x02\x01" {
            return Err("it is not a program for x86-64".into());
        }
        p.segments = p.read_at(number(&p.header, 0x20, 8), 56 * number(&p.header, 0x38, 2))?;
        p.sections = p.read_at(number(&p.header, 0x28, 8), 64 * number(&p.header, 0x3c, 2))?.as_chunks::<64>().0.iter().map(|h| section(h)).collect();
        let names = *p.sections.get(number(&p.header, 0x3e, 2) as usize).ok_or("it has no names")?;
        p.names = p.read_at(names.offset, names.size)?;
        Ok(p)
    }
    fn find(&self, name: &str) -> Result<(usize, Section)> {
        let found = self.sections.iter().enumerate().find(|s| name_at(&self.names, s.1.name) == name.as_bytes());
        found.map(|(k, s)| (k, *s)).ok_or_else(|| format!("the program has no `{name}`"))
    }
    fn body(&self, s: &Section) -> Result<Vec<u8>> {
        self.read_at(s.offset, s.size)
    }
    /// Where in the file the loader gets these bytes from; `None` for what it only fills with zeros.
    fn in_file(&self, at: u64, n: u64) -> Option<u64> {
        self.segments.as_chunks::<56>().0.iter().find_map(|p| {
            let (start, length) = (number(p, 16, 8), number(p, 32, 8));
            (number(p, 0, 4) == 1 && at >= start && at - start + n <= length).then(|| number(p, 8, 8) + (at - start))
        })
    }
}

/// A symbol of the program that the new objects ask for.
#[derive(Clone, Copy)]
struct Known {
    at: u64,
    size: u64,
    kind: u8,
    bind: u8,
}

/// Room in a part of the reserve.
struct Room {
    at: u64,
    offset: u64,
    size: u64,
    used: u64,
    bytes: Vec<u8>,
}
impl Room {
    fn new(s: Section, size: u64) -> Result<Room> {
        if s.size < size {
            return Err("the reserve is not as expected".into());
        }
        Ok(Room { at: s.at, offset: s.offset, size, used: 0, bytes: vec![] })
    }
    /// Where `n` bytes go, as far from the start of the reserve as before.
    fn take(&mut self, n: u64, align: u64) -> Result<u64> {
        let at = (self.at + self.used).checked_next_multiple_of(align.max(1)).ok_or("too large")? - self.at;
        if at.checked_add(n).is_none_or(|end| end > self.size) {
            return Err("the reserve is full".into());
        }
        self.used = at + n;
        self.bytes.resize(self.used as usize, 0);
        Ok(self.at + at)
    }
    fn set(&mut self, at: u64, b: &[u8]) {
        self.bytes[(at - self.at) as usize..][..b.len()].copy_from_slice(b);
    }
}

/// What a relocation refers to.
#[derive(Clone, Copy)]
enum Target {
    /// In the program.
    At(u64),
    /// In a library that is loaded: the slot with its address.
    Loaded(u64),
    /// A variable of threads, from the pointer of the thread.
    Thread(i64),
}

struct Graft<'a> {
    program: &'a Program,
    known: HashMap<&'a [u8], Known>,
    /// By name: its number among the dynamic symbols, and a slot with its address.
    loaded: HashMap<Vec<u8>, (u64, u64)>,
    /// The relative relocations of the program, which are in order.
    relative: Vec<u8>,
    text: Room,
    rodata: Room,
    data: Room,
    /// Places in `relocations` that can be used.
    free: std::vec::IntoIter<usize>,
    /// The new ones: place in `.rela.dyn`, what it fills and with what.
    addresses: Vec<(usize, u64, u64)>,
    slots: HashMap<u64, u64>,
    stubs: HashMap<u64, u64>,
    /// For each new object, where its sections go.
    places: Vec<Vec<Option<u64>>>,
    /// Data that the program has and that stays where it is, by object and symbol.
    reused: HashSet<(usize, usize)>,
}

/// TLS offsets from the pointer of the thread.
struct Threads {
    size: u64,
    /// How much of it is in the file.
    given: u64,
    at: u64,
    align: u64,
}
impl Threads {
    fn of(&self, value: u64) -> i64 {
        value as i64 - self.size as i64 - (self.at.wrapping_add(self.size).wrapping_neg() & (self.align.max(1) - 1)) as i64
    }
}

impl<'a> Graft<'a> {
    fn address(&mut self, at: u64, to: u64) -> Result<()> {
        let k = self.free.next().ok_or("the reserve has no more addresses")?;
        self.addresses.push((k, at, to));
        Ok(())
    }
    /// A slot that the loader fills with this address.
    fn slot(&mut self, to: u64) -> Result<u64> {
        if let Some(&s) = self.slots.get(&to) {
            return Ok(s);
        }
        let at = self.data.take(8, 8)?;
        self.data.set(at, &to.to_le_bytes());
        self.address(at, to)?;
        self.slots.insert(to, at);
        Ok(at)
    }
    /// A function that jumps to the one in a slot.
    fn stub(&mut self, slot: u64) -> Result<u64> {
        if let Some(&s) = self.stubs.get(&slot) {
            return Ok(s);
        }
        let at = self.text.take(6, 16)?;
        let mut code = [0xff, 0x25, 0, 0, 0, 0];
        code[2..].copy_from_slice(&near(slot, at + 6)?);
        self.text.set(at, &code);
        self.stubs.insert(slot, at);
        Ok(at)
    }
    /// The relative relocations that fill `n` bytes from `at`: place and value.
    fn filled(&self, at: u64, n: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        let count = self.relative.len() / 24;
        let (mut low, mut high) = (0, count);
        while low < high {
            let mid = (low + high) / 2;
            if number(&self.relative, 24 * mid, 8) < at { low = mid + 1 } else { high = mid }
        }
        (low..count).map(|k| (number(&self.relative, 24 * k, 8), number(&self.relative, 24 * k + 16, 8))).take_while(move |r| r.0 < at + n)
    }
}

/// The four bytes from `end` to `to`.
fn near(to: u64, end: u64) -> Result<[u8; 4]> {
    i32::try_from(to.wrapping_sub(end) as i64).map(i32::to_le_bytes).map_err(|_| "something is too far away".into())
}

struct Linker<'a, 'g> {
    g: &'g mut Graft<'a>,
    objects: &'g [Object<'g>],
    /// Symbols that the new objects define for each other: object and number.
    defined: HashMap<&'g [u8], (usize, usize)>,
    threads: Threads,
}

impl Linker<'_, '_> {
    /// Where the bytes of a symbol of a new object are written.
    fn place(&self, o: usize, s: &Symbol) -> Result<u64> {
        let start = self.g.places[o].get(s.section).copied().flatten();
        start.map(|p| p + s.value).ok_or_else(|| format!("`{}` has no place", String::from_utf8_lossy(s.name)))
    }

    /// Where a symbol of a new object is.
    fn target(&self, o: usize, k: usize) -> Result<Target> {
        let s = self.objects[o].symbols.get(k).ok_or("an object is not as expected")?;
        let lost = || format!("`{}` is not in the program", String::from_utf8_lossy(s.name));
        if s.section == 0 {
            if let Some(&(o, k)) = self.defined.get(s.name) {
                return self.target(o, k);
            }
            if let Some(n) = self.g.known.get(s.name) {
                return Ok(if n.kind == 6 { Target::Thread(self.threads.of(n.at)) } else { Target::At(n.at) });
            }
            return self.g.loaded.get(s.name).map(|&(_, slot)| Target::Loaded(slot)).ok_or_else(lost);
        }
        // What the program has by this name stays where it is: code gets a jump there, data is the same.
        if s.bind != LOCAL
            && let Some(n) = self.g.known.get(s.name)
        {
            let section = self.objects[o].sections.get(s.section).ok_or("an object is not as expected")?;
            if section.flags & TLS != 0 {
                return Ok(Target::Thread(self.threads.of(n.at)));
            }
            if section.flags & EXEC != 0 || self.g.reused.contains(&(o, k)) {
                return Ok(Target::At(n.at));
            }
        }
        Ok(Target::At(self.place(o, s)?))
    }

    /// Applies the relocations of a section, whose `bytes` are those from `from` on, to where they are at `at`.
    /// Without `keep`, what would have to be written elsewhere is an error.
    fn relocate(&mut self, o: usize, section: usize, from: u64, bytes: &mut [u8], at: u64, keep: bool) -> Result<Vec<(u64, u64)>> {
        let unwind = self.objects[o].name(&self.objects[o].sections[section]) == b".eh_frame";
        let relocs = &self.objects[o].relocs[section];
        let end = from + bytes.len() as u64;
        let mut absolute = vec![];
        let mut skip = None;
        for &(offset, kind, sym, addend) in relocs.iter().filter(|r| r.0 >= from && r.0 < end) {
            if skip == Some(offset) {
                continue;
            }
            let k = (offset - from) as usize;
            let width = if kind == 1 { 8 } else { 4 };
            if k + width > bytes.len() {
                return Err("a relocation is cut off".into());
            }
            let place = at + k as u64;
            // Unwind tables describe the code that is written here, also where others call an older one by its name.
            let object = &self.objects[o];
            let own = (unwind && object.symbols.get(sym).is_some_and(|s| s.section != 0)).then(|| self.place(o, &object.symbols[sym])).transpose()?;
            let target = match own {
                Some(at) => Target::At(at),
                None => self.target(o, sym)?,
            };
            let plus = |a: u64| a.wrapping_add(addend as u64);
            match (kind, target) {
                (1, Target::At(a)) => {
                    bytes[k..k + 8].copy_from_slice(&plus(a).to_le_bytes());
                    absolute.push((place, plus(a)));
                }
                (2 | 4, Target::At(a)) => bytes[k..k + 4].copy_from_slice(&near(plus(a), place)?),
                (2 | 4, Target::Loaded(slot)) if keep => {
                    let stub = self.g.stub(slot)?;
                    bytes[k..k + 4].copy_from_slice(&near(plus(stub), place)?);
                }
                (9 | 41 | 42, Target::Loaded(slot)) => bytes[k..k + 4].copy_from_slice(&near(plus(slot), place)?),
                (9 | 41 | 42, Target::At(a)) => {
                    // As the linker does: what only reads the address from the slot does not need the slot.
                    let code = if kind != 9 && k >= 2 && addend == -4 { [bytes[k - 2], bytes[k - 1]] } else { [0, 0] };
                    if code[0] == 0x8b {
                        bytes[k - 2] = 0x8d;
                        bytes[k..k + 4].copy_from_slice(&near(plus(a), place)?);
                    } else if code == [0xff, 0x15] {
                        bytes[k - 2..k].copy_from_slice(&[0x67, 0xe8]);
                        bytes[k..k + 4].copy_from_slice(&near(plus(a), place)?);
                    } else if keep {
                        let slot = self.g.slot(a)?;
                        bytes[k..k + 4].copy_from_slice(&near(plus(slot), place)?);
                    } else {
                        return Err("a slot is needed".into());
                    }
                }
                (19, Target::Thread(t)) => {
                    // `lea x@tlsgd(%rip), %rdi; call __tls_get_addr` to the offset from the thread pointer.
                    let whole =
                        k >= 4 && k + 12 <= bytes.len() && bytes[k - 4..k] == [0x66, 0x48, 0x8d, 0x3d] && bytes[k + 4..k + 8] == [0x66, 0x66, 0x48, 0xe8];
                    if !whole {
                        return Err("a variable of threads is not used as expected".into());
                    }
                    let t = i32::try_from(t).map_err(|_| "too large")?;
                    bytes[k - 4..k + 12].copy_from_slice(&[0x64, 0x48, 0x8b, 0x04, 0x25, 0, 0, 0, 0, 0x48, 0x8d, 0x80, 0, 0, 0, 0]);
                    bytes[k + 8..k + 12].copy_from_slice(&t.to_le_bytes());
                    skip = Some(offset + 8);
                }
                _ => return Err(format!("a relocation of type {kind} is not handled")),
            }
        }
        Ok(absolute)
    }

    /// Whether the program has at `n` what this symbol of a new object would be.
    fn is_same(&mut self, o: usize, k: usize, n: Known) -> Result<bool> {
        let s = &self.objects[o].symbols[k];
        let (section, value, size) = (s.section, s.value, s.size);
        let x = self.objects[o].sections[section];
        if size != n.size {
            return Ok(false);
        }
        let all = self.objects[o].bytes(&x);
        let mut new =
            if x.kind == 8 { vec![0; size as usize] } else { all.get(value as usize..(value + size) as usize).ok_or("a symbol is cut off")?.to_vec() };
        let is_thread = x.flags & TLS != 0;
        let at = if is_thread { self.threads.at + n.at } else { n.at };
        let absolute = match self.relocate(o, section, value, &mut new, at, false) {
            Ok(a) => a,
            Err(_) => return Ok(false),
        };
        // What the program only fills with zeros is not in the file.
        let was = match self.g.program.in_file(at, size) {
            Some(offset) if !is_thread || n.at < self.threads.given => self.g.program.read_at(offset, size)?,
            _ => vec![0; size as usize],
        };
        let filled: Vec<(u64, u64)> = self.g.filled(at, size).collect();
        let mut wanted = absolute.clone();
        wanted.sort();
        if filled != wanted {
            return Ok(false);
        }
        let is_filled = |k: usize| absolute.iter().any(|a| (a.0 - at..a.0 - at + 8).contains(&(k as u64)));
        Ok(new.iter().zip(&was).enumerate().all(|(k, (a, b))| a == b || is_filled(k)))
    }
}

/// Writes these new objects and jumps into the program at `exe`, which was linked from `of`.
pub fn graft(exe: &Path, of: &Inputs, jumps: &[Jump]) -> Result<()> {
    let mut journal = Journal::read(exe).ok_or("there is no journal")?;
    if !exe.exists() {
        std::fs::hard_link(second_name(exe), exe).map_err(|e| format!("the program is gone: {e}"))?;
    }
    if journal.stamp != stamp(exe)? {
        return Err("the program is not what it was".into());
    }
    if journal.key != key(of.link) {
        return Err("it is linked in another way".into());
    }
    // All that the program was linked from has to be there still.
    let mut base: Vec<Option<&String>> = journal.base.iter().map(Some).collect();
    let mut new = vec![of.fresh.to_path_buf()];
    for o in of.objects {
        let id = identity(o)?;
        match base.iter_mut().find(|b| b.is_some_and(|b| *b == id)) {
            Some(b) => *b = None,
            None => {
                let name = o.to_string_lossy();
                if name.ends_with(".asm.o") || name.ends_with(".global.o") {
                    return Err("assembly is not what it was".into());
                }
                new.push(o.clone());
            }
        }
    }
    if base.iter().any(Option::is_some) {
        return Err("an object of the program is gone".into());
    }
    let data: Vec<Vec<u8>> = new.iter().map(|p| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))).collect::<Result<_>>()?;
    let objects: Vec<Object> = data.iter().map(|d| Object::read(d)).collect::<Result<_>>()?;
    if objects[0].special() != journal.special {
        return Err("what runs at the start is not what it was".into());
    }

    // A program that runs cannot be written: a copy of it gets its name then.
    let opened = |p: &Path| File::options().read(true).write(true).open(p);
    let (file, copy) = match opened(exe) {
        Ok(f) => (f, None),
        Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
            let copy = exe.with_extension("grafting");
            let _ = std::fs::remove_file(&copy);
            std::fs::copy(exe, &copy).map_err(|e| e.to_string())?;
            (opened(&copy).map_err(|e| e.to_string())?, Some(copy))
        }
        Err(e) => return Err(e.to_string()),
    };
    // From here on the program is not what a journal says, until there is one again.
    std::fs::remove_file(self::journal(exe)).map_err(|e| e.to_string())?;
    let die = std::env::var_os("FTLR_GRAFT").is_some_and(|v| v == "die");
    for (at, was) in journal.undo.iter().rev() {
        file.write_all_at(was, *at).map_err(|e| e.to_string())?;
    }
    file.set_len(journal.length).map_err(|e| e.to_string())?;

    let program = Program::read(file)?;
    let writes = plan(&program, &objects, jumps, &journal.jumps);
    let writes = match writes {
        Ok(w) => w,
        Err(e) => {
            if let Some(copy) = copy {
                let _ = std::fs::remove_file(copy);
            }
            return Err(e);
        }
    };
    let mut undo = Vec::with_capacity(writes.len());
    let mut length = journal.length;
    for (k, (at, bytes)) in writes.iter().enumerate() {
        if die && k == writes.len() / 2 {
            // For tests: as if the build were stopped here.
            std::process::exit(9);
        }
        let mut was = vec![0; (length.saturating_sub(*at) as usize).min(bytes.len())];
        program.file.read_exact_at(&mut was, *at).map_err(|e| e.to_string())?;
        program.file.write_all_at(bytes, *at).map_err(|e| e.to_string())?;
        length = length.max(at + bytes.len() as u64);
        undo.push((*at, was));
    }
    // The time of a file does not change with every write, but it has to now.
    program.file.set_modified(std::time::SystemTime::now()).map_err(|e| e.to_string())?;
    drop(program);
    if let Some(copy) = copy {
        std::fs::rename(copy, exe).map_err(|e| e.to_string())?;
        keep_a_name(exe)?;
    }
    journal.undo = undo;
    journal.stamp = stamp(exe)?;
    journal.write(exe)
}

/// All that has to be written, with the program as it was linked.
fn plan(program: &Program, objects: &[Object], jumps: &[Jump], old_jumps: &[(u64, Vec<u8>)]) -> Result<Vec<(u64, Vec<u8>)>> {
    let (text_index, text) = program.find(".ftlr.text")?;
    let rodata = program.find(".ftlr.rodata")?.1;
    let data = program.find(".ftlr.data")?.1;
    let table = program.find(".ftlr.table")?.1;
    let symbols = program.find(".symtab")?.1;
    let (strings_index, strings) = program.find(".strtab")?;
    let search = program.find(".eh_frame_hdr")?.1;
    let relocations = program.find(".rela.dyn")?.1;

    // The symbols that are asked for.
    let mut wanted: HashSet<&[u8]> = HashSet::new();
    for o in objects {
        wanted.extend(o.symbols.iter().filter(|s| s.bind != LOCAL && !s.name.is_empty()).map(|s| s.name));
    }
    wanted.extend(jumps.iter().flat_map(|j| [j.base.as_bytes(), j.new.as_bytes()]));
    let table_bytes = program.body(&symbols)?;
    let string_bytes = program.body(&strings)?;
    let mut known: HashMap<&[u8], Known> = HashMap::new();
    let mut twice = HashSet::new();
    let mut first_slot = None;
    // Most names begin with a letter that none of the wanted ones has there.
    let mut lengths = [false; 256];
    wanted.iter().for_each(|n| lengths[n.len().min(255)] = true);
    let mut wanted_first = [false; 256];
    wanted.iter().for_each(|n| wanted_first[n.first().copied().unwrap_or(0) as usize] = true);
    wanted_first[b'f' as usize] = true;
    for (k, s) in table_bytes.as_chunks::<24>().0.iter().enumerate() {
        let at = number(s, 0, 4) as usize;
        let section = number(s, 6, 2);
        if section == 0 || !wanted_first[string_bytes.get(at).copied().unwrap_or(0) as usize] {
            continue;
        }
        let s = symbol(s, &string_bytes);
        if first_slot.is_none() && s.name == b"ftlr.slot.0" {
            first_slot = Some(k);
        }
        if !lengths[s.name.len().min(255)] || s.bind == LOCAL && !s.hidden {
            continue;
        }
        if let Some((&name, _)) = wanted.get(s.name).map(|n| (n, ())) {
            let new = Known { at: s.value, size: s.size, kind: s.kind, bind: s.bind };
            match known.get(name) {
                Some(old) if old.at != new.at && (old.bind == WEAK) == (new.bind == WEAK) => _ = twice.insert(name),
                Some(old) if old.bind != WEAK => {}
                _ => _ = known.insert(name, new),
            }
        }
    }
    if let Some(n) = twice.iter().next() {
        return Err(format!("`{}` is there twice", String::from_utf8_lossy(n)));
    }
    let first_slot = first_slot.ok_or("the program has no names to give")?;
    let slot_names = table_bytes.get(24 * first_slot..24 * (first_slot + FUNCTIONS as usize)).ok_or("the program has too few names to give")?;
    if number(slot_names, slot_names.len() - 24 + 8, 8) != number(slot_names, 8, 8) {
        return Err("the program has too few names to give".into());
    }

    // Functions of libraries that are loaded, by the slot that the loader fills.
    let mut loaded = HashMap::new();
    let dynamic = program.body(&program.find(".dynsym")?.1)?;
    let dynamic_names = program.body(&program.find(".dynstr")?.1)?;
    let mut relative = program.body(&relocations)?;
    let plt = program.find(".rela.plt").map_or(Ok(vec![]), |s| program.body(&s.1))?;
    for r in relative.as_chunks::<24>().0.iter().chain(plt.as_chunks::<24>().0.iter()) {
        if matches!(number(r, 8, 4), 6 | 7) {
            let s = number(r, 12, 4) as usize;
            let Some(s) = dynamic.get(24 * s..24 * s + 24) else { continue };
            let name = name_at(&dynamic_names, number(s, 0, 4));
            // There may be two slots for a function. Two symbols of one name are two versions of it, and only the
            // linker knows which one is meant.
            if wanted.contains(name) {
                let symbol = number(r, 12, 4);
                let (first, _) = *loaded.entry(name.to_vec()).or_insert((symbol, number(r, 0, 8)));
                if first != symbol && !known.contains_key(name) {
                    return Err(format!("`{}` is there in two versions", String::from_utf8_lossy(name)));
                }
            }
        }
    }
    let of_table = table.at..table.at + 8 * ADDRESSES;
    let free: Vec<usize> =
        (0..relative.len() / 24).filter(|&k| of_table.contains(&number(&relative, 24 * k, 8)) && number(&relative, 24 * k + 8, 8) == 8).collect();
    // The relative ones come first.
    let count = relative.as_chunks::<24>().0.iter().position(|r| number(r, 8, 4) != 8).unwrap_or(relative.len() / 24);
    if free.len() != ADDRESSES as usize || free.last().is_some_and(|&k| k >= count) {
        return Err("the reserve is not as expected".into());
    }
    relative.truncate(24 * count);
    let threads = program.segments.as_chunks::<56>().0.iter().find(|p| number(*p, 0, 4) == 7);
    let threads = threads.map_or(Threads { size: 0, given: 0, at: 0, align: 1 }, |p| Threads {
        at: number(p, 16, 8),
        given: number(p, 32, 8),
        size: number(p, 40, 8),
        align: number(p, 48, 8),
    });

    let mut g = Graft {
        program,
        known,
        loaded,
        relative,
        text: Room::new(text, TEXT)?,
        rodata: Room::new(rodata, RODATA)?,
        data: Room::new(data, DATA)?,
        free: free.into_iter(),
        addresses: vec![],
        slots: HashMap::new(),
        stubs: HashMap::new(),
        places: vec![],
        reused: HashSet::new(),
    };
    let mut l = Linker { g: &mut g, objects, defined: HashMap::new(), threads };

    // Where the sections go.
    for (o, object) in objects.iter().enumerate() {
        let mut places = vec![None; object.sections.len()];
        for (k, s) in object.sections.iter().enumerate() {
            if s.flags & ALLOC == 0 || s.flags & TLS != 0 || !object.is_usual(s) {
                continue;
            }
            let room = if s.flags & EXEC != 0 {
                &mut l.g.text
            } else if s.flags & WRITE != 0 || object.relocs[k].iter().any(|r| r.1 == 1) {
                &mut l.g.data
            } else {
                &mut l.g.rodata
            };
            // A record of length zero would end the frames of an object.
            places[k] = Some(room.take(s.size, s.align)?);
        }
        l.g.places.push(places);
        for (k, s) in object.symbols.iter().enumerate() {
            if s.section != 0 && s.bind != LOCAL && !s.name.is_empty() && (s.bind != WEAK || !l.defined.contains_key(s.name)) {
                l.defined.insert(s.name, (o, k));
            }
        }
    }

    // Data that the program has by name stays if it is the same. What refers to other data that is not, may
    // differ for that reason, so this is repeated until it holds.
    let mut shared = vec![];
    for (o, object) in objects.iter().enumerate() {
        for (k, s) in object.symbols.iter().enumerate() {
            if let Some(x) = object.sections.get(s.section).filter(|x| s.section != 0 && s.bind != LOCAL && x.flags & ALLOC != 0)
                && x.flags & EXEC == 0
                && let Some(&n) = l.g.known.get(s.name)
            {
                shared.push((o, k, n));
                l.g.reused.insert((o, k));
            }
        }
    }
    loop {
        let mut changed = false;
        for &(o, k, n) in &shared {
            if l.g.reused.contains(&(o, k)) && !l.is_same(o, k, n)? {
                let name = objects[o].symbols[k].name;
                if !is_new_version(name) {
                    return Err(format!("`{}` is not what it was", String::from_utf8_lossy(name)));
                }
                l.g.reused.remove(&(o, k));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // What is in other sections has to be in the program already.
    for (o, object) in objects.iter().enumerate() {
        for (k, x) in object.sections.iter().enumerate() {
            if x.flags & ALLOC == 0 || object.is_usual(x) && x.flags & TLS == 0 {
                continue;
            }
            let mut ranges: Vec<(u64, u64)> =
                object.symbols.iter().enumerate().filter(|s| s.1.section == k && l.g.reused.contains(&(o, s.0))).map(|s| (s.1.value, s.1.size)).collect();
            ranges.sort();
            let end = ranges.iter().try_fold(0, |end, r| (r.0 <= end).then(|| end.max(r.0 + r.1)));
            if end.is_none_or(|end| end < x.size) {
                return Err(format!("`{}` has something new", String::from_utf8_lossy(object.name(x))));
            }
        }
    }

    // The contents, and the unwind entries.
    let mut entries = vec![];
    for (o, object) in objects.iter().enumerate() {
        for (k, s) in object.sections.iter().enumerate() {
            let Some(at) = l.g.places[o][k] else { continue };
            let mut bytes = object.bytes(s).to_vec();
            bytes.resize(s.size as usize, 0);
            for (place, value) in l.relocate(o, k, 0, &mut bytes, at, true)? {
                l.g.address(place, value)?;
            }
            if object.name(s) == b".eh_frame" {
                let mut from = 0;
                while from + 16 <= bytes.len() {
                    let length = number(&bytes, from, 4) as usize;
                    if length == 0 || length == 0xffff_ffff {
                        return Err("unwind tables are not as expected".into());
                    }
                    // Not a common entry: its code begins that far from the field that says so.
                    if number(&bytes, from + 4, 4) != 0 {
                        let start = (at + from as u64 + 8).wrapping_add(number(&bytes, from + 8, 4) as u32 as i32 as i64 as u64);
                        entries.push((start, at + from as u64));
                    }
                    from += 4 + length;
                }
            }
            let room = if s.flags & EXEC != 0 {
                &mut l.g.text
            } else if at >= l.g.data.at && at < l.g.data.at + l.g.data.size {
                &mut l.g.data
            } else {
                &mut l.g.rodata
            };
            room.set(at, &bytes);
        }
    }
    entries.sort();

    let mut writes: Vec<(u64, Vec<u8>)> = vec![];
    // Jumps that the link got and that this build does not ask for are taken back.
    writes.extend(old_jumps.iter().cloned());
    let jump_to = |from: u64, to: u64| -> Result<(u64, Vec<u8>)> {
        let mut code = vec![0xe9];
        code.extend(near(to, from.wrapping_add(5))?);
        Ok((program.in_file(from, 5).ok_or("a function is not in the program")?, code))
    };
    // Where a new version of a function is, and from where: its name is that of the old one.
    let mut old_names: HashMap<u64, u64> = HashMap::new();
    for j in jumps {
        // Both may be in an object that is written by this build.
        let address = |n: &str| match l.defined.get(n.as_bytes()) {
            Some(&(o, k)) => l.place(o, &objects[o].symbols[k]),
            None => l.g.known.get(n.as_bytes()).map(|k| k.at).ok_or_else(|| format!("`{n}` is not there")),
        };
        let from = address(&j.base)?.wrapping_add(j.at);
        let to = address(&j.new)?;
        writes.push(jump_to(from, to)?);
        old_names.insert(from, to);
    }
    // Code that the program has by name leads to the new one.
    for (o, object) in objects.iter().enumerate() {
        for s in &object.symbols {
            if s.section != 0
                && s.bind != LOCAL
                && s.bind != WEAK
                && object.sections.get(s.section).is_some_and(|x| x.flags & EXEC != 0)
                && let Some(n) = l.g.known.get(s.name)
            {
                let to = l.place(o, s)?;
                writes.push(jump_to(n.at, to)?);
                old_names.insert(n.at, to);
            }
        }
    }
    let old_names: HashMap<u64, u64> = old_names.into_iter().map(|(from, to)| (to, from)).collect();
    let mut name_of: HashMap<u64, u64> = HashMap::new();
    let asked: HashSet<u64> = old_names.values().copied().collect();
    for s in table_bytes.as_chunks::<24>().0 {
        let value = number(s, 8, 8);
        if s[4] & 15 == 2 && asked.contains(&value) {
            name_of.insert(value, number(s, 0, 4));
        }
    }

    // Names for backtraces.
    let mut functions: Vec<(u64, u64, &[u8])> = vec![];
    for (o, object) in objects.iter().enumerate() {
        for s in &object.symbols {
            if s.kind == 2 && object.sections.get(s.section).is_some_and(|x| x.flags & EXEC != 0) {
                let at = l.place(o, s)?;
                let old = old_names.get(&at).and_then(|from| name_of.get(from)).map(|&n| name_at(&string_bytes, n));
                functions.push((at, s.size, old.unwrap_or(s.name)));
            }
        }
    }
    functions.sort();
    if functions.len().max(entries.len()) > FUNCTIONS as usize {
        return Err("the reserve has no more room for functions".into());
    }
    let mut names = vec![];
    let mut slots = Vec::with_capacity(24 * functions.len());
    for (at, size, name) in &functions {
        let offset = u32::try_from(strings.size + names.len() as u64).map_err(|_| "too many names")?;
        names.extend_from_slice(name);
        names.push(0);
        slots.extend(offset.to_le_bytes());
        slots.extend([2, 0]);
        slots.extend((text_index as u16).to_le_bytes());
        slots.extend(at.to_le_bytes());
        slots.extend(size.to_le_bytes());
    }
    writes.push((symbols.offset + 24 * first_slot as u64, slots));
    // The names go to the end of the others, and the table of sections behind them.
    let table_at = number(&program.header, 0x28, 8);
    let count = program.sections.len() as u64;
    let end = strings.offset + strings.size;
    let is_last = program.sections.iter().all(|s| s.kind == 8 || s.offset <= strings.offset);
    if !is_last || table_at < end || table_at + 64 * count != program.length {
        return Err("the program does not end as expected".into());
    }
    let mut headers = program.read_at(table_at, 64 * count)?;
    headers[64 * strings_index + 32..][..8].copy_from_slice(&(strings.size + names.len() as u64).to_le_bytes());
    let table_now = (end + names.len() as u64).next_multiple_of(8);
    names.resize((table_now - end) as usize, 0);
    writes.push((end, names));
    writes.push((table_now, headers));
    writes.push((0x28, table_now.to_le_bytes().to_vec()));

    // The search table: the empty entries of the reserve are those for its end.
    let header = program.body(&search)?;
    if header.len() < 12 || header[..4] != [1, 0x1b, 0x03, 0x3b] {
        return Err("the search table of unwind entries is not as expected".into());
    }
    let count = number(&header, 8, 4) as usize;
    let relative_to = |a: u64| i32::try_from(a.wrapping_sub(search.at) as i64).map_err(|_| "something is too far away");
    let cases = relative_to(text.at + TEXT)?;
    let entry = |k: usize| number(&header, 12 + 8 * k, 4) as u32 as i32;
    let (mut low, mut high) = (0, count);
    while low < high {
        let mid = (low + high) / 2;
        if entry(mid) < cases { low = mid + 1 } else { high = mid }
    }
    let last = low + FUNCTIONS as usize - 1;
    if low >= count || last >= count || entry(low) != cases || i64::from(entry(last)) != i64::from(cases) + FUNCTIONS as i64 - 1 {
        return Err("the reserve has no entries in the search table".into());
    }
    let mut table = Vec::with_capacity(8 * entries.len());
    for (start, fde) in &entries {
        table.extend(relative_to(*start)?.to_le_bytes());
        table.extend(relative_to(*fde)?.to_le_bytes());
    }
    writes.push((search.offset + 12 + 8 * low as u64, table));

    for &(k, at, to) in &g.addresses {
        let mut r = Vec::with_capacity(24);
        r.extend(at.to_le_bytes());
        r.extend(8u64.to_le_bytes());
        r.extend(to.to_le_bytes());
        writes.push((relocations.offset + 24 * k as u64, r));
    }
    // Before the jumps, as some of them are written into these.
    writes.splice(0..0, [g.text, g.rodata, g.data].map(|room| (room.offset, room.bytes)));
    Ok(writes)
}
