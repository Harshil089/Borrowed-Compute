//! Tool-specific field extraction (PART 5): each catalog output format's transcript
//! shape, mapped into flat [`Observation`] fields. All reuse the bounded JSONL and
//! line parsers underneath, so the caps hold here too; all are total — hostile
//! bytes yield skipped counts, never panics.

use serde_json::Value;

use super::jsonl::{self, FIELD_CAP};
use super::{lines, Observation};

/// One transcript's parse result, in the tuple shape [`super::parse_for`] returns.
pub type ToolResult = (Vec<Observation>, usize, bool);

/// Renders a nested JSON pointer's value as a bounded string, or `None`.
fn pointer(value: &Value, ptr: &str) -> Option<String> {
    let rendered = match value.pointer(ptr)? {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                if let Value::String(s) = item {
                    if !out.is_empty() {
                        out.push(',');
                    }
                    out.push_str(s);
                }
            }
            out
        }
        _ => return None,
    };
    Some(rendered.chars().take(FIELD_CAP).collect())
}

/// nuclei `-jsonl`: one finding per line. Severity and template are the fields the
/// gate and the blast-class mapping (§4.3) read.
pub fn nuclei(tool: &str, target: &str, raw_ref: &str, text: &str) -> ToolResult {
    let mut observations = Vec::new();
    let mut skipped = 0;
    let mut capped = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if observations.len() >= jsonl::RECORD_CAP {
            capped = true;
            break;
        }
        let value: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let Some(template) = value.get("template-id").and_then(Value::as_str) else {
            // Valid JSON, not a finding record: counted, never guessed at.
            skipped += 1;
            continue;
        };
        let matched = value.get("matched-at").and_then(Value::as_str).or_else(|| value.get("host").and_then(Value::as_str)).map(str::to_string);
        let obs = Observation::new(tool, "finding", target, raw_ref)
            .with_field("template", template)
            .with_optional_field("name", pointer(&value, "/info/name"))
            .with_optional_field("severity", pointer(&value, "/info/severity"))
            .with_optional_field("matched", matched);
        observations.push(obs);
    }
    (observations, skipped, capped)
}

/// httpx `-json`: one asset per line. The primary source of `Asset` records (§4.1).
pub fn httpx(tool: &str, target: &str, raw_ref: &str, text: &str) -> ToolResult {
    let r = jsonl::parse(tool, target, raw_ref, text, |v| {
        Some((
            "asset".to_string(),
            vec![
                ("url".to_string(), v.get("input").and_then(Value::as_str).unwrap_or("").chars().take(FIELD_CAP).collect()),
                ("status".to_string(), pointer(v, "/status-code").unwrap_or_default()),
                ("title".to_string(), pointer(v, "/title").unwrap_or_default()),
                ("webserver".to_string(), pointer(v, "/webserver").unwrap_or_default()),
                ("tech".to_string(), pointer(v, "/tech").unwrap_or_default()),
                ("scheme".to_string(), pointer(v, "/scheme").unwrap_or_default()),
            ],
        ))
    });
    (r.observations, r.skipped, r.capped)
}

/// ffuf `-json`: one discovered path per line.
pub fn ffuf(tool: &str, target: &str, raw_ref: &str, text: &str) -> ToolResult {
    let r = jsonl::parse(tool, target, raw_ref, text, |v| {
        let url = pointer(v, "/input/url");
        url.map(|url| {
            let mut fields = vec![("url".to_string(), url)];
            for key in ["status", "length", "words", "lines"] {
                if let Some(value) = pointer(v, &format!("/{key}")) {
                    fields.push((key.to_string(), value));
                }
            }
            ("path".to_string(), fields)
        })
    });
    (r.observations, r.skipped, r.capped)
}

/// arjun `-oJ`: one JSON object mapping URL → parameter name → parameter values.
pub fn arjun(tool: &str, target: &str, raw_ref: &str, text: &str) -> ToolResult {
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return (Vec::new(), 1, false),
    };
    let mut observations = Vec::new();
    if let Some(map) = value.as_object() {
        for (url, params) in map {
            let mut fields = Vec::new();
            if let Value::Object(inner) = params {
                for (name, values) in inner {
                    let rendered: Vec<String> = match values {
                        Value::Array(items) => items.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                        other => vec![other.to_string()],
                    };
                    let joined: String = rendered.join(",").chars().take(FIELD_CAP).collect();
                    fields.push((name.clone(), joined));
                }
            }
            let mut obs = Observation::new(tool, "params", target, raw_ref).with_field("url", url.chars().take(FIELD_CAP).collect::<String>());
            for (k, v) in fields {
                obs = obs.with_field(k, v);
            }
            observations.push(obs);
        }
    }
    (observations, 0, false)
}

