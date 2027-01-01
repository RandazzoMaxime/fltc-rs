//! The few things that are read of the JSON that cargo writes.

/// The end of the value that starts `text`, which has no space in front.
fn end_of(text: &str) -> usize {
    let b = text.as_bytes();
    let (mut depth, mut quoted, mut k) = (0, false, 0);
    while k < b.len() {
        match b[k] {
            b'\\' if quoted => k += 1,
            b'"' => {
                quoted = !quoted;
                if !quoted && depth == 0 {
                    return k + 1;
                }
            }
            b'{' | b'[' if !quoted => depth += 1,
            b'}' | b']' if !quoted => {
                if depth <= 1 {
                    return k + depth;
                }
                depth -= 1;
            }
            b',' if !quoted && depth == 0 => return k,
            _ => {}
        }
        k += 1;
    }
    b.len()
}

/// The elements of a list, or the values of an object with their names, as written.
fn parts(text: &str) -> Vec<(&str, &str)> {
    let mut all = vec![];
    let named = text.starts_with('{');
    let mut rest = text.get(1..).unwrap_or_default().trim_start();
    while !rest.is_empty() && !rest.starts_with(['}', ']']) {
        let mut name = "";
        if named {
            let n = end_of(rest);
            name = rest[..n].trim_matches('"');
            rest = rest[n..].trim_start().trim_start_matches(':').trim_start();
        }
        let n = end_of(rest);
        all.push((name, rest[..n].trim_end()));
        rest = rest[n..].trim_start().trim_start_matches(',').trim_start();
    }
    all
}

/// A member of an object, as written.
pub fn member<'a>(object: &'a str, name: &str) -> Option<&'a str> {
    parts(object).into_iter().find(|p| p.0 == name).map(|p| p.1)
}

/// The elements of a list.
pub fn list(text: &str) -> Vec<&str> {
    parts(text).into_iter().map(|p| p.1).collect()
}

/// What a string stands for.
pub fn text(raw: &str) -> String {
    let inner = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(raw);
    let mut out = String::new();
    let mut c = inner.chars();
    while let Some(x) = c.next() {
        out.push(match x {
            '\\' => match c.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some('u') => {
                    let code: String = c.by_ref().take(4).collect();
                    u32::from_str_radix(&code, 16).ok().and_then(char::from_u32).unwrap_or('?')
                }
                other => other.unwrap_or('\\'),
            },
            x => x,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_members() {
        let t = r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"a\"}b"},"files":["x","y,z"],"fresh":true}"#;
        assert_eq!(member(t, "reason").map(text).as_deref(), Some("compiler-artifact"));
        let target = member(t, "target").unwrap();
        assert_eq!(member(target, "name").map(text).as_deref(), Some("a\"}b"));
        assert_eq!(list(member(t, "files").unwrap()).into_iter().map(text).collect::<Vec<_>>(), ["x", "y,z"]);
        assert_eq!(member(t, "fresh"), Some("true"));
        assert_eq!(member(t, "none"), None);
    }
}
