//! COFF objects, for Windows. All functions of an object are in one `.text`: a program is written as a whole, or, for
//! kept builds, as one object with what is new and the ones of earlier builds, which are linked as they are. These
//! refer to each other from the starts of their sections, by symbols `ftl.<section>.<object>`, as on Linux.

use crate::elf::{self, Known, Names, SECTIONS, Wanted, compiled_all};
use crate::{Code, RelocKind, Target, pdata};
use ftl_ir::{Data, Def, Linkage, Module, Sym};
use object::write::{Object, Relocation, SectionId, StandardSection, Symbol, SymbolId, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope, pe};
use std::collections::HashMap;

/// The section of a program that has its jumps: pairs of the addresses of where one comes from and where it goes.
const JUMPS: &str = ".ftlrj";

struct Writer<'m> {
    m: &'m Module,
    names: &'m Names,
    wanted: Option<&'m Wanted<'m>>,
    obj: Object<'static>,
    ids: Vec<Option<SymbolId>>,
    libs: HashMap<&'static str, SymbolId>,
    sections: HashMap<String, SectionId>,
    /// The starts of sections in other objects.
    starts: HashMap<(u16, u8), SymbolId>,
}

pub fn write(m: &Module, wanted: Option<&Wanted>, names: &Names) -> Result<Object<'static>, String> {
    let ready: &[Option<Box<Code>>] = wanted.map_or(&[], |w| &w.parts.code);
    let all: Vec<u32>;
    let syms = match wanted {
        Some(w) => w.syms,
        None => {
            all = (0..m.syms.len() as u32).collect();
            &all
        }
    };
    let obj = Object::new(BinaryFormat::Coff, Architecture::X86_64, Endianness::Little);
    let (ids, libs, sections, starts) = (vec![None; m.syms.len()], HashMap::new(), HashMap::new(), HashMap::new());
    let mut w = Writer { m, names, wanted, obj, ids, libs, sections, starts };
    let name = wanted.and_then(|w| w.name);
    if let Some(name) = name {
        for (k, s) in SECTIONS.into_iter().enumerate() {
            let section = w.obj.section_id(s);
            let here = SymbolSection::Section(section);
            w.obj.add_symbol(Symbol { section: here, ..elf::outside(elf::start_of(name, k as u8), SymbolKind::Data, false) });
        }
    }
    // What is said about these to others has to be right.
    let known = wanted.filter(|w| w.name.is_some()).map(|w| elf::places(m, w.parts, syms)).transpose()?.unwrap_or_default();
    let mut known = known.into_iter();
    let mut check = |k: u32, at: u64| match known.next() {
        Some((of, p)) if of != k || !p.is_at(at) => Err(format!("{} is at {at} and not at {p:?}", m.syms[k as usize].name)),
        _ => Ok(()),
    };
    let have = |k: u32| ready.get(k as usize).and_then(Option::as_deref);
    let todo: Vec<usize> = syms.iter().filter(|&&k| m.syms[k as usize].def.is_function() && have(k).is_none()).map(|&k| k as usize).collect();
    let mut made = compiled_all(m, &todo).into_iter();

    let (mut pdata, mut xdata) = (vec![], vec![]);
    // Where in `.pdata` is an address in `.text`, in `.xdata`, or of the personality function.
    let (mut in_text, mut in_xdata, mut personality) = (vec![], vec![], vec![]);
    // Where each function in `.text` is, and calls of functions, which may come later.
    let (mut places, mut later) = (vec![None; m.syms.len()], vec![]);
    let mut is_here = vec![false; m.syms.len()];
    syms.iter().for_each(|&k| is_here[k as usize] = true);
    for &k in syms {
        let s = &m.syms[k as usize];
        match &s.def {
            Def::None | Def::Same(_) => {}
            Def::Data(d) => {
                let at = w.data(Sym(k), d)?;
                check(k, at)?;
            }
            Def::Func(_) | Def::Packed(_) => {
                let new;
                let code = match have(k) {
                    Some(c) => c,
                    None => {
                        new = made.next().ok_or("a function without code")?;
                        &new
                    }
                };
                let section = match &s.section {
                    Some(n) => w.section(n, SectionKind::Text),
                    None => w.obj.section_id(StandardSection::Text),
                };
                let id = w.id(Sym(k));
                let at = w.obj.add_symbol_data(id, section, &code.bytes, 16);
                check(k, at)?;
                let at = u32::try_from(at).map_err(|_| "the program is too large")?;
                if s.section.is_none() && s.linkage != Linkage::Weak {
                    places[k as usize] = Some(at);
                }
                for r in &code.relocs {
                    if let (None, RelocKind::Call | RelocKind::Pc32, Target::Sym(to)) = (&s.section, r.kind, r.target)
                        && let to = m.real(to)
                        && is_here[to.idx()]
                        && m.syms[to.idx()].def.is_function()
                        && m.syms[to.idx()].section.is_none()
                        && m.syms[to.idx()].linkage != Linkage::Weak
                    {
                        later.push((at + r.at, to));
                        continue;
                    }
                    let (symbol, more) = match r.target {
                        Target::Sym(s) => w.target(s),
                        Target::Lib(n) => (w.lib(n), 0),
                    };
                    let (typ, addend) = match r.kind {
                        RelocKind::Call | RelocKind::Pc32 => (pe::IMAGE_REL_AMD64_REL32, more - 4),
                        RelocKind::SecRel => (pe::IMAGE_REL_AMD64_SECREL, more),
                        RelocKind::Got | RelocKind::TlsGd => return Err("an object for Windows has nothing from Linux".into()),
                    };
                    w.reloc(section, (at + r.at) as u64, symbol, typ, addend)?;
                }
                let record = xdata.len().next_multiple_of(4) as u32;
                if let Some(of) = pdata::record(&mut xdata, code) {
                    personality.push(of);
                }
                let home = w.obj.section_symbol(section);
                in_text.push((pdata.len(), home, at));
                in_text.push((pdata.len() + 4, home, at + code.bytes.len() as u32));
                in_xdata.push((pdata.len() + 8, record));
                pdata.extend([0; 12]);
            }
        }
    }
    if !later.is_empty() {
        let text = w.obj.section_id(StandardSection::Text);
        let bytes = w.obj.section_mut(text).data_mut();
        for (at, to) in later {
            let to: u32 = places[to.idx()].ok_or("a function that is not there")?;
            bytes[at as usize..][..4].copy_from_slice(&to.wrapping_sub(at + 4).to_le_bytes());
        }
    }
    if name.is_some() {
        // A jump of 5 bytes can be written over any function, also over a very short one at the end.
        let text = w.obj.section_id(StandardSection::Text);
        w.obj.append_section_data(text, &[0xcc; 16], 1);
    }
    if !pdata.is_empty() {
        let records = w.section(".xdata", SectionKind::ReadOnlyData);
        w.obj.append_section_data(records, &xdata, 4);
        let table = w.section(".pdata", SectionKind::ReadOnlyData);
        w.obj.append_section_data(table, &pdata, 4);
        for (at, symbol, addend) in in_text {
            w.reloc(table, at as u64, symbol, pe::IMAGE_REL_AMD64_ADDR32NB, addend as i64)?;
        }
        let home = w.obj.section_symbol(records);
        for (at, record) in in_xdata {
            w.reloc(table, at as u64, home, pe::IMAGE_REL_AMD64_ADDR32NB, record as i64)?;
        }
        for at in personality {
            let (p, more) = w.target(m.personality.ok_or("nothing says how panics unwind")?);
            w.reloc(records, at as u64, p, pe::IMAGE_REL_AMD64_ADDR32NB, more)?;
        }
    }
    if name.is_none() {
        w.jumps()?;
    }
    Ok(w.obj)
}

