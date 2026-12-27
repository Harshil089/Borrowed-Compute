//! The JSONL parser (PART 5): one record per line, malformed lines skipped with a
//! counter, capped at [`RECORD_CAP`] records. Total by construction: every input
//! byte sequence yields a result, hostile lines are data, never control flow.

use serde_json::Value;

use super::super::Observation;

/// Hard cap on records per transcript (PART 5).
pub const RECORD_CAP: usize = 50_000;
/// Hard cap on one field value, so a hostile record cannot pin memory.
pub const FIELD_CAP: usize = 512;

/// The parsed transcript: observations, the count of malformed lines and whether
/// the record cap truncated the stream.
#[derive(Debug)]
pub struct JsonlResult {
    /// The normalized records.
    pub observations: Vec<Observation>,
    /// Malformed (or non-object) lines, skipped and counted, never silent.
    pub skipped: usize,
    /// True when [`RECORD_CAP`] stopped the parse.
    pub capped: bool,
}

/// Flattens one JSON value into bounded string fields: strings verbatim, numbers
/// and booleans rendered, nested objects and arrays skipped (depth is capped by
/// construction — no recursion into attacker-chosen depth).
pub fn string_fields(value: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(map) = value.as_object() {
        for (k, v) in map {
            let rendered = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            let rendered: String = rendered.chars().take(FIELD_CAP).collect();
            out.push((k.clone(), rendered));
        }
    }
    out
}

/// Parses a JSONL transcript. `extract` decides the record's `kind` and fields from
/// the parsed value; `None` skips the record (still valid JSON, just not one this
/// tool cares about — not counted as malformed).
pub fn parse<F>(tool: &str, target: &str, raw_ref: &str, text: &str, extract: F) -> JsonlResult
where
    F: Fn(&Value) -> Option<(String, Vec<(String, String)>)>,
{
    let mut result = JsonlResult {
        observations: Vec::new(),
        skipped: 0,
        capped: false,
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if result.observations.len() >= RECORD_CAP {
            result.capped = true;
            break;
        }
        let value: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                result.skipped += 1;
                continue;
            }
        };
        if let Some((kind, fields)) = extract(&value) {
            let mut obs = Observation::new(tool, kind, target, raw_ref);
            for (k, v) in fields {
                obs = obs.with_field(k, v);
            }
            result.observations.push(obs);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(v: &Value) -> Option<(String, Vec<(String, String)>)> {
        Some(("record".into(), string_fields(v)))
    }

    #[test]
    fn malformed_lines_are_skipped_and_counted() {
        let text = "{\"a\":1}\nnot json\n{\"b\":2}\n\n";
        let r = parse("t", "target", "blake3:x", text, identity);
        assert_eq!(r.observations.len(), 2);
        assert_eq!(r.skipped, 1);
        assert!(!r.capped);
    }

    #[test]
    fn hostile_bytes_never_panic() {
        let hostile = vec![0xffu8, 0, 1, 2, b'{', b'"', 0x80, b'}', b'\n'];
        let text = String::from_utf8_lossy(&hostile).into_owned();
        let r = parse("t", "target", "blake3:x", &text, identity);
        assert!(r.skipped >= 1 || r.observations.is_empty());
    }

    #[test]
    fn record_cap_truncates() {
        let line = "{\"a\":1}\n";
        let text = line.repeat(RECORD_CAP + 100);
        let r = parse("t", "target", "blake3:x", &text, identity);
        assert_eq!(r.observations.len(), RECORD_CAP);
        assert!(r.capped);
    }

    /// The 60-second fuzz budget runs with `HARBOR_FUZZ_SECONDS=60`; the default
    /// keeps CI fast (PART 10.2).
    #[test]
    fn fuzz_bounded_inputs() {
        let seconds: u64 = std::env::var("HARBOR_FUZZ_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
        let start = std::time::Instant::now();
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        while start.elapsed().as_secs() < seconds {
            let len = (seed % 4096) as usize;
            let mut bytes = vec![0u8; len];
            for b in &mut bytes {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *b = (seed >> 33) as u8;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let r = parse("t", "target", "blake3:x", &text, identity);
            assert!(r.observations.len() <= RECORD_CAP);
        }
    }
}