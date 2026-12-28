//! PHP single-quoted string quoting: wrap `text` in single quotes; `\` → `\\` and
//! `'` → `\'` (the only two escapes PHP honours inside single quotes). Byte-exact
//! rule:
//!
//! - `a` → `'a'`
//! - `a'b` → `'a\'b'`
//! - `a\b` → `'a\\b'`

/// Quotes `text` as one PHP single-quoted string.
#[must_use]
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            _ => out.push(c),
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures() {
        assert_eq!(quote("a"), "'a'");
        assert_eq!(quote("a'b"), "'a\\'b'");
        assert_eq!(quote("a\\b"), "'a\\\\b'");
    }
}