/// trufflehog `--json`: one secret finding per line.
pub fn trufflehog(tool: &str, target: &str, raw_ref: &str, text: &str) -> ToolResult {
    let r = jsonl::parse(tool, target, raw_ref, text, |v| {
        let detector = v.get("DetectorName").and_then(Value::as_str);
        detector.map(|_d| ("secret".to_string(), jsonl::string_fields(v)))
    });
    (r.observations, r.skipped, r.capped)
}

/// sqlmap: the log, not stdout (§4.4) — lines with a known signal become records;
/// everything else is noise the parser does not guess at.
pub fn sqlmap(tool: &str, target: &str, raw_ref: &str, text: &str) -> ToolResult {
    let mut observations = Vec::new();
    let mut skipped = 0;
    let mut capped = false;
    for line in text.lines() {
        if observations.len() >= lines::LINE_CAP {
            capped = true;
            break;
        }
        let trimmed = line.trim();
        let (kind, value) = if trimmed.contains("is vulnerable") {
            ("sqli", trimmed)
        } else if let Some(rest) = trimmed.strip_prefix("[INFO] the back-end DBMS is ") {
            ("dbms", rest)
        } else {
            skipped += 1;
            continue;
        };
        observations.push(Observation::new(tool, kind, target, raw_ref).with_field("line", value.chars().take(FIELD_CAP).collect::<String>()));
    }
    (observations, skipped, capped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nuclei_lines_yield_findings() {
        let text = "{\"template-id\":\"cve-2021-1\",\"info\":{\"name\":\"X\",\"severity\":\"high\"},\"matched-at\":\"https://t/a\"}\n";
        let (obs, skipped, _) = nuclei("nuclei", "https://t", "blake3:x", text);
        assert_eq!(obs.len(), 1);
        assert_eq!(skipped, 0);
        assert_eq!(obs[0].kind, "finding");
        assert_eq!(obs[0].fields["severity"], "high");
        assert_eq!(obs[0].fields["matched"], "https://t/a");
    }

    #[test]
    fn httpx_lines_yield_assets() {
        let text = "{\"input\":\"https://t\",\"status-code\":200,\"title\":\"Hi\",\"tech\":[\"nginx\",\"php\"]}\n";
        let (obs, _, _) = httpx("httpx", "https://t", "blake3:x", text);
        assert_eq!(obs[0].fields["tech"], "nginx,php");
        assert_eq!(obs[0].fields["status"], "200");
    }

    #[test]
    fn ffuf_lines_yield_paths() {
        let text = "{\"input\":{\"url\":\"https://t/admin\"},\"status\":200,\"length\":10}\n";
        let (obs, _, _) = ffuf("ffuf", "https://t", "blake3:x", text);
        assert_eq!(obs[0].fields["url"], "https://t/admin");
        assert_eq!(obs[0].fields["status"], "200");
    }

    #[test]
    fn sqlmap_log_lines() {
        let text = "[INFO] testing\n[INFO] the back-end DBMS is MySQL\nparameter 'id' is vulnerable\n";
        let (obs, skipped, _) = sqlmap("sqlmap", "https://t", "blake3:x", text);
        assert_eq!(obs.len(), 2);
        assert_eq!(skipped, 1);
        assert_eq!(obs[0].kind, "dbms");
        assert_eq!(obs[1].kind, "sqli");
    }

    #[test]
    fn arjun_object() {
        let text = "{\"https://t/x\":{\"FUZZ\":[\"a\",\"b\"]}}";
        let (obs, _, _) = arjun("arjun", "https://t", "blake3:x", text);
        assert_eq!(obs[0].fields["FUZZ"], "a,b");
    }

    /// The 60-second fuzz budget runs with `HARBOR_FUZZ_SECONDS=60`; hostile bytes
    /// through every extractor must not panic (PART 10.2).
    #[test]
    fn fuzz_bounded_inputs() {
        let seconds: u64 = std::env::var("HARBOR_FUZZ_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
        let start = std::time::Instant::now();
        let mut seed: u64 = 0xabc5_0000_1234_5678;
        while start.elapsed().as_secs() < seconds {
            let len = (seed % 4096) as usize;
            let mut bytes = vec![0u8; len];
            for b in &mut bytes {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *b = (seed >> 33) as u8;
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            nuclei("t", "target", "blake3:x", &text);
            httpx("t", "target", "blake3:x", &text);
            ffuf("t", "target", "blake3:x", &text);
            arjun("t", "target", "blake3:x", &text);
            trufflehog("t", "target", "blake3:x", &text);
            sqlmap("t", "target", "blake3:x", &text);
            let _ = lines::parse("t", "target", "blake3:x", &text, "host");
        }
    }
}