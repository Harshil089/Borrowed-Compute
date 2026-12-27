//! The plain-line parser (PART 5): one record per non-empty line, capped at
//! [`LINE_CAP`] lines with [`LINE_BYTES`] bytes each. Tools that print one host or
//! one port per line (subfinder, dnsx, naabu) go through here.

use super::super::Observation;

/// Hard cap on lines per transcript (PART 5).
pub const LINE_CAP: usize = 100_000;
/// Hard cap on one line's bytes.
pub const LINE_BYTES: usize = 4096;

/// The parsed transcript: observations, skipped (empty) lines and whether the line
/// cap truncated the stream.
#[derive(Debug)]
pub struct LinesResult {
    /// The normalized records.
    pub observations: Vec<Observation>,
    /// Empty lines, counted.
    pub skipped: usize,
    /// True when [`LINE_CAP`] stopped the parse.
    pub capped: bool,
}

/// Parses a line-per-record transcript into observations of `kind`.
pub fn parse(tool: &str, target: &str, raw_ref: &str, text: &str, kind: &str) -> LinesResult {
    let mut result = LinesResult {
        observations: Vec::new(),
        skipped: 0,
        capped: false,
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            result.skipped += 1;
            continue;
        }
        if result.observations.len() >= LINE_CAP {
            result.capped = true;
            break;
        }
        let bounded: String = line.chars().take(LINE_BYTES).collect();
        result.observations.push(Observation::new(tool, kind, target, raw_ref).with_field("value", bounded));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_become_records() {
        let r = parse("t", "target", "blake3:x", "a.example\nb.example\n\n", "host");
        assert_eq!(r.observations.len(), 2);
        assert_eq!(r.skipped, 1);
        assert_eq!(r.observations[0].fields["value"], "a.example");
    }

    #[test]
    fn long_lines_are_bounded() {
        let long = "x".repeat(LINE_BYTES * 2);
        let r = parse("t", "target", "blake3:x", &long, "host");
        assert_eq!(r.observations[0].fields["value"].len(), LINE_BYTES);
    }

    #[test]
    fn line_cap_truncates() {
        let text = "a\n".repeat(LINE_CAP + 10);
        let r = parse("t", "target", "blake3:x", &text, "host");
        assert_eq!(r.observations.len(), LINE_CAP);
        assert!(r.capped);
    }

    /// The 60-second fuzz budget runs with `HARBOR_FUZZ_SECONDS=60`.
    #[test]
    fn fuzz_bounded_inputs() {
        let seconds: u64 = std::env::var("HARBOR_FUZZ_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
        let start = std::time::Instant::now();
        let mut seed: u64 = 0xd6e8_feb8_6659_fd93;
        while start.elapsed().as_secs() < seconds {
            let len = (seed % 8192) as usize;
            let mut bytes = vec![0u8; len];
            for b in &mut bytes {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *b = (seed >> 33) as u8;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let r = parse("t", "target", "blake3:x", &text, "host");
            assert!(r.observations.len() <= LINE_CAP);
        }
    }
}