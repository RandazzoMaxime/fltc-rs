//! Tells what `check` found, as rustc and cargo do: for people, short, or as JSON for editors.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::tell::quoted;

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Human,
    Short,
    /// With colors in what is rendered, if they are asked for.
    Json(bool),
}

/// What cargo calls a crate that is checked.
pub struct Unit {
    /// The file that its modules start with.
    pub root: PathBuf,
    pub name: String,
    pub kind: String,
    pub test: bool,
    /// For JSON: the members of a `compiler-message` that say which it is.
    pub json: String,
}

struct Span<'a> {
    text: String,
    file: &'a str,
    /// Line, column, end line, end column.
    at: [usize; 4],
}

struct Problem<'a> {
    hash: &'a str,
    code: &'a str,
    level: &'static str,
    span: Span<'a>,
    notes: Vec<Span<'a>>,
}

fn unplain(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\\\", "\\")
}

/// Reads a line `problem`, see `checking` in the compiler.
fn problem(line: &str) -> Option<Problem<'_>> {
    let w: Vec<&str> = line.strip_prefix("problem\x1f")?.split('\x1f').collect();
    let span = |k: usize| {
        let mut at = [0; 4];
        for (n, v) in at.iter_mut().enumerate() {
            *v = w.get(k + 2 + n)?.parse().ok()?;
        }
        Some(Span { text: unplain(w.get(k)?), file: w.get(k + 1)?, at })
    };
    let notes = (8..w.len()).step_by(6).map_while(span).collect();
    let code: &str = w.get(1)?;
    // Lints have their level after the name.
    let (code, level) = match code.split_once('!') {
        Some((code, "w")) => (code, "warning"),
        Some((code, _)) => (code, "error"),
        None => (code, "error"),
    };
    Some(Problem { hash: w.first()?, code, level, span: span(2)?, notes })
}

/// The files that messages are about.
#[derive(Default)]
struct Files {
    root: PathBuf,
    read: HashMap<String, String>,
}

impl Files {
    fn text(&mut self, file: &str) -> &str {
        let path = self.root.join(file);
        self.read.entry(file.into()).or_insert_with(|| std::fs::read_to_string(path).unwrap_or_default().replace("\r\n", "\n"))
    }
    fn line(&mut self, file: &str, line: usize) -> String {
        self.text(file).split('\n').nth(line.wrapping_sub(1)).unwrap_or_default().to_string()
    }
    /// The place of a line and column, in bytes from the start.
    fn byte(&mut self, file: &str, line: usize, column: usize) -> usize {
        let text = self.text(file);
        let from: usize = text.split_inclusive('\n').take(line.wrapping_sub(1)).map(str::len).sum();
        from + text[from.min(text.len())..].chars().take(column.saturating_sub(1)).map(char::len_utf8).sum::<usize>()
    }
}

/// `level`, `text`, and the line with what is meant underlined.
fn shown(files: &mut Files, level: &str, code: &str, s: &Span, colors: bool) -> String {
    let (color, blue, bold, off) = match (colors, level) {
        (false, _) => ("", "", "", ""),
        (_, "error") => ("\x1b[1m\x1b[91m", "\x1b[1m\x1b[94m", "\x1b[1m", "\x1b[0m"),
        _ => ("\x1b[1m\x1b[92m", "\x1b[1m\x1b[94m", "\x1b[1m", "\x1b[0m"),
    };
    // As rustc, lints say their name in a note.
    let code = if code.is_empty() || !code.starts_with('E') { String::new() } else { format!("[{code}]") };
    let mut out = format!("{color}{level}{code}{off}{bold}: {}{off}\n", s.text);
    let [line, column, end_line, end_column] = s.at;
    if s.file.is_empty() {
        return out;
    }
    let text = files.line(s.file, line);
    let space = " ".repeat(line.to_string().len());
    out += &format!("{space}{blue}-->{off} {}:{line}:{column}\n", s.file);
    out += &format!("{space} {blue}|{off}\n{blue}{line} |{off} {}\n", text.trim_end().replace('\t', "    "));
    let width = |from: usize, to: usize| -> usize { text.chars().skip(from).take(to.saturating_sub(from)).map(|c| if c == '\t' { 4 } else { 1 }).sum() };
    let last = if end_line == line { end_column - 1 } else { text.trim_end().chars().count() };
    let under = "^".repeat(width(column - 1, last).max(1));
    out + &format!("{space} {blue}|{off} {}{color}{under}{off}\n", " ".repeat(width(0, column - 1)))
}

