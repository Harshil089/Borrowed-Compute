//! Probing (PART 2.4): resolve the binary, run the manifest's `probe` argv, parse
//! and range-check the version, verify the pinned checksum and scan `--help` for
//! every mapped flag. Any failure is a typed [`AbsentReason`], never an error —
//! absence is a capability the plan routes around.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::Result;

use super::manifest::Manifest;
use super::{AbsentReason, Cap};

/// The outcome of a probe: the provenance record, or a typed absence.
#[derive(Debug, Clone)]
pub enum ProbedOr {
    /// Present: the resolved path, version string, computed checksum and licence.
    Present(Probed),
    /// Absent, with the typed reason (§0.5.4).
    Absent(AbsentReason),
}

impl ProbedOr {
    /// The [`Probed`] when present.
    pub fn probed(&self) -> Option<&Probed> {
        match self {
            Self::Present(p) => Some(p),
            Self::Absent(_) => None,
        }
    }

    /// The [`AbsentReason`] when absent.
    pub fn reason(&self) -> Option<&AbsentReason> {
        match self {
            Self::Present(_) => None,
            Self::Absent(r) => Some(r),
        }
    }

    /// True when the probe succeeded (the manifest's caps are covered by it).
    pub fn covers(&self) -> bool {
        matches!(self, Self::Present(_))
    }
}

/// The provenance record of a present tool (§0.4): resolved path, version string,
/// computed checksum, licence and any downgraded warnings.
#[derive(Debug, Clone)]
pub struct Probed {
    /// The resolved binary path.
    pub path: PathBuf,
    /// The version string the tool reported.
    pub version: String,
    /// `blake3:<hex>` of the resolved binary.
    pub checksum: String,
    /// The licence from the manifest.
    pub licence: String,
    /// Warnings that did not degrade the tool (e.g. an `--allow-unpinned` checksum
    /// mismatch).
    pub warnings: Vec<String>,
}

/// Errors the probe can hit before an absence is decided. These surface as
/// [`AbsentReason::ProbeFailed`], never escape to the caller: `Absent` is not an
/// error (§2.4).
#[derive(Debug, Clone)]
pub struct ProbeError(pub AbsentReason);

/// Probe options: `--allow-unpinned` downgrades a checksum mismatch to a warning.
#[derive(Debug, Clone)]
pub struct ProbeOptions {
    /// Downgrade a pinned-checksum mismatch to a recorded warning (PART 8).
    pub allow_unpinned: bool,
    /// Per-command deadline.
    pub timeout: Duration,
    /// Byte cap on probe output.
    pub cap: usize,
}

impl Default for ProbeOptions {
    fn default() -> Self {
        Self {
            allow_unpinned: false,
            timeout: Duration::from_secs(10),
            cap: 1 << 20,
        }
    }
}

impl ProbeOptions {
    pub(crate) fn default_with(allow_unpinned: bool) -> Self {
        Self {
            allow_unpinned,
            ..Self::default()
        }
    }
}

/// Resolves `binary` against `PATH`, first existing executable wins. Returns `None`
/// when the name contains a slash and the path does not exist, or when no `PATH`
/// entry carries it.
pub fn resolve(binary: &str) -> Option<PathBuf> {
    let candidate = Path::new(binary);
    if binary.contains('/') {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let own = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&own) {
        let full = dir.join(candidate);
        if is_executable(&full) {
            return Some(full);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// The first semver-looking token in `text`, normalised to `major.minor.patch`.
/// Tools report versions with stray prefixes (`v`, build metadata); anything that
/// does not parse yields `None`.
pub fn parse_version(text: &str) -> Option<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(\d+)\.(\d+)\.(\d+)").expect("valid regex"));
    let caps = re.captures(text)?;
    Some(format!("{}.{}.{}", &caps[1], &caps[2], &caps[3]))
}

/// Computes `blake3:<hex>` over a file, streaming (bounded memory).
pub fn checksum_file(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path).map_err(|e| crate::error::Error::data("checksum", format!("{}: {e}", path.display())))?;
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf).map_err(|e| crate::error::Error::data("checksum", e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("blake3:{}", hasher.finalize()))
}

/// Runs a probe argv and returns its combined output, bounded and deadline-capped.
async fn probe_output(argv: &[String], opts: &ProbeOptions) -> std::io::Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new(&argv[0]);
    if argv.len() > 1 {
        cmd.args(&argv[1..]);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(opts.timeout, cmd.output()).await.map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "probe deadline"))??;
    Ok(out)
}

