//! Cloud detection and credential audit (HARBOR POST PART 7 §7.1): which cloud the host
//! runs in, decided from the metadata service's own response and the environment, and
//! which environment variables *look* like credentials — by name and length only; the
//! values stay redacted in every artifact the mode writes.

use serde::{Deserialize, Serialize};

/// The cloud provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// Amazon Web Services.
    Aws,
    /// Google Cloud Platform.
    Gcp,
    /// Microsoft Azure.
    Azure,
    /// Not a known cloud, or the probe proved nothing.
    Unknown,
}

impl Provider {
    /// The provider name.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Aws => "aws",
            Self::Gcp => "gcp",
            Self::Azure => "azure",
            Self::Unknown => "unknown",
        }
    }
}

/// Detects the provider from the metadata response (`metadata`) and the `env` output
/// (`env_output`). First signal wins; silence is [`Unknown`](Provider::Unknown).
#[must_use]
pub fn detect(metadata: &str, env_output: &str) -> Provider {
    let m = metadata.to_lowercase();
    if m.contains("ami-id") || m.contains("instance-id") || m.contains("meta-data/") {
        return Provider::Aws;
    }
    if m.contains("computemetadata") || m.contains("gcp") {
        return Provider::Gcp;
    }
    let e = env_output.to_lowercase();
    if e.contains("azure") {
        return Provider::Azure;
    }
    if e.contains("aws_") || e.contains("amazon") {
        return Provider::Aws;
    }
    if e.contains("google_cloud") || e.contains("gce_") {
        return Provider::Gcp;
    }
    Provider::Unknown
}

/// One credential-shaped environment variable: its name and the length of its value.
/// The value itself never leaves the host unredacted (PART 8 §8.2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Credential {
    /// The variable name.
    pub name: String,
    /// The value length in bytes.
    pub len: usize,
}

/// True when `name` looks like a credential carrier: key, token, secret or password.
#[must_use]
pub fn credential_shaped(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("key") || lower.contains("token") || lower.contains("secret") || lower.contains("pass") || lower.contains("credential")
}

/// Audits `env` output for credential-shaped variables. Returns name and value length
/// only — the values stay on the host.
#[must_use]
pub fn audit(env_output: &str) -> Vec<Credential> {
    env_output
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| credential_shaped(name))
        .map(|(name, value)| Credential { name: name.to_string(), len: value.len() })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection_prefers_metadata_signals() {
        assert_eq!(detect("ami-id\ninstance-id", ""), Provider::Aws);
        assert_eq!(detect("computeMetadata", ""), Provider::Gcp);
        assert_eq!(detect("", "AZURE_FUNCTIONS_ENVIRONMENT=1"), Provider::Azure);
        assert_eq!(detect("", ""), Provider::Unknown);
    }

    #[test]
    fn audit_records_names_and_lengths_only() {
        let env = "HOME=/root\nAPI_KEY=supersecretvalue\nTOKEN=abc\nPLAIN=yes";
        let creds = audit(env);
        assert_eq!(creds.len(), 2);
        assert_eq!(creds[0].name, "API_KEY");
        assert_eq!(creds[0].len, "supersecretvalue".len());
        assert_eq!(creds[1].name, "TOKEN");
    }
}