fn span_json(files: &mut Files, s: &Span, label: Option<&str>) -> String {
    let [line, column, end_line, end_column] = s.at;
    let (from, to) = (files.byte(s.file, line, column), files.byte(s.file, end_line, end_column));
    let text = files.line(s.file, line);
    let last = if end_line == line { end_column } else { text.chars().count() + 1 };
    format!(
        "{{\"byte_end\":{to},\"byte_start\":{from},\"column_end\":{end_column},\"column_start\":{column},\"expansion\":null,\"file_name\":{},\
         \"is_primary\":true,\"label\":{},\"line_end\":{end_line},\"line_start\":{line},\"suggested_replacement\":null,\"suggestion_applicability\":null,\
         \"text\":[{{\"highlight_end\":{last},\"highlight_start\":{column},\"text\":{}}}]}}",
        quoted(s.file),
        label.map_or("null".into(), quoted),
        quoted(&text)
    )
}

fn json(files: &mut Files, p: &Problem, unit: Option<&Unit>, rendered: &str) -> String {
    let code = if p.code.is_empty() { "null".into() } else { format!("{{\"code\":{},\"explanation\":null}}", quoted(p.code)) };
    let spans = |files: &mut Files, s: &Span| if s.file.is_empty() { String::new() } else { span_json(files, s, None) };
    let note = |files: &mut Files, n: &Span| {
        let (level, text) = level_of(&n.text);
        format!("{{\"children\":[],\"code\":null,\"level\":\"{level}\",\"message\":{},\"rendered\":null,\"spans\":[{}]}}", quoted(text), spans(files, n))
    };
    let notes: Vec<String> = p.notes.iter().map(|n| note(files, n)).collect();
    let message = format!(
        "{{\"$message_type\":\"diagnostic\",\"children\":[{}],\"code\":{code},\"level\":\"{}\",\"message\":{},\"rendered\":{},\"spans\":[{}]}}",
        notes.join(","),
        p.level,
        quoted(&p.span.text),
        quoted(rendered),
        spans(files, &p.span)
    );
    match unit {
        Some(u) => format!("{{\"reason\":\"compiler-message\",{},\"message\":{message}}}\n", u.json),
        None => message + "\n",
    }
}

/// `note: ..` and `help: ..`, or a note without that.
fn level_of(text: &str) -> (&str, &str) {
    match text.split_once(": ") {
        Some((level @ ("note" | "help"), rest)) => (level, rest),
        _ => ("note", text),
    }
}

/// Tells the problems among `lines`, each place and cause once, and gives how many there are.
pub fn report<'a>(lines: &'a str, units: &'a HashMap<String, Unit>, root: &Path, format: Format, colors: bool) -> usize {
    let mut files = Files { root: root.into(), ..Files::default() };
    let mut seen = HashSet::new();
    let (mut out, mut diagnostics) = (String::new(), String::new());
    let mut per_unit: Vec<(&str, usize)> = vec![];
    let mut all: Vec<Problem> = lines.lines().filter_map(problem).collect();
    // What `check` finds comes first; lints are in the order of the places.
    all.sort_by_key(|p| {
        (
            p.level != "error" || !p.code.is_empty() && !p.code.starts_with('E'),
            if p.code.is_empty() || p.code.starts_with('E') { None } else { Some((p.span.file, p.span.at)) },
        )
    });
    let mut said = HashSet::new();
    let mut errors = 0;
    let mut warnings: HashMap<&str, usize> = HashMap::new();
    for mut p in all {
        // One for each place and cause; what has no code and no place is told apart by its words.
        let cause = if p.span.file.is_empty() { p.span.text.as_str() } else { p.code };
        if !seen.insert(format!("{}:{}:{}:{cause}", p.span.file, p.span.at[0], p.span.at[1])) {
            continue;
        }
        let [line, column, end_line, end_column] = p.span.at;
        if (end_line, end_column) == (line, column) && !p.span.file.is_empty() {
            // Errors of loading only say where something starts.
            let word = files.line(p.span.file, line).chars().skip(column - 1).take_while(|c| *c == '_' || c.is_alphanumeric()).count();
            p.span.at[3] += word.max(1);
        }
        if p.hash.is_empty() {
            // The crate whose root is the file, or else the one with the closest root around it.
            let file = root.join(p.span.file);
            let around = units.iter().filter(|u| u.1.root == file || u.1.root.parent().is_some_and(|d| file.starts_with(d)));
            let best = around.max_by_key(|u| (u.1.root == file, u.1.root.components().count(), u.1.kind == "lib", !u.1.test));
            p.hash = best.map_or("", |u| u.0);
        }
        if p.level == "error" {
            errors += 1;
            match per_unit.iter_mut().find(|u| u.0 == p.hash) {
                Some(u) => u.1 += 1,
                None => per_unit.push((p.hash, 1)),
            }
        } else {
            *warnings.entry(p.hash).or_default() += 1;
        }
        // Why a lint is on is said once.
        let (hash, code) = (p.hash, p.code);
        p.notes.retain(|n| !(n.text.ends_with("on by default") || n.text.contains("implied by")) || said.insert((hash, code)));
        let colors = colors || format == Format::Json(true);
        let mut rendered = shown(&mut files, p.level, p.code, &p.span, colors);
        for n in &p.notes {
            let (level, text) = level_of(&n.text);
            if n.file.is_empty() {
                rendered += &format!("  = {level}: {text}\n");
            } else {
                let n = Span { text: text.to_string(), file: n.file, at: n.at };
                rendered += &shown(&mut files, level, "", &n, colors);
            }
        }
        rendered.push('\n');
        match format {
            Format::Human => out += &rendered,
            Format::Short => {
                let code = if p.code.starts_with('E') { format!("[{}]", p.code) } else { String::new() };
                let [line, column, ..] = p.span.at;
                let place = if p.span.file.is_empty() { String::new() } else { format!("{}:{line}:{column}: ", p.span.file) };
                out += &format!("{place}{}{code}: {}\n", p.level, p.span.text);
            }
            Format::Json(_) => diagnostics += &json(&mut files, &p, units.get(p.hash), &rendered),
        }
    }
    print!("{diagnostics}");
    let named = |hash: &str| {
        units.get(hash).map_or(String::new(), |u| {
            let test = if u.test { " test" } else { "" };
            let kind = if u.kind == "lib" { "(lib".to_string() } else { format!("({} \"{}\"", u.kind, u.name) };
            format!(" `{}` {kind}{test})", u.name)
        })
    };
    let mut warned: Vec<(&str, usize)> = warnings.into_iter().collect();
    warned.sort_by_key(|w| named(w.0));
    for (hash, n) in warned {
        let (color, off) = if colors { ("\x1b[1m\x1b[93m", "\x1b[0m") } else { ("", "") };
        let s = if n == 1 { "" } else { "s" };
        out += &format!("{color}warning{off}:{} generated {n} warning{s}\n", named(hash));
    }
    for (hash, n) in &per_unit {
        let what = named(hash);
        let many = if *n == 1 { "1 previous error".to_string() } else { format!("{n} previous errors") };
        let (color, off) = if colors { ("\x1b[1m\x1b[91m", "\x1b[0m") } else { ("", "") };
        out += &format!("{color}error{off}: could not check{what} due to {many}\n");
    }
    eprint!("{out}");
    errors
}