impl Writer<'_> {
    /// The table of the jumps that the program needs, which `cargo-ftlr` writes into it once it is linked.
    fn jumps(&mut self) -> Result<(), String> {
        let Some(wanted) = self.wanted else { return Ok(()) };
        for (s, object, name, at) in elf::moved_from(&wanted.parts.objects, &wanted.parts.moved) {
            let table = self.section(JUMPS, SectionKind::ReadOnlyData);
            let here = self.obj.append_section_data(table, &[0; 8], 4);
            let from = self.start(object, 0, elf::start_of(name, 0));
            self.reloc(table, here, from, pe::IMAGE_REL_AMD64_ADDR32NB, at as i64)?;
            let to = self.id(Sym(s));
            self.reloc(table, here + 4, to, pe::IMAGE_REL_AMD64_ADDR32NB, 0)?;
        }
        Ok(())
    }

    /// The symbol at the start of a section of another object.
    fn start(&mut self, object: u16, section: u8, name: String) -> SymbolId {
        let obj = &mut self.obj;
        *self.starts.entry((object, section)).or_insert_with(|| obj.add_symbol(elf::outside(name, SymbolKind::Unknown, false)))
    }

    /// The symbol for something, and how far behind it that is.
    fn target(&mut self, s: Sym) -> (SymbolId, i64) {
        let s = self.m.real(s);
        let known = if self.ids[s.idx()].is_some() { None } else { self.wanted.and_then(|w| elf::known_place(self.m, w, s)) };
        match known {
            Some(Known::Tls(name)) => {
                let id = self.obj.add_symbol(elf::outside(name, SymbolKind::Tls, false));
                self.ids[s.idx()] = Some(id);
                (id, 0)
            }
            Some(Known::At((object, section), name, at)) => (self.start(object, section, name), at as i64),
            None => (self.id(s), 0),
        }
    }

    fn id(&mut self, s: Sym) -> SymbolId {
        let s = self.m.real(s);
        if let Some(id) = self.ids[s.idx()] {
            return id;
        }
        // Weak symbols that nothing defines would be out of reach: then the link fails and all is built anew.
        let id = self.obj.add_symbol(elf::symbol_of(self.m, self.names, self.wanted, s, false));
        self.ids[s.idx()] = Some(id);
        id
    }

    fn lib(&mut self, name: &'static str) -> SymbolId {
        if let Some(&id) = self.libs.get(name) {
            return id;
        }
        // The module may import or define the same function under its own symbol. The linker finds that out, too,
        // which is less work with few new functions among very many.
        let few = self.wanted.is_some_and(|w| !w.parts.objects.is_empty());
        let own = if few { None } else { self.m.syms.iter().position(|s| s.linkage != Linkage::Local && s.name == name) };
        let id = match own {
            Some(k) => self.id(Sym(k as u32)),
            None => self.obj.add_symbol(Symbol {
                name: name.into(),
                value: 0,
                size: 0,
                kind: SymbolKind::Unknown,
                scope: SymbolScope::Dynamic,
                weak: false,
                section: SymbolSection::Undefined,
                flags: SymbolFlags::None,
            }),
        };
        self.libs.insert(name, id);
        id
    }

    fn section(&mut self, name: &str, kind: SectionKind) -> SectionId {
        let obj = &mut self.obj;
        *self.sections.entry(name.into()).or_insert_with(|| obj.add_section(vec![], name.into(), kind))
    }

    fn reloc(&mut self, s: SectionId, offset: u64, symbol: SymbolId, typ: u16, addend: i64) -> Result<(), String> {
        let flags = RelocationFlags::Coff { typ };
        self.obj.add_relocation(s, Relocation { offset, symbol, addend, flags }).map_err(|e| e.to_string())
    }

    fn data(&mut self, s: Sym, d: &Data) -> Result<u64, String> {
        let sym = &self.m.syms[s.idx()];
        let kind = elf::section_of(d);
        let section = match &sym.section {
            Some(n) => self.section(n, if d.writable { SectionKind::Data } else { SectionKind::ReadOnlyData }),
            // The loader makes each thread's copy from the bytes, zeros included.
            None if d.tls => self.obj.section_id(StandardSection::Tls),
            None => self.obj.section_id(kind),
        };
        let id = self.id(s);
        if sym.section.is_none() && kind == StandardSection::UninitializedData {
            return Ok(self.obj.add_symbol_bss(id, section, d.bytes.len() as u64, d.align as u64));
        }
        let at = self.obj.add_symbol_data(id, section, &d.bytes, d.align as u64);
        for r in &d.relocs {
            let (symbol, more) = self.target(r.sym);
            self.reloc(section, at + r.at, symbol, pe::IMAGE_REL_AMD64_ADDR64, r.addend + more)?;
        }
        Ok(at)
    }
}
