//! Imports from libraries that are linked without their import library (`kind = "raw-dylib"`): an
//! object with the tables that the loader of Windows reads, and for each function the jump that
//! code calls by its name.
//!
//! The parts of all objects with the same name of section follow each other, so the tables of one
//! library stay together here, and the descriptors end up before the one of nulls that the linker's
//! own libraries or its own tables end with.

use object::write::{Object, Relocation, SectionId, Symbol, SymbolId, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, RelocationFlags, SectionKind, SymbolFlags, SymbolKind, SymbolScope, pe};

/// The object for these libraries and what each gives by name.
pub fn import_object(libraries: &[(String, Vec<String>)]) -> Result<Vec<u8>, String> {
    let mut obj = Object::new(BinaryFormat::Coff, Architecture::X86_64, Endianness::Little);
    let text = obj.add_section(vec![], b".text".to_vec(), SectionKind::Text);
    // Descriptors, the list of names, the list that the loader fills, the names, those of libraries.
    let [heads, lookup, addresses, hints, names] =
        ["2", "4", "5", "6", "7"].map(|n| obj.add_section(vec![], format!(".idata${n}").into_bytes(), SectionKind::Data));
    let symbol = |obj: &mut Object, name: String, section: SectionId, at: u64, kind, scope| {
        obj.add_symbol(Symbol {
            name: name.into_bytes(),
            value: at,
            size: 0,
            kind,
            scope,
            weak: false,
            section: SymbolSection::Section(section),
            flags: SymbolFlags::None,
        })
    };
    let [at_lookup, at_addresses, at_hints, at_names] = [lookup, addresses, hints, names].map(|s| obj.section_symbol(s));
    let reloc = |obj: &mut Object, s: SectionId, offset: u64, symbol: SymbolId, typ: u16, addend: i64| {
        let flags = RelocationFlags::Coff { typ };
        obj.add_relocation(s, Relocation { offset, symbol, addend, flags }).map_err(|e| e.to_string())
    };
    let mut entries = 0u64;
    for (dll, given) in libraries {
        let name = obj.append_section_data(names, &[dll.as_bytes(), b"\0"].concat(), 2);
        // Two lists of the same length, each with a null at the end.
        let first = entries * 8;
        let head = obj.append_section_data(heads, &[0; 20], 4);
        for (at, to, offset) in [(0, at_lookup, first), (12, at_names, name), (16, at_addresses, first)] {
            reloc(&mut obj, heads, head + at, to, pe::IMAGE_REL_AMD64_ADDR32NB, offset as i64)?;
        }
        for function in given {
            // A hint of 0, and the name.
            let hint = obj.append_section_data(hints, &[&[0, 0], function.as_bytes(), b"\0"].concat(), 2);
            obj.append_section_data(lookup, &[0; 8], 8);
            let slot = obj.append_section_data(addresses, &[0; 8], 8);
            for s in [lookup, addresses] {
                reloc(&mut obj, s, slot, at_hints, pe::IMAGE_REL_AMD64_ADDR32NB, hint as i64)?;
            }
            let slot_name = symbol(&mut obj, format!("__imp_{function}"), addresses, slot, SymbolKind::Data, SymbolScope::Linkage);
            // jmp [rip + slot]
            let jump = obj.append_section_data(text, &[0xff, 0x25, 0, 0, 0, 0, 0xcc, 0xcc], 8);
            reloc(&mut obj, text, jump + 2, slot_name, pe::IMAGE_REL_AMD64_REL32, -4)?;
            symbol(&mut obj, function.clone(), text, jump, SymbolKind::Text, SymbolScope::Linkage);
            entries += 1;
        }
        obj.append_section_data(lookup, &[0; 8], 8);
        obj.append_section_data(addresses, &[0; 8], 8);
        entries += 1;
    }
    obj.write().map_err(|e| e.to_string())
}
