//! Python string-literal quoting: wrap `text` in double quotes with C-style escapes.
//! Byte-exact rule: `\` → `\\`, `"` → `\"`, newline → `\n`, carriage return → `\r`,
//! tab → `\t`; every other character passes through.
//!
//! - `a` → `"a"`
//! - `a"b` → `"a\"b"`
//! - `a\b` → `"a\\b"`

/// Quotes `text` as one Python string literal.
#[must_use]
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures() {
        assert_eq!(quote("a"), "\"a\"");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote("a\\b"), "\"a\\\\b\"");
        assert_eq!(quote("a\nb"), "\"a\\nb\"");
    }
}