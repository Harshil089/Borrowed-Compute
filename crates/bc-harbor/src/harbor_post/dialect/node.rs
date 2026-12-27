//! JavaScript string-literal quoting (Node eval sinks): the same escape table as
//! [`python`](super::python) — double-quote wrap, `\` → `\\`, `"` → `\"`, newline →
//! `\n`, carriage return → `\r`, tab → `\t`.
//!
//! - `a` → `"a"`
//! - `a"b` → `"a\"b"`

/// Quotes `text` as one JavaScript string literal.
#[must_use]
pub fn quote(text: &str) -> String {
    super::python::quote(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures() {
        assert_eq!(quote("a`b"), "\"a`b\"");
        assert_eq!(quote("${x}"), "\"${x}\"");
    }
}