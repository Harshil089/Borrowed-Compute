//! Bash quoting: wrap `text` in single quotes; every embedded `'` closes the quoted
//! run, emits an escaped quote (`'\''`), and reopens. Byte-exact rule:
//!
//! - `a` → `'a'`
//! - `a'b` → `'a'\''b'`
//! - `` (empty) → `''`

/// Quotes `text` as one Bash argument.
#[must_use]
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        if c == '\'' {
            out.push_str(r"'\''");
        } else {
            out.push(c);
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
        assert_eq!(quote("a'b"), r"'a'\''b'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("$(id)"), "'$(id)'");
    }
}