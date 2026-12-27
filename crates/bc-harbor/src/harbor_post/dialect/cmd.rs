//! cmd.exe quoting: wrap `text` in double quotes; `"` is doubled (`""`) and `%` is
//! doubled (`%%`) so a stray variable reference cannot expand. cmd quoting is
//! best-effort by nature — the harness treats it as the weakest dialect and says so
//! in the negotiated caps. Byte-exact rule:
//!
//! - `a` → `"a"`
//! - `a"b` → `"a""b"`
//! - `100%` → `"100%%"`

/// Quotes `text` as one cmd.exe argument.
#[must_use]
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\"\""),
            '%' => out.push_str("%%"),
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
        assert_eq!(quote("a\"b"), "\"a\"\"b\"");
        assert_eq!(quote("%PATH%"), "\"%%PATH%%\"");
    }
}