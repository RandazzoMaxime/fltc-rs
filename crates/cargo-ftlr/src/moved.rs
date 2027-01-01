//! Where the files of a workspace and its target directory were when an image was made, and where they are now.
//! Used by both programs: `cargo-ftlr` when it takes the image of another directory, and the compiler when it
//! goes on from one.

use std::path::Path;

/// The target directory, which may be in the other, and then the workspace.
pub type Place = [String; 2];

/// `s` with `from` in place of `to`, where a whole name of a path ends with it.
fn swap(s: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    let mut left = s;
    while let Some(at) = left.find(from).filter(|_| !from.is_empty()) {
        let end = at + from.len();
        let is_name = left[end..].starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+'));
        out += &left[..at];
        out += if is_name { from } else { to };
        left = &left[end..];
    }
    out + left
}

/// `s` as it is at another place.
pub fn moved(s: &str, from: &Place, to: &Place) -> String {
    // In two steps, as a new name may have an old one in it.
    let held = swap(&swap(s, &from[0], "\u{1}T"), &from[1], "\u{1}R");
    held.replace("\u{1}T", &to[0]).replace("\u{1}R", &to[1])
}

/// Whether `s` names something at this place.
pub fn is_in(s: &str, at: &Place) -> bool {
    at.iter().any(|p| !p.is_empty() && s.contains(p.as_str()))
}

/// The file beside an image whose paths are those of another place.
pub fn read(image: &Path) -> Option<(Place, Place)> {
    let text = std::fs::read_to_string(beside(image)).ok()?;
    let mut lines = text.lines().map(String::from);
    let mut place = || Some([lines.next()?, lines.next()?]);
    Some((place()?, place()?))
}

pub fn write(image: &Path, from: &Place, to: &Place) -> std::io::Result<()> {
    let text: String = from.iter().chain(to).map(|p| format!("{p}\n")).collect();
    std::fs::write(beside(image), text)
}

fn beside(image: &Path) -> std::path::PathBuf {
    let mut name = image.as_os_str().to_owned();
    name.push(".moved");
    name.into()
}
