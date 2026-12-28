//! Perl single-quoted string quoting: the same rule as [`php`](super::php) —
//! single-quote wrap, `\` → `\\`, `'` → `\'`.
//!
//! - `a` → `'a'`
//! - `a'b` → `'a\'b'`

/// Quotes `text` as one Perl single-quoted string.
#[must_use]
pub fn quote(text: &str) -> String {
    super::php::quote(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures() {
        assert_eq!(quote("a"), "'a'");
        assert_eq!(quote("@arr"), "'@arr'");
    }
}