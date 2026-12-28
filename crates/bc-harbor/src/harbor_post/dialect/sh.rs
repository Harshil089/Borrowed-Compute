//! POSIX sh quoting: identical to [`bash`](super::bash) — single-quote wrap with
//! `'\''` for embedded quotes. Dash and friends share the rule byte-for-byte.

/// Quotes `text` as one POSIX sh argument.
#[must_use]
pub fn quote(text: &str) -> String {
    super::bash::quote(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures() {
        assert_eq!(quote("a'b"), r"'a'\''b'");
        assert_eq!(quote("hi there"), "'hi there'");
    }
}