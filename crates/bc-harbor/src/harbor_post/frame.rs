//! Nonce framing (HARBOR POST PART 4 §4.1): every command the harness sends is wrapped
//! between two unique markers — `HPRB<nonce>` … `HPRE<nonce>` — and the response is cut
//! back out between them, so a slice can never be confused with a cache, a reflection or
//! the command echo. The nonce is 12 random hex characters, fresh per command.
//!
//! [`slice`] also flags anomalies: ANSI escapes, NUL bytes, CRLF line endings and UTF-16
//! interleaving are recorded rather than silently accepted, because they tell the harness
//! something about the primitive it did not ask for. [`ExecutionProof`] is the verdict a
//! stage reads: output identical to the echo is *inconclusive*, never proof.

use rand::Rng;

use crate::error::{Error, Result};

/// A fresh nonce pair: the begin and end markers for one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nonce {
    /// The hex nonce itself, 12 lowercase hex characters.
    pub value: String,
}

impl Nonce {
    /// A fresh nonce drawn from the system RNG.
    #[must_use]
    pub fn fresh() -> Self {
        let mut rng = rand::thread_rng();
        let mut bytes = [0u8; 6];
        rng.fill(&mut bytes);
        Self { value: hex::encode(bytes) }
    }

    /// The begin marker `HPRB<value>`.
    #[must_use]
    pub fn begin(&self) -> String {
        format!("HPRB{}", self.value)
    }

    /// The end marker `HPRE<value>`.
    #[must_use]
    pub fn end(&self) -> String {
        format!("HPRE{}", self.value)
    }
}

/// The bytes between the nonce markers, plus what the framing layer noticed.
#[derive(Debug, Clone)]
pub struct Slice {
    /// The output between the markers, one trailing newline stripped.
    pub output: String,
    /// True when `output` was cut at the harness truncation ceiling.
    pub truncated: bool,
    /// Anomalies the framing layer saw: `no-begin-marker`, `no-end-marker`, `ansi`,
    /// `nul`, `crlf`, `utf16`.
    pub anomalies: Vec<String>,
}

/// Cuts the slice between `begin` and `end` out of `raw`. Missing markers are anomalies,
/// not errors: the stage decides what an absent slice means. `max_output` caps the slice;
/// everything past the cap is dropped and `truncated` is set.
#[must_use]
pub fn slice(raw: &str, begin: &str, end: &str, max_output: usize) -> Slice {
    let mut anomalies = Vec::new();
    let Some(i) = raw.find(begin) else {
        anomalies.push("no-begin-marker".to_string());
        return Slice { output: String::new(), truncated: false, anomalies };
    };
    let start = i + begin.len();
    let rest = &raw[start..];
    let Some(cut) = rest.find(end) else {
        anomalies.push("no-end-marker".to_string());
        // Everything between the begin marker and the end of the response, capped.
        // The leading newline after the marker is framing, not content.
        let body = rest.strip_prefix('\n').unwrap_or(rest);
        let capped = take(body, max_output);
        return Slice { output: capped.output, truncated: capped.truncated, anomalies };
    };
    let body = &rest[..cut];
    // One leading and one trailing newline are framing, not content: the wire writes
    // `HPRB<nonce>\n<body>\n`, so both edges are the frame's own line breaks.
    let body = body.strip_prefix('\n').unwrap_or(body);
    let body = body.strip_suffix('\n').unwrap_or(body);
    let capped = take(body, max_output);
    // Anomaly scan over the raw response: what the primitive did beyond the ask.
    if raw.contains('\u{1b}') {
        anomalies.push("ansi".to_string());
    }
    if raw.contains('\0') {
        anomalies.push("nul".to_string());
    }
    if raw.contains("\r\n") {
        anomalies.push("crlf".to_string());
    }
    if raw.bytes().filter(|b| *b == 0).count() >= 8 && raw.contains(char::is_alphabetic) {
        // Interleaved NULs with letters: a UTF-16 response decoded as text.
        anomalies.push("utf16".to_string());
    }
    Slice { output: capped.output, truncated: capped.truncated, anomalies }
}

