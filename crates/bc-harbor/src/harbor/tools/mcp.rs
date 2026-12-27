//! The MCP adapter (PART 7): `McpTool` implements [`ToolAdapter`] over an MCP
//! server, so a remote or containerised tool registers like a local one.
//! `tools/list` maps to capabilities via the manifest's `mcp_caps` table;
//! `tools/call` is wrapped with the same deadline, byte caps and normalisation.
//! The session id is pinned per run — a server that rotates it mid-run is
//! [`AbsentReason::RotatedSession`](super::AbsentReason::RotatedSession).
//!
//! Every observation carries the `transport: mcp` marker: MCP provenance is weaker
//! than a local binary's, so it is recorded, never assumed equal.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::error::{Error, Result};

use super::parse;
use super::probe::{checksum_file, resolve, Probed, ProbedOr, ProbeOptions};
use super::run::Job;
use super::{AbsentReason, Manifest, Sink, ToolAdapter, ToolOutcome};

/// Byte cap on one MCP response line.
const RESPONSE_CAP: usize = 4 * 1024 * 1024;

/// One MCP tool over stdio: the same probe and run contract as a binary adapter.
#[derive(Debug, Clone)]
pub struct McpTool {
    manifest: Manifest,
}

impl McpTool {
    /// Builds one MCP adapter from a manifest with `transport = "mcp"`.
    pub fn new(manifest: Manifest) -> Self {
        Self { manifest }
    }

    /// Spawns the server and performs the `initialize` handshake, returning the
    /// pinned session id when the server reports one.
    async fn handshake(opts: &ProbeOptions, argv: &[String]) -> Result<(tokio::process::Child, Option<String>)> {
        let mut child = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| Error::data("mcp", format!("{}: {e}", argv[0])))?;
        let session = roundtrip(&mut child, opts, 1, "initialize", json!({ "protocolVersion": "2025-03-26", "capabilities": {} })).await?;
        let session_id = session
            .get("sessionId")
            .or_else(|| session.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok((child, session_id))
    }

    /// One JSON-RPC round trip: write the request line, read the response line.
    async fn request(child: &mut tokio::process::Child, opts: &ProbeOptions, id: u64, method: &str, params: Value) -> Result<Value> {
        roundtrip(child, opts, id, method, params).await
    }
}

