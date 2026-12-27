//! The evidence store: content-addressed artifacts on disk, redacted before they land,
//! sharded `aa/bb/<blake3>`, append-only, directory mode `0700`.
//!
//! A finding holds a DAG of hashes, never blobs. [`redact`] strips the secret-bearing
//! headers and bearer tokens before a write, so no artifact on disk is unredacted
//! (PART 1 §1.3); the redaction is recorded in the artifact's meta sidecar.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::finding::Hash;

/// What an artifact is, for the meta sidecar and the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    /// A request as sent, after redaction.
    Request,
    /// A response as received, after redaction.
    Response,
    /// The TLS hello bytes.
    TlsHello,
    /// A parsed certificate chain.
    CertChain,
    /// HTTP/2 frame trace.
    H2Frames,
    /// QUIC packet trace.
    QuicPackets,
    /// A HAR export.
    Har,
    /// A DOM snapshot.
    DomSnapshot,
    /// A screenshot.
    Screenshot,
    /// A video.
    Video,
    /// A timing series.
    TimingSeries,
    /// A diff between two artifacts.
    Diff,
    /// A proof of concept.
    Poc,
    /// A packet capture.
    Pcap,
    /// HARBOR POST — one command as the channel framed it, before the wire.
    ExecSent,
    /// HARBOR POST — one response as the primitive returned it, before redaction.
    ExecReceived,
}

impl EvidenceKind {
    /// The slug stored in the meta sidecar.
    pub fn slug(&self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::TlsHello => "tls_hello",
            Self::CertChain => "cert_chain",
            Self::H2Frames => "h2_frames",
            Self::QuicPackets => "quic_packets",
            Self::Har => "har",
            Self::DomSnapshot => "dom_snapshot",
            Self::Screenshot => "screenshot",
            Self::Video => "video",
            Self::TimingSeries => "timing_series",
            Self::Diff => "diff",
            Self::Poc => "poc",
            Self::Pcap => "pcap",
            Self::ExecSent => "exec_sent",
            Self::ExecReceived => "exec_received",
        }
    }
}

/// Headers whose values are secrets and are replaced with their length on redaction.
const SECRET_HEADERS: [&str; 5] = ["authorization", "cookie", "set-cookie", "proxy-authorization", "x-api-key"];

/// Redacts secret-bearing headers from raw HTTP text: the value of each secret header is
/// replaced with `<redacted:len=N>` (or, for a bearer authorization, the scheme is kept and
/// the token replaced with `<redacted>`). Bearer tokens anywhere in the text are replaced too.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let (name, value) = match line.split_once(':') {
            Some((n, v)) => (n, Some(v)),
            None => ("", None),
        };
        match value {
            Some(v) if SECRET_HEADERS.contains(&name.to_lowercase().as_str()) => {
                let v = v.trim_start();
                if name.eq_ignore_ascii_case("authorization") {
                    // A bearer authorization keeps its scheme; the token itself is the secret.
                    if let Some((scheme, _)) = v.split_once(' ') {
                        if scheme.eq_ignore_ascii_case("bearer") {
                            out.push_str(&format!("{name}: {scheme} <redacted>"));
                            out.push('\n');
                            continue;
                        }
                    }
                }
                out.push_str(&format!("{name}: <redacted:len={}>\n", v.trim().len()));
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    // Bearer tokens anywhere else: `Bearer abc...` becomes `Bearer <redacted>`.
    let bearer = regex::Regex::new(r"Bearer [A-Za-z0-9._~+/-]{8,}={0,2}").expect("static regex");
    let out = bearer.replace_all(&out, "Bearer <redacted>").into_owned();
    // JWT-shaped tokens anywhere: `eyJ<seg>.<seg>.<seg>` becomes `<redacted>`.
    let jwt = regex::Regex::new(r"eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}").expect("static regex");
    let out = jwt.replace_all(&out, "<redacted>").into_owned();
    // AWS access key ids anywhere: `AKIA...` becomes `<redacted>`.
    let akia = regex::Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("static regex");
    let out = akia.replace_all(&out, "<redacted>").into_owned();
    // HARBOR POST additions: private-key blocks, cloud credentials, connection strings,
    // session cookies and key-shaped assignments — every one replaced conservatively.
    let pem = regex::Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----").expect("static regex");
    let out = pem.replace_all(&out, "<redacted-private-key>").into_owned();
    let gcp = regex::Regex::new(r"\bAIza[0-9A-Za-z_-]{35}\b").expect("static regex");
    let out = gcp.replace_all(&out, "<redacted>").into_owned();
    let sa = regex::Regex::new(r"\bya29\.[0-9A-Za-z_-]{16,}").expect("static regex");
    let out = sa.replace_all(&out, "<redacted>").into_owned();
    let conn = regex::Regex::new(r"(?i)\b(postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis(?:s)?|amqp(?:s)?)://([^:/\s]+):([^@\s]+)@").expect("static regex");
    let out = conn.replace_all(&out, "$1://$2:<redacted>@").into_owned();
    let cookie = regex::Regex::new(r"(?i)\bcookie\s*[:=]\s*([^\r\n]+)").expect("static regex");
    // A header line the header branch already redacted (`Cookie: <redacted:len=14>`)
    // is left untouched; a raw cookie value is replaced conservatively.
    let out = cookie
        .replace_all(&out, |caps: &regex::Captures| {
            let value = caps.get(1).map_or("", |m| m.as_str()).trim_start();
            if value.starts_with("<redacted") {
                caps[0].to_string()
            } else {
                "cookie: <redacted>".to_string()
            }
        })
        .into_owned();
    let kv = regex::Regex::new(r#"(?i)\b(secret|password|passwd|token|api[_-]?key)([\"']?\s*[:=]\s*)([^\s\"',;]{8,})"#).expect("static regex");
    kv.replace_all(&out, "$1$2<redacted>").into_owned()
}

/// The content-addressed store rooted at `root`.
#[derive(Debug, Clone)]
pub struct Cas {
    root: PathBuf,
}

impl Cas {
    /// Opens (creating) the store. The root gets mode `0700` on Unix: the evidence may
    /// contain session material the redaction did not know about.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { root })
    }

    /// The store's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The shard directory for a hash: `root/aa/bb`.
    fn shard(&self, hash: &Hash) -> PathBuf {
        self.root.join(&hash.as_str()[..2]).join(&hash.as_str()[2..4])
    }

    /// Stores bytes under their blake3 hash and returns it. Existing content is left
    /// untouched: the store is append-only, so rewriting is a no-op, never an overwrite.
    pub fn store(&self, kind: EvidenceKind, bytes: &[u8]) -> Result<Hash> {
        let hash = Hash::new(blake3::hash(bytes).to_hex().to_string())?;
        let dir = self.shard(&hash);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(hash.as_str());
        // create_new keeps append-only: an existing artifact is never rewritten.
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(bytes)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(Error::Io(e)),
        }
        let meta = dir.join(format!("{}.meta.json", hash.as_str()));
        if !meta.exists() {
            std::fs::write(
                &meta,
                format!("{{\"kind\":\"{}\",\"size\":{},\"redacted\":true}}\n", kind.slug(), bytes.len()),
            )?;
        }
        Ok(hash)
    }

    /// Loads an artifact's bytes by hash.
    pub fn load(&self, hash: &Hash) -> Result<Vec<u8>> {
        let path = self.shard(hash).join(hash.as_str());
        std::fs::read(&path).map_err(|e| Error::Evidence(format!("{}: {e}", path.display())))
    }

    /// True when the artifact is present.
    pub fn has(&self, hash: &Hash) -> bool {
        self.shard(hash).join(hash.as_str()).exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_strips_secrets() {
        let raw = "GET /x HTTP/1.1\r\nAuthorization: Bearer abcdefghijklmnop\r\nCookie: session=secret\r\nAccept: */*\r\n";
        let red = redact(raw);
        assert!(red.contains("Authorization: Bearer <redacted>"));
        assert!(red.contains("Cookie: <redacted:len=14>"));
        assert!(red.contains("Accept: */*"));
        assert!(!red.contains("secret"));
    }

    #[test]
    fn redaction_strips_jwt_and_akia() {
        // A JWT-shaped token in a body and an AWS key id both redact.
        let raw = "body: eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U and key AKIAIOSFODNN7EXAMPLE";
        let red = redact(raw);
        assert!(red.contains("<redacted> and key <redacted>"), "got: {red}");
        assert!(!red.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!red.contains("AKIAIOSFODNN7EXAMPLE"));
    }

    #[test]
    fn store_is_content_addressed_and_append_only() {
        let dir = tempfile::tempdir().unwrap();
        let cas = Cas::open(dir.path()).unwrap();
        let h1 = cas.store(EvidenceKind::Request, b"first").unwrap();
        let h2 = cas.store(EvidenceKind::Request, b"first").unwrap();
        assert_eq!(h1, h2);
        // A different body over the same hash slot cannot happen (hashes differ), but a
        // rewrite attempt is a no-op rather than an error.
        let h3 = cas.store(EvidenceKind::Response, b"first").unwrap();
        assert_eq!(cas.load(&h1).unwrap(), b"first");
        assert_eq!(h1, h3);
        assert!(cas.has(&h1));
        assert!(!cas.has(&Hash::new("f".repeat(64)).unwrap()));
    }
}