/// Caps `text` at `max_output` bytes, recording whether anything was dropped.
fn take(text: &str, max_output: usize) -> Capped {
    if text.len() <= max_output {
        return Capped { output: text.to_string(), truncated: false };
    }
    let mut end = max_output;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    Capped { output: text[..end].to_string(), truncated: true }
}

/// The capped result of [`take`].
#[derive(Debug, Clone)]
struct Capped {
    output: String,
    truncated: bool,
}

/// The execution verdict a stage reads off a slice (HARBOR POST PART 4 §4.2): output that
/// is only the echo of the command — identical to what was sent — proves nothing and
/// reads [`Inconclusive`](ExecutionProof::Inconclusive), never `Proved`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionProof {
    /// The slice carries content the command produced.
    Proved,
    /// The slice is empty: the primitive returned nothing between the markers.
    Failed,
    /// The slice repeats the echoed input: the primitive reflected, it did not run.
    Inconclusive,
}

/// Classifies `slice` against `echo` — the command text the primitive is known to echo.
/// A slice that differs from the echo (including slices that merely *contain* new
/// content) is [`Proved`](ExecutionProof::Proved); an empty slice is `Failed`; a slice
/// equal to the echoed text is `Inconclusive`.
#[must_use]
pub fn execution_proof(slice: &str, echo: &str) -> ExecutionProof {
    let s = slice.trim();
    let e = echo.trim();
    if s.is_empty() {
        return ExecutionProof::Failed;
    }
    if s == e {
        return ExecutionProof::Inconclusive;
    }
    ExecutionProof::Proved
}

/// The proof of a framing round-trip: frame `text`, slice it back, verify the content.
/// Used by the tests and by the blind-mode round-trip check.
pub fn roundtrip(text: &str, max_output: usize) -> Result<String> {
    let nonce = Nonce::fresh();
    let begin = nonce.begin();
    let end = nonce.end();
    let raw = format!("noise\n{begin}\n{text}\n{end}\nnoise");
    let s = slice(&raw, &begin, &end, max_output);
    if s.anomalies.iter().any(|a| a == "no-begin-marker") {
        return Err(Error::data("frame", "begin marker lost"));
    }
    Ok(s.output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_extracts_between_markers() {
        let s = slice("before\nHPRBab\noutput here\nHPREab\nafter", "HPRBab", "HPREab", 65_536);
        assert_eq!(s.output, "output here");
        assert!(s.anomalies.is_empty());
        assert!(!s.truncated);
    }

    #[test]
    fn missing_markers_are_anomalies_not_errors() {
        let s = slice("nothing", "HPRBab", "HPREab", 65_536);
        assert_eq!(s.anomalies, vec!["no-begin-marker".to_string()]);
        let s2 = slice("HPRBab\npartial", "HPRBab", "HPREab", 65_536);
        assert_eq!(s2.output, "partial");
        assert_eq!(s2.anomalies, vec!["no-end-marker".to_string()]);
    }

    #[test]
    fn anomalies_flag_ansi_nul_crlf() {
        let s = slice("HPRBab\u{1b}[31mred\u{1b}[0m\nHPREab", "HPRBab", "HPREab", 65_536);
        assert!(s.anomalies.contains(&"ansi".to_string()));
        let s2 = slice("HPRBab\na\0b\r\nHPREab", "HPRBab", "HPREab", 65_536);
        assert!(s2.anomalies.contains(&"nul".to_string()));
        assert!(s2.anomalies.contains(&"crlf".to_string()));
    }

    #[test]
    fn truncation_caps_the_slice() {
        let raw = format!("HPRBab\n{}\nHPREab", "x".repeat(100));
        let s = slice(&raw, "HPRBab", "HPREab", 10);
        assert!(s.truncated);
        assert_eq!(s.output.len(), 10);
    }

    #[test]
    fn echo_identical_is_inconclusive() {
        assert_eq!(execution_proof("id", "id"), ExecutionProof::Inconclusive);
        assert_eq!(execution_proof("", "id"), ExecutionProof::Failed);
        assert_eq!(execution_proof("uid=0(root)", "id"), ExecutionProof::Proved);
    }

    #[test]
    fn roundtrip_survives_noise() {
        let out = roundtrip("héllo", 65_536).unwrap();
        assert_eq!(out, "héllo");
    }
}