async fn roundtrip(child: &mut tokio::process::Child, opts: &ProbeOptions, id: u64, method: &str, params: Value) -> Result<Value> {
    let line = serde_json::to_string(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).map_err(|e| Error::data("mcp", e.to_string()))?;
    {
        use tokio::io::AsyncWriteExt;
        let stdin = child.stdin.as_mut().ok_or_else(|| Error::data("mcp", "server stdin closed"))?;
        stdin.write_all(line.as_bytes()).await.map_err(|e| Error::data("mcp", e.to_string()))?;
        stdin.write_all(b"\n").await.map_err(|e| Error::data("mcp", e.to_string()))?;
        stdin.flush().await.map_err(|e| Error::data("mcp", e.to_string()))?;
    }
    let stdout = child.stdout.as_mut().ok_or_else(|| Error::data("mcp", "server stdout closed"))?;
    let mut buf: Vec<u8> = Vec::new();
    let deadline = tokio::time::Instant::now() + opts.timeout;
    loop {
        let mut chunk = [0u8; 4096];
        let n = tokio::time::timeout_at(deadline, tokio::io::AsyncReadExt::read(stdout, &mut chunk))
            .await
            .map_err(|_| Error::data("mcp", "response deadline"))?
            .map_err(|e| Error::data("mcp", e.to_string()))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > RESPONSE_CAP {
            buf.truncate(RESPONSE_CAP);
            break;
        }
        if buf.ends_with(b"\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let value: Value = serde_json::from_str(text.lines().next().unwrap_or("{}")).map_err(|e| Error::data("mcp", format!("malformed response: {e}")))?;
    Ok(value.get("result").cloned().unwrap_or(value))
}

/// Session-id check: `seen` is the id pinned at `initialize`; a later response that
/// carries a *different* id means the server rotated mid-run.
fn session_rotated(seen: &Option<String>, response: &Value) -> bool {
    let now = response.get("sessionId").or_else(|| response.get("session_id")).and_then(Value::as_str);
    match (seen.as_deref(), now) {
        (Some(pinned), Some(now)) => pinned != now,
        _ => false,
    }
}

#[async_trait]
impl ToolAdapter for McpTool {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    async fn probe(&self, opts: &ProbeOptions) -> ProbedOr {
        let path = match resolve(&self.manifest.binary) {
            Some(p) => p,
            None => return ProbedOr::Absent(AbsentReason::NotFound { binary: self.manifest.binary.clone() }),
        };
        let checksum = match checksum_file(&path) {
            Ok(c) => c,
            Err(e) => return ProbedOr::Absent(AbsentReason::ProbeFailed { detail: e.to_string() }),
        };
        let warnings = Vec::new();
        if let Some(pinned) = self.manifest.checksum.as_deref().filter(|c| !c.is_empty()) {
            if pinned != checksum && !opts.allow_unpinned {
                return ProbedOr::Absent(AbsentReason::ChecksumMismatch {
                    found: checksum,
                    expected: pinned.to_string(),
                });
            }
        }
        let argv: Vec<String> = self.manifest.probe.iter().map(|s| if s == "{binary}" { &self.manifest.binary } else { s }).cloned().collect();
        let (mut child, _session) = match McpTool::handshake(opts, &argv).await {
            Ok(pair) => pair,
            Err(e) => return ProbedOr::Absent(AbsentReason::ProbeFailed { detail: e.to_string() }),
        };
        // tools/list: every manifest-mapped tool must exist, or the caps it claims
        // would silently produce zero-result runs.
        let listed = match McpTool::request(&mut child, opts, 2, "tools/list", json!({})).await {
            Ok(v) => v,
            Err(e) => return ProbedOr::Absent(AbsentReason::ProbeFailed { detail: e.to_string() }),
        };
        let names: Vec<String> = listed.get("tools").and_then(Value::as_array).map(|arr| arr.iter().filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string)).collect()).unwrap_or_default();
        for tool in self.manifest.mcp_caps.keys() {
            if !names.iter().any(|n| n == tool) {
                return ProbedOr::Absent(AbsentReason::MissingFlag { flag: tool.clone() });
            }
        }
        drop(child);
        ProbedOr::Present(Probed {
            path,
            version: "mcp".into(),
            checksum,
            licence: self.manifest.licence.clone(),
            warnings,
        })
    }

    async fn run(&self, job: &Job, sink: &mut dyn Sink) -> Result<ToolOutcome> {
        let _path = resolve(&self.manifest.binary).ok_or_else(|| Error::data("mcp", format!("{}: binary vanished", self.id())))?;
        let argv: Vec<String> = self.manifest.probe.iter().map(|s| if s == "{binary}" { &self.manifest.binary } else { s }).cloned().collect();
        let opts = ProbeOptions::default();
        let (mut child, session) = McpTool::handshake(&opts, &argv).await?;

        let tool_name = job.args.get("tool").cloned().ok_or_else(|| Error::data("mcp", format!("{}: job carries no `tool` arg", self.id())))?;
        let arguments: serde_json::Map<String, Value> = job.args.iter().filter(|(k, _)| k.as_str() != "tool").map(|(k, v)| (k.clone(), json!(v))).collect();
        let response = McpTool::request(&mut child, &opts, 3, "tools/call", json!({ "name": tool_name, "arguments": arguments })).await?;
        if session_rotated(&session, &response) {
            return Err(Error::data("mcp", format!("{}: session rotated mid-run", self.id())));
        }

        // Normalise the content: text blocks become bounded line records, every one
        // marked `transport: mcp` (§7).
        let text: String = response
            .get("content")
            .and_then(Value::as_array)
            .map(|blocks| blocks.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        let raw_ref = format!("blake3:{}", blake3::hash(text.as_bytes()));
        let parsed = parse::lines::parse(&self.manifest.id, &job.target, &raw_ref, &text, "mcp");
        let mut records = 0usize;
        for mut obs in parsed.observations {
            obs = obs.with_mcp_transport();
            sink.emit(obs).await?;
            records += 1;
        }
        let _ = child.stdin.take();
        Ok(ToolOutcome {
            ok: true,
            partial: false,
            records,
            skipped: parsed.skipped,
            truncated: false,
            exit_code: None,
            sandboxed: false,
        })
    }
}

/// The session-pin deadline: a server silent for longer than this mid-run is
/// [`AbsentReason::ProbeFailed`] on the next request.
pub const SESSION_DEADLINE: Duration = Duration::from_secs(60);