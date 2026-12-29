//! Plugin manifest, permissions and UI ticket helpers (M1 foundation; WASM runtime in M5).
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
}

pub const CAPABILITY_IDS: &[&str] = &[
    "host.metrics.read",
    "containers.read",
    "sites.read",
    "databases.read",
];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginLimits {
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginUi {
    pub entry: Option<String>,
    #[serde(default)]
    pub pages: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

pub fn parse_manifest(yaml: &str) -> Result<PluginManifest, PluginError> {
    let m: PluginManifest =
        serde_yaml::from_str(yaml).map_err(|e| PluginError::Manifest(e.to_string()))?;
    validate_manifest(&m)?;
    Ok(m)
}

pub fn validate_manifest(m: &PluginManifest) -> Result<(), PluginError> {
    if m.id.is_empty()
        || m.id.len() > 128
        || !m
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return Err(PluginError::Manifest("invalid plugin id".into()));
    }
    if m.name.trim().is_empty() || m.version.trim().is_empty() {
        return Err(PluginError::Manifest(
            "name and version are required".into(),
        ));
    }
    if !m.abi.starts_with("1.") {
        return Err(PluginError::Manifest(format!(
            "unsupported ABI version: {}",
            m.abi
        )));
    }
    if m.limits.memory_mb.unwrap_or(64) > 64 {
        return Err(PluginError::Manifest(
            "memory limit exceeds host cap 64 MiB".into(),
        ));
    }
    if m.limits.timeout_ms.unwrap_or(5000) > 5000 {
        return Err(PluginError::Manifest(
            "timeout exceeds host cap 5000 ms".into(),
        ));
    }
    for p in &m.permissions {
        validate_permission(p)?;
    }
    Ok(())
}

pub fn validate_permission(p: &str) -> Result<(), PluginError> {
    if matches!(p, "kv" | "log" | "notify") {
        return Ok(());
    }
    if let Some(origin) = p.strip_prefix("http:") {
        if origin == "*" || origin.starts_with("https://") {
            return Ok(());
        }
        return Err(PluginError::Permission(format!(
            "http permission must use https origin or http:*: {p}"
        )));
    }
    if let Some(rest) = p.strip_prefix("capability:") {
        let Some((cap, scope)) = rest.split_once('@') else {
            return Err(PluginError::Permission(
                "capability permission requires @scope".into(),
            ));
        };
        if !CAPABILITY_IDS.contains(&cap) {
            return Err(PluginError::Permission(format!(
                "unknown capability id: {cap}"
            )));
        }
        if scope == "all" || scope.starts_with("host:") || scope.starts_with("group:") {
            return Ok(());
        }
        return Err(PluginError::Permission(format!(
            "invalid capability scope: {scope}"
        )));
    }
    Err(PluginError::Permission(format!("unknown permission: {p}")))
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
        if signature_present && !signature_valid {
            return Err(PluginError::Signature("invalid plugin signature".into()));
        }
        return Ok(if signature_present {
            SignatureStatus::Verified
        } else {
            SignatureStatus::Unsigned
        });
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
    let mut mac = HmacSha256::new_from_slice(secret).expect("hmac accepts any key");
    mac.update(payload.as_bytes());
    let expected = hex::encode(mac.finalize().into_bytes());
    if expected != sig {
        return Err(PluginError::Ticket("invalid ticket signature".into()));
    }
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
        assert!(parse_manifest("id: BAD\nname: x\nversion: 1\nabi: 1.0.0").is_err());
    }
    #[test]
    fn signature_policy_and_tickets() {
        assert_eq!(
            check_signature_policy(0, false, false).unwrap(),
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
    }
}