fn bounded(text: &[u8], cap: usize) -> String {
    let cut = &text[..text.len().min(cap)];
    String::from_utf8_lossy(cut).into_owned()
}

/// Probes one manifest end to end (§2.4): resolve, version range, checksum, and the
/// `--help` flag scan. Every failure path yields [`ProbedOr::Absent`].
pub async fn probe_manifest(manifest: &Manifest, opts: &ProbeOptions) -> ProbedOr {
    let path = match resolve(&manifest.binary) {
        Some(p) => p,
        None => return ProbedOr::Absent(AbsentReason::NotFound { binary: manifest.binary.clone() }),
    };

    // The version: run the probe argv, parse, range-check.
    let probe_argv: Vec<String> = manifest.probe.iter().map(|s| {
        if s == "{binary}" { &manifest.binary } else { s }
    }).cloned().collect();
    let out = match probe_output(&probe_argv, opts).await {
        Ok(o) => o,
        Err(e) => return ProbedOr::Absent(AbsentReason::ProbeFailed { detail: e.to_string() }),
    };
    let combined = format!("{}{}", bounded(&out.stdout, opts.cap), bounded(&out.stderr, opts.cap));
    let version = match parse_version(&combined) {
        Some(v) => v,
        None => return ProbedOr::Absent(AbsentReason::ProbeFailed { detail: "no version string in probe output".into() }),
    };
    let req = match manifest.version_req() {
        Ok(r) => r,
        Err(_) => return ProbedOr::Absent(AbsentReason::BadManifest { detail: format!("{}: bad version range", manifest.id) }),
    };
    let parsed = match semver::Version::parse(&version) {
        Ok(v) => v,
        Err(_) => return ProbedOr::Absent(AbsentReason::ProbeFailed { detail: format!("unparsable version {version}") }),
    };
    if !req.matches(&parsed) {
        return ProbedOr::Absent(AbsentReason::VersionOutOfRange {
            found: version,
            range: manifest.version_range.clone(),
        });
    }

    // The checksum: compare against the pin, or record the computed value.
    let checksum = match checksum_file(&path) {
        Ok(c) => c,
        Err(e) => return ProbedOr::Absent(AbsentReason::ProbeFailed { detail: e.to_string() }),
    };
    let mut warnings = Vec::new();
    if let Some(pinned) = manifest.checksum.as_deref().filter(|c| !c.is_empty()) {
        if pinned != checksum {
            if opts.allow_unpinned {
                warnings.push(format!("checksum mismatch (pinned {pinned}, found {checksum})"));
            } else {
                return ProbedOr::Absent(AbsentReason::ChecksumMismatch {
                    found: checksum,
                    expected: pinned.to_string(),
                });
            }
        }
    }

    // The flag scan: every mapped flag must appear in `--help`, or an upstream
    // rename would silently produce zero-result runs (§0.5.3).
    let help_argv: Vec<String> = vec![path.display().to_string(), "--help".into()];
    let help = match probe_output(&help_argv, opts).await {
        Ok(o) => format!("{}{}", bounded(&o.stdout, opts.cap), bounded(&o.stderr, opts.cap)),
        Err(_) => String::new(),
    };
    for flag in manifest.flags() {
        if !help.contains(&flag) {
            return ProbedOr::Absent(AbsentReason::MissingFlag { flag });
        }
    }

    ProbedOr::Present(Probed {
        path,
        version,
        checksum,
        licence: manifest.licence.clone(),
        warnings,
    })
}

/// Every cap the manifest declares, for the caller's convenience.
pub fn caps_of(manifest: &Manifest) -> Vec<Cap> {
    manifest.caps.clone()
}