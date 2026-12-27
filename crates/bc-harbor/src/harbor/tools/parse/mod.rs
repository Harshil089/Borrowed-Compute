//! The parsers (PART 5): one per output format, pure, total and fixture-tested.
//! Rules: bounded reads (50k JSONL records, 100k lines of 4 KiB), malformed input
//! skipped with a counter, never a panic — a parser that panics on hostile output
//! is a bug. Every emitted [`Observation`] carries [`Confidence::External`].

pub mod jsonl;
pub mod lines;
pub mod tool;

use super::manifest::Manifest;
use super::Observation;

/// Dispatches one transcript through the parser the manifest's `output_format`
/// selects. Unknown formats yield no records (never a panic, never a guess): the
/// run completes, the absence of parsing is visible in the counts.
pub fn parse_for(manifest: &Manifest, text: &str, target: &str, raw_ref: &str) -> (Vec<Observation>, usize, bool) {
    match manifest.output_format.as_str() {
        "nuclei" => tool::nuclei(&manifest.id, target, raw_ref, text),
        "httpx" => tool::httpx(&manifest.id, target, raw_ref, text),
        "ffuf" => tool::ffuf(&manifest.id, target, raw_ref, text),
        "arjun" => tool::arjun(&manifest.id, target, raw_ref, text),
        "trufflehog" => tool::trufflehog(&manifest.id, target, raw_ref, text),
        "sqlmap" => tool::sqlmap(&manifest.id, target, raw_ref, text),
        "jsonl" => {
            let r = jsonl::parse(&manifest.id, target, raw_ref, text, |v| {
                let kind = v.get("type").and_then(serde_json::Value::as_str).unwrap_or("record");
                Some((kind.to_string(), jsonl::string_fields(v)))
            });
            (r.observations, r.skipped, r.capped)
        }
        "lines" => {
            let r = lines::parse(&manifest.id, target, raw_ref, text, "record");
            (r.observations, r.skipped, r.capped)
        }
        _ => (Vec::new(), 0, false),
    }
}