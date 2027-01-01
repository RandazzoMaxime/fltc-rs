//! Writes jumps into a linked program, from functions of objects of earlier builds to the ones that were made
//! again (`ftl_x64::jumps`). Only the headers and the symbols of the program are read. A Windows program has no
//! symbols to find them by, but a table of their addresses (`.ftlrj`, see `ftl_x64`'s COFF writer).

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// How every error begins: such a program can still be had, from a build without the kept image.
pub const FAILED: &str = "no jumps could be written";

/// From the symbol `base` and `at` bytes on, to the symbol `new`.
pub struct Jump {
    pub base: String,
    pub at: u64,
    pub new: String,
}

impl Jump {
    /// From a line `jump <base> <at> <new>` without its first word. The names have no spaces in the new one,
    /// and the old one may have some.
    pub fn parse(line: &str) -> Option<Jump> {
        let (rest, new) = line.rsplit_once(' ')?;
        let (base, at) = rest.rsplit_once(' ')?;
        Some(Jump { base: base.into(), at: at.parse().ok()?, new: new.into() })
    }
}

/// Gives back where in the file it wrote, and what was there, for `graft`.
pub fn apply(program: &Path, jumps: &[Jump]) -> Result<Vec<(u64, Vec<u8>)>, String> {
    write_all(program, jumps).map_err(|e| format!("{FAILED}: {}: {e}", program.display()))
}

/// The same for a Windows program, which says itself where they go. There have to be `many` of them.
pub fn apply_pe(program: &Path, many: usize) -> Result<(), String> {
    write_pe(program, many).map_err(|e| format!("{FAILED}: {}: {e}", program.display()))
}

/// Where in a program a section is, and what is loaded from it.
struct PeSection {
    name: [u8; 8],
    at: u64,
    size: u64,
    offset: u64,
    is_code: bool,
}

fn write_pe(program: &Path, many: usize) -> Result<(), String> {
    let file = File::options().read(true).write(true).open(program).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let read = |at: u64, n: u64| -> Result<Vec<u8>, String> {
        if at.checked_add(n).is_none_or(|end| end > size) {
            return Err("it is cut off".into());
        }
        let mut b = vec![0; n as usize];
        file.read_exact_at(&mut b, at).map_err(|e| e.to_string())?;
        Ok(b)
    };
    let start = number(&read(0x3c, 4)?, 0, 4);
    let header = read(start, 24)?;
    // `PE`, for x86-64.
    if &header[..6] != b"PE\0\0\x64\x86" {
        return Err("it is not a program for x86-64".into());
    }
    let table = read(start + 24 + number(&header, 20, 2), 40 * number(&header, 6, 2))?;
    let sections: Vec<PeSection> = table
        .as_chunks::<40>()
        .0
        .iter()
        .map(|s| {
            let (length, loaded) = (number(s, 16, 4), number(s, 8, 4));
            let mut name = [0; 8];
            name.copy_from_slice(&s[..8]);
            // What is not in the file is zeros.
            let size = length.min(loaded);
            PeSection { name, at: number(s, 12, 4), size, offset: number(s, 20, 4), is_code: number(s, 36, 4) & 0x2000_0000 != 0 }
        })
        .collect();
    let list = sections.iter().find(|s| &s.name == b".ftlrj\0\0").ok_or("it has no table of jumps")?;
    if list.size != 8 * many as u64 {
        return Err(format!("its table has {} bytes, not those of {many} jumps", list.size));
    }
    let list = read(list.offset, list.size)?;
    let code = |at: u64, n: u64| sections.iter().find(|s| s.is_code && at >= s.at && at - s.at + n <= s.size);
    // All are looked at before any is written.
    let mut writes = HashMap::with_capacity(many);
    for pair in list.as_chunks::<8>().0 {
        let (from, to) = (number(pair, 0, 4), number(pair, 4, 4));
        let section = code(from, 5).ok_or("a function is not in the code")?;
        code(to, 1).ok_or("a function is not in the code")?;
        let far = i32::try_from(to as i64 - from as i64 - 5).map_err(|_| "a function is too far away")?;
        let mut jump = [0xe9, 0, 0, 0, 0];
        jump[1..].copy_from_slice(&far.to_le_bytes());
        if writes.insert(section.offset + (from - section.at), jump).is_some() {
            return Err("a function is to jump to two places".into());
        }
    }
    writes.into_iter().try_for_each(|(at, jump)| file.write_all_at(&jump, at).map_err(|e| e.to_string()))
}

fn number(b: &[u8], at: usize, n: usize) -> u64 {
    let mut x = [0; 8];
    x[..n].copy_from_slice(&b[at..at + n]);
    u64::from_le_bytes(x)
}

fn write_all(program: &Path, jumps: &[Jump]) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let file = File::options().read(true).write(true).open(program).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let read = |at: u64, n: u64| -> Result<Vec<u8>, String> {
        if at.checked_add(n).is_none_or(|end| end > size) {
            return Err("it is cut off".into());
        }
        let mut b = vec![0; n as usize];
        file.read_exact_at(&mut b, at).map_err(|e| e.to_string())?;
        Ok(b)
    };
    let header = read(0, 64)?;
    if &header[..6] != b"\x7fELF\x02\x01" {
        return Err("it is not a program for x86-64".into());
    }
    // Too many of either for the fields of the header are not looked for.
    let segments = read(number(&header, 0x20, 8), 56 * number(&header, 0x38, 2))?;
    let sections = read(number(&header, 0x28, 8), 64 * number(&header, 0x3c, 2))?;
    let symbols = sections.as_chunks::<64>().0.iter().find(|s| number(*s, 4, 4) == 2).ok_or("it has no symbols")?;
    let strings = sections.as_chunks::<64>().0.get(number(symbols, 40, 4) as usize).ok_or("it has no names")?;
    let symbols = read(number(symbols, 24, 8), number(symbols, 32, 8))?;
    let strings = read(number(strings, 24, 8), number(strings, 32, 8))?;
    let mut wanted: HashMap<&[u8], Option<u64>> = jumps.iter().flat_map(|j| [&j.base, &j.new]).map(|n| (n.as_bytes(), None)).collect();
    for s in symbols.as_chunks::<24>().0 {
        let from = strings.get(number(s, 0, 4) as usize..).unwrap_or_default();
        // Both kinds of names begin like this, which hardly any other one does.
        if !from.starts_with(b"ftl.") || number(s, 6, 2) == 0 {
            continue;
        }
        let name = from.split(|&c| c == 0).next().unwrap_or_default();
        if let Some(found) = wanted.get_mut(name) {
            let value = number(s, 8, 8);
            if found.replace(value).is_some_and(|other| other != value) {
                return Err(format!("`{}` is there twice", String::from_utf8_lossy(name)));
            }
        }
    }
    let address = |n: &str| wanted[n.as_bytes()].ok_or_else(|| format!("`{n}` is not there"));
    // All are looked for before any is written.
    let mut writes = Vec::with_capacity(jumps.len());
    for j in jumps {
        let old = address(&j.base)?.wrapping_add(j.at);
        let far = address(&j.new)?.wrapping_sub(old.wrapping_add(5)) as i64;
        let far = i32::try_from(far).map_err(|_| "a function is too far away")?;
        // Where the loader gets the five bytes at this address from: a part of the file that is run.
        let in_file = segments.as_chunks::<56>().0.iter().find_map(|p| {
            let (start, length) = (number(p, 16, 8), number(p, 32, 8));
            let is_code = number(p, 0, 4) == 1 && number(p, 4, 4) & 1 != 0;
            (is_code && old >= start && old - start + 5 <= length).then(|| number(p, 8, 8) + (old - start))
        });
        let mut code = [0xe9, 0, 0, 0, 0];
        code[1..].copy_from_slice(&far.to_le_bytes());
        writes.push((in_file.ok_or("a function is not in the code")?, code));
    }
    let mut old = Vec::with_capacity(writes.len());
    for (at, code) in writes {
        old.push((at, read(at, 5)?));
        file.write_all_at(&code, at).map_err(|e| e.to_string())?;
    }
    Ok(old)
}
