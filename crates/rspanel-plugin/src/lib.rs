//! Plugin manifest, permissions, package and WASM runtime helpers.
pub mod package;
pub mod runtime;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use thiserror::Error;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Error)]
pub enum PluginError {
    #[error("manifest error: {0}")]
    Manifest(String),
    #[error("invalid permission: {0}")]
    Permission(String),
    #[error("signature required/rejected: {0}")]
    Signature(String),
    #[error("invalid ticket: {0}")]
    Ticket(String),
    #[error("package error: {0}")]
    Package(String),
    #[error("plugin returned error: {0}")]
    GuestError(String),
    #[error("runtime error: {0}")]
    Runtime(String),
    #[error("plugin resource limit: {0}")]
    ResourceLimit(String),
}

pub const CAPABILITY_IDS: &[&str] = &[
    "host.metrics.read",
    "containers.read",
    "sites.read",
    "databases.read",
];

fn valid_semver(v: &str) -> bool {
    if v.is_empty() || v.len() > 64 {
        return false;
    }
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    if !parts
        .iter()
        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    v.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

pub fn version_is_newer(candidate: &str, current: &str) -> bool {
    fn nums(v: &str) -> Vec<u64> {
        v.split(['-', '+'])
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    }
    nums(candidate).iter().cmp(nums(current).iter()).is_gt()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PluginLimits {
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PluginUi {
    pub entry: Option<String>,
    #[serde(default)]
    pub pages: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    pub abi: String,
    #[serde(default)]
    pub min_rspanel_version: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub limits: PluginLimits,
    #[serde(default)]
    pub ui: Option<PluginUi>,
}

impl PluginLimits {
    pub fn effective_memory_mb(&self) -> u64 {
        self.memory_mb.unwrap_or(64)
    }
    pub fn effective_timeout_ms(&self) -> u64 {
        self.timeout_ms.unwrap_or(5000)
    }
}

pub fn parse_manifest(yaml: &str) -> Result<PluginManifest, PluginError> {
    let m: PluginManifest =
        serde_yaml::from_str(yaml).map_err(|e| PluginError::Manifest(e.to_string()))?;
    validate_manifest(&m)?;
    Ok(m)
}

pub fn validate_manifest(m: &PluginManifest) -> Result<(), PluginError> {
    if m.id.is_empty()
        || m.id.len() > 64
        || !m
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return Err(PluginError::Manifest("invalid plugin id".into()));
    }
    if m.name.trim().is_empty() || m.name.len() > 128 {
        return Err(PluginError::Manifest(
            "name is required and must be <=128 chars".into(),
        ));
    }
    if !valid_semver(&m.version) {
        return Err(PluginError::Manifest(
            "version must be semver (e.g. 1.0.0)".into(),
        ));
    }
    if m.description.as_ref().is_some_and(|s| s.len() > 4096)
        || m.author.as_ref().is_some_and(|s| s.len() > 256)
        || m.license.as_ref().is_some_and(|s| s.len() > 128)
    {
        return Err(PluginError::Manifest(
            "manifest metadata field too long".into(),
        ));
    }
    if !m.abi.starts_with("1.") || m.abi.len() > 32 {
        return Err(PluginError::Manifest(format!(
            "unsupported ABI version: {}",
            m.abi
        )));
    }
    if m.limits.effective_memory_mb() == 0 || m.limits.effective_memory_mb() > 64 {
        return Err(PluginError::Manifest(
            "memory limit must be 1..=64 MiB".into(),
        ));
    }
    if m.limits.effective_timeout_ms() == 0 || m.limits.effective_timeout_ms() > 5000 {
        return Err(PluginError::Manifest("timeout must be 1..=5000 ms".into()));
    }
    if let Some(min) = &m.min_rspanel_version {
        if !valid_semver(min) {
            return Err(PluginError::Manifest(
                "min_rspanel_version must be semver".into(),
            ));
        }
        if version_is_newer(min, env!("CARGO_PKG_VERSION")) {
            return Err(PluginError::Manifest(format!(
                "plugin requires RsPanel {min} (current {})",
                env!("CARGO_PKG_VERSION")
            )));
        }
    }
    if let Some(ui) = &m.ui
        && let Some(entry) = &ui.entry
        && (!entry.starts_with("ui/")
            || entry.contains("..")
            || entry.contains('\\')
            || entry.len() > 200
            || entry.chars().any(|c| c.is_control()))
    {
        return Err(PluginError::Manifest(
            "ui.entry must be a safe path under ui/".into(),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for p in &m.permissions {
        validate_permission(p)?;
        if !seen.insert(p.as_str()) {
            return Err(PluginError::Permission(format!(
                "duplicate permission: {p}"
            )));
        }
    }
    Ok(())
}

pub fn validate_permission(p: &str) -> Result<(), PluginError> {
    if matches!(p, "kv" | "log" | "notify") {
        return Ok(());
    }
    if let Some(origin) = p.strip_prefix("http:") {
        if origin == "*" {
            return Ok(());
        }
        if let Some(host) = origin.strip_prefix("https://") {
            let host = host.strip_suffix('/').unwrap_or(host);
            let valid_host = !host.is_empty()
                && host.len() <= 255
                && !host.contains(['/', '?', '#', '@'])
                && !host.chars().any(|c| c.is_whitespace() || c.is_control())
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '[' | ']'));
            if valid_host {
                return Ok(());
            }
        }
        return Err(PluginError::Permission(format!(
            "http permission must be an https origin (scheme://host[:port]) or http:*: {p}"
        )));
    }
    if let Some(rest) = p.strip_prefix("capability:") {
        let Some((cap, scope)) = rest.split_once('@') else {
            return Err(PluginError::Permission(
                "capability permission requires @scope".into(),
            ));
        };
        if rspanel_proto::capability::get(cap).is_none() || !CAPABILITY_IDS.contains(&cap) {
            return Err(PluginError::Permission(format!(
                "unknown capability id: {cap}"
            )));
        }
        if scope == "all"
            || (scope.starts_with("host:") && scope.len() > "host:".len())
            || (scope.starts_with("group:") && scope.len() > "group:".len())
        {
            return Ok(());
        }
        return Err(PluginError::Permission(format!(
            "invalid capability scope: {scope}"
        )));
    }
    Err(PluginError::Permission(format!("unknown permission: {p}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureStatus {
    Verified,
    Unsigned,
    Invalid,
}

/// Policy: trust roots configured => signature must be present and valid;
/// no trust roots => unsigned allowed (marked unsigned) for explicit admin confirmation.
pub fn check_signature_policy(
    trust_roots: usize,
    signature_present: bool,
    signature_valid: bool,
) -> Result<SignatureStatus, PluginError> {
    if trust_roots == 0 {
        let _ = (signature_present, signature_valid);
        return Ok(SignatureStatus::Unsigned);
    }
    if !signature_present {
        return Err(PluginError::Signature(
            "plugin signature is required".into(),
        ));
    }
    if !signature_valid {
        return Err(PluginError::Signature("plugin signature is invalid".into()));
    }
    Ok(SignatureStatus::Verified)
}

pub fn issue_ui_ticket(
    secret: &[u8],
    user_id: &str,
    plugin_id: &str,
    version: &str,
    host_id: &str,
    expires_at: i64,
) -> String {
    let payload = format!("{user_id}\n{plugin_id}\n{version}\n{host_id}\n{expires_at}");
    let mut mac = HmacSha256::new_from_slice(secret).expect("hmac accepts any key");
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    format!(
        "{}.{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload.as_bytes()),
        sig
    )
}

pub fn verify_ui_ticket(
    secret: &[u8],
    ticket: &str,
    now_ms: i64,
) -> Result<(String, String, String, String), PluginError> {
    let (payload_b64, sig) = ticket
        .split_once('.')
        .ok_or_else(|| PluginError::Ticket("malformed ticket".into()))?;
    let payload_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| PluginError::Ticket("bad ticket encoding".into()))?;
    let payload = String::from_utf8(payload_bytes)
        .map_err(|_| PluginError::Ticket("bad ticket payload".into()))?;
    let sig_bytes =
        hex::decode(sig).map_err(|_| PluginError::Ticket("invalid ticket signature".into()))?;
    let mut mac = HmacSha256::new_from_slice(secret).expect("hmac accepts any key");
    mac.update(payload.as_bytes());
    mac.verify_slice(&sig_bytes)
        .map_err(|_| PluginError::Ticket("invalid ticket signature".into()))?;
    let parts: Vec<&str> = payload.split('\n').collect();
    if parts.len() != 5 {
        return Err(PluginError::Ticket("bad ticket fields".into()));
    }
    let exp: i64 = parts[4]
        .parse()
        .map_err(|_| PluginError::Ticket("bad expiry".into()))?;
    if exp < now_ms {
        return Err(PluginError::Ticket("ticket expired".into()));
    }
    Ok((
        parts[0].into(),
        parts[1].into(),
        parts[2].into(),
        parts[3].into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_and_permissions() {
        let yaml = r#"
id: com.example.hello
name: Hello Plugin
version: 1.0.0
abi: "1.0.0"
permissions:
  - kv
  - capability:host.metrics.read@all
limits:
  memory_mb: 32
  timeout_ms: 3000
"#;
        let m = parse_manifest(yaml).unwrap();
        assert_eq!(m.id, "com.example.hello");
        assert!(validate_permission("capability:containers.list.read@all").is_err());
        assert!(validate_permission("http:http://insecure.example").is_err());
        assert!(validate_permission("http:https://api.example.com/path").is_err());
        assert!(validate_permission("http:https://api.example.com:8443").is_ok());
        assert!(parse_manifest("id: BAD\nname: x\nversion: 1.0.0\nabi: 1.0.0").is_err());
        assert!(parse_manifest("id: good\nname: x\nversion: 1\nabi: 1.0.0").is_err());
        assert!(
            parse_manifest("id: good\nname: x\nversion: 1.0.0\nabi: 1.0.0\nui:\n  entry: ../x")
                .is_err()
        );
        assert!(version_is_newer("1.2.0", "1.1.9"));
    }
    #[test]
    fn signature_policy_and_tickets() {
        assert_eq!(
            check_signature_policy(0, false, false).unwrap(),
            SignatureStatus::Unsigned
        );
        assert_eq!(
            check_signature_policy(0, true, true).unwrap(),
            SignatureStatus::Unsigned
        );
        assert!(check_signature_policy(1, false, false).is_err());
        assert_eq!(
            check_signature_policy(1, true, true).unwrap(),
            SignatureStatus::Verified
        );
        let secret = b"test-secret";
        let now = chrono::Utc::now().timestamp_millis();
        let ticket = issue_ui_ticket(
            secret,
            "u1",
            "com.example.hello",
            "1.0.0",
            "local",
            now + 60_000,
        );
        let (u, p, v, h) = verify_ui_ticket(secret, &ticket, now).unwrap();
        assert_eq!(
            (u.as_str(), p.as_str(), v.as_str(), h.as_str()),
            ("u1", "com.example.hello", "1.0.0", "local")
        );
        assert!(verify_ui_ticket(secret, &ticket, now + 120_000).is_err());
        assert!(verify_ui_ticket(b"other-secret", &ticket, now).is_err());
        let mut tampered = ticket.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'a' { 'b' } else { 'a' });
        assert!(verify_ui_ticket(secret, &tampered, now).is_err());
    }
}
