//! PowerShell quoting: wrap `text` in single quotes; every embedded `'` is doubled
//! (`''`). PowerShell single-quoted strings are literal — no `$` or backtick
//! expansion inside. Byte-exact rule:
//!
//! - `a` → `'a'`
//! - `a'b` → `'a''b'`
//! - `` (empty) → `''`

/// Quotes `text` as one PowerShell argument.
#[must_use]
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        if c == '\'' {
            out.push_str("''");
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
        assert_eq!(quote("a'b"), "'a''b'");
        assert_eq!(quote("$env:x"), "'$env:x'");
    }
}