//! App store source sync: restricted Git fetch, signature/hash verification and snapshot cache.
use crate::state::AppState;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{AppCatalogCacheRow, AppSourceRow, AppSourceSnapshotRow, AuditRow, JobRow};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::net::{IpAddr, ToSocketAddrs};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use crate::alerts::{ip_blocked, parse_http_url};
use crate::http_util::ApiError;
use crate::totp;

const ALLOWED_TEMPLATE_FILES: &[&str] = &[
    "manifest.yaml",
    "compose.yaml.tmpl",
    "README.md",
    "changelog.md",
    "icon.svg",
    "icon.png",
    "icon.webp",
    "icon.jpg",
];

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

fn prefixed_hash(data: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(data))
}

fn allow_local_remotes() -> bool {
    std::env::var("RSPANEL_APPSTORE_ALLOW_LOCAL")
        .ok()
        .as_deref()
        == Some("1")
}

fn https_url_has_userinfo(url: &str) -> bool {
    url.split_once("://")
        .map(|(_, rest)| {
            rest.split(['/', '?', '#'])
                .next()
                .unwrap_or("")
                .contains('@')
        })
        .unwrap_or(false)
}

fn valid_https_git_url(url: &str) -> bool {
    url.len() <= 512
        && url.starts_with("https://")
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && !https_url_has_userinfo(url)
        && parse_http_url(url)
            .map(|p| p.scheme == "https" && !p.host.is_empty())
            .unwrap_or(false)
}

pub fn valid_source_url(url: &str) -> bool {
    if valid_https_git_url(url) {
        return true;
    }
    allow_local_remotes()
        && (url.starts_with("file://") || url.starts_with('/'))
        && url.len() <= 512
        && !url.chars().any(|c| c.is_control())
}

pub fn valid_git_ref(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= 128
        && !r.starts_with('-')
        && !r.contains("..")
        && !r.contains("//")
        && r.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
}

pub fn source_auth_aad(source_id: &str) -> String {
    format!("app_source:{source_id}:auth")
}

pub fn valid_source_auth(username: &str, password: &str) -> bool {
    !username.is_empty()
        && username.len() <= 256
        && !username.chars().any(|c| c.is_control())
        && !password.is_empty()
        && password.len() <= 1024
        && !password.chars().any(|c| c.is_control())
}

pub async fn store_source_auth(
    state: &AppState,
    source_id: &str,
    username: &str,
    password: &str,
    actor: Option<&str>,
) -> Result<String, ApiError> {
    if !valid_source_auth(username, password) {
        return Err(ApiError::bad_request(
            "invalid source auth username/password",
        ));
    }
    let secret_id = new_id();
    let aad = source_auth_aad(source_id);
    let plaintext = json!({"username": username, "password": password}).to_string();
    let (ct, nonce) = totp::encrypt_secret(&state.master_key, &aad, &plaintext)
        .map_err(|e| ApiError::internal(format!("source credential encryption failed: {e}")))?;
    state
        .store
        .create_secret(
            &secret_id,
            &format!("app_source:{source_id}"),
            "api_token",
            &ct,
            &nonce,
            1,
            &aad,
            actor,
        )
        .await
        .map_err(|e| ApiError::internal(format!("store source credential failed: {e}")))?;
    Ok(secret_id)
}

pub async fn load_source_auth(
    state: &AppState,
    source_id: &str,
    secret_id: &str,
) -> Result<(String, String), String> {
    let row = state
        .store
        .get_secret(secret_id)
        .await
        .map_err(|e| format!("load source credential failed: {e}"))?
        .ok_or_else(|| "source credential secret is missing".to_string())?;
    let expected_aad = source_auth_aad(source_id);
    if row.aad != expected_aad {
        return Err("source credential AAD mismatch".into());
    }
    let plaintext = totp::decrypt_secret(
        &state.master_key,
        &expected_aad,
        &row.ciphertext,
        &row.nonce,
    )
    .map_err(|_| "failed to decrypt source credential".to_string())?;
    let v: Value = serde_json::from_str(&plaintext)
        .map_err(|_| "invalid source credential payload".to_string())?;
    let username = v
        .get("username")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "source credential username missing".to_string())?
        .to_string();
    let password = v
        .get("password")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "source credential password missing".to_string())?
        .to_string();
    Ok((username, password))
}

/// Resolve an HTTPS Git remote and reject private/loopback/link-local/metadata
/// addresses. Returns a Git `http.curloptResolve` config value that pins the
/// validated addresses for the actual clone request (anti DNS rebinding).
pub fn https_git_resolve_config(url: &str) -> Result<Option<String>, String> {
    if !valid_https_git_url(url) {
        return Err("git source must be an https:// URL without userinfo".into());
    }
    let parsed = parse_http_url(url)?;
    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        if ip_blocked(ip, false) {
            return Err(format!("git source resolves to blocked address: {ip}"));
        }
        return Ok(None);
    }
    let addrs: Vec<_> = (parsed.host.as_str(), parsed.port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve git source host failed: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err("git source host resolved to no addresses".into());
    }
    for addr in &addrs {
        if ip_blocked(addr.ip(), false) {
            return Err(format!(
                "git source resolves to blocked address: {}",
                addr.ip()
            ));
        }
    }
    let host = if parsed.host.contains(':') {
        format!("[{}]", parsed.host)
    } else {
        parsed.host.clone()
    };
    let ips: Vec<String> = addrs
        .iter()
        .map(|a| match a.ip() {
            IpAddr::V6(ip) => format!("[{ip}]"),
            IpAddr::V4(ip) => ip.to_string(),
        })
        .collect();
    Ok(Some(format!(
        "http.curloptResolve={host}:{}:{}",
        parsed.port,
        ips.join(",")
    )))
}

pub fn valid_fingerprint(fp: &str) -> bool {
    fp.strip_prefix("sha256:")
        .map(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or(false)
}

pub fn valid_trust_mode(mode: &str) -> bool {
    matches!(mode, "pinned_key" | "tofu" | "allow_unsigned")
}

pub async fn seed_official_source(state: &AppState) -> Result<(), String> {
    let existing = state
        .store
        .list_app_sources()
        .await
        .map_err(|e| e.to_string())?;
    if existing.iter().any(|s| s.kind == "official") {
        return Ok(());
    }
    let now = now_ms();
    let cfg = &state.config.app_store;
    let row = AppSourceRow {
        id: "official".into(),
        name: "RsPanel Official App Store".into(),
        kind: "official".into(),
        url: cfg.official_url.clone(),
        git_ref: Some(cfg.official_ref.clone()),
        trust_mode: "pinned_key".into(),
        pinned_fingerprint: Some(cfg.official_fingerprint.clone()),
        pending_fingerprint: None,
        auth_secret_id: None,
        enabled: true,
        auto_sync: true,
        sync_interval_hours: 24,
        last_sync_at: None,
        last_commit: None,
        last_index_sha256: None,
        last_error: None,
        created_by: None,
        created_at: now,
        updated_at: now,
    };
    state
        .store
        .insert_app_source(&row)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
struct GitAskpass<'a> {
    script: &'a Path,
    username: &'a str,
    password: &'a str,
}

fn git_command(
    args: &[String],
    cwd: Option<&Path>,
    askpass: Option<GitAskpass<'_>>,
) -> Result<String, String> {
    let has_timeout = Command::new("timeout").arg("--version").output().is_ok();
    let mut cmd = if has_timeout {
        let mut c = Command::new("timeout");
        c.args(["--signal=TERM", "60", "git"]);
        c
    } else {
        Command::new("git")
    };
    cmd.args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env(
            "GIT_ALLOW_PROTOCOL",
            if allow_local_remotes() {
                "https:file"
            } else {
                "https"
            },
        )
        .env_remove("GIT_CONFIG_COUNT");
    cmd.env_remove("RSPANEL_GIT_USERNAME")
        .env_remove("RSPANEL_GIT_PASSWORD");
    if let Some(a) = askpass {
        cmd.env("GIT_ASKPASS", a.script)
            .env("RSPANEL_GIT_USERNAME", a.username)
            .env("RSPANEL_GIT_PASSWORD", a.password);
    } else {
        cmd.env("GIT_ASKPASS", "/bin/true");
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!(
            "git {} failed: {}",
            args.first().cloned().unwrap_or_default(),
            if msg.is_empty() {
                out.status.to_string()
            } else {
                msg
            }
        ))
    }
}

fn clone_source(
    url: &str,
    git_ref: Option<&str>,
    pin_config: Option<&str>,
    dest: &Path,
    askpass: Option<GitAskpass<'_>>,
) -> Result<String, String> {
    let mut args: Vec<String> = vec![
        "clone".into(),
        "--depth".into(),
        "1".into(),
        "--single-branch".into(),
        "--no-tags".into(),
        "--quiet".into(),
    ];
    args.push("-c".into());
    args.push("core.hooksPath=/dev/null".into());
    args.push("-c".into());
    args.push("credential.helper=".into());
    args.push("-c".into());
    args.push("http.followRedirects=false".into());
    if let Some(pin) = pin_config {
        args.push("-c".into());
        args.push(pin.to_string());
    }
    if let Some(r) = git_ref.map(str::trim).filter(|r| !r.is_empty()) {
        if !valid_git_ref(r) {
            return Err("invalid git ref".into());
        }
        args.push("--branch".into());
        args.push(r.to_string());
    }
    args.push(url.to_string());
    args.push(dest.to_string_lossy().to_string());
    git_command(&args, None, askpass)?;
    git_command(&["rev-parse".into(), "HEAD".into()], Some(dest), None)
}

fn verify_ed25519(public_key_b64: &str, data: &[u8], signature: &[u8]) -> Result<(), String> {
    use base64::Engine;
    let der = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64)
        .map_err(|_| "invalid public_key base64".to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&der);
    let mut pem = String::from("-----BEGIN PUBLIC KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(&String::from_utf8_lossy(chunk));
        pem.push('\n');
    }
    pem.push_str("-----END PUBLIC KEY-----\n");
    let dir = std::env::temp_dir().join(format!("rspanel-store-sig-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let pub_path = dir.join("pub.pem");
    let data_path = dir.join("index.bin");
    let sig_path = dir.join("sig.bin");
    fs::write(&pub_path, pem).map_err(|e| e.to_string())?;
    fs::write(&data_path, data).map_err(|e| e.to_string())?;
    fs::write(&sig_path, signature).map_err(|e| e.to_string())?;
    let out = Command::new("openssl")
        .args([
            "pkeyutl",
            "-verify",
            "-pubin",
            "-inkey",
            &pub_path.to_string_lossy(),
            "-rawin",
            "-in",
            &data_path.to_string_lossy(),
            "-sigfile",
            &sig_path.to_string_lossy(),
        ])
        .output();
    let _ = fs::remove_dir_all(&dir);
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!(
            "signature verification failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!(
            "openssl unavailable for signature verification: {e}"
        )),
    }
}

struct TrustResult {
    signature_status: String,
    trusted_fingerprint: Option<String>,
    pending_fingerprint: Option<String>,
    active: bool,
    status: String,
}

fn resolve_trust(
    trust_mode: &str,
    pinned: Option<&str>,
    pending: Option<&str>,
    store_meta: &Value,
    index_bytes: &[u8],
    sig_opt: Option<&Value>,
) -> Result<TrustResult, String> {
    match trust_mode {
        "allow_unsigned" => Ok(TrustResult {
            signature_status: "unsigned".into(),
            trusted_fingerprint: None,
            pending_fingerprint: None,
            active: true,
            status: "active".into(),
        }),
        "pinned_key" | "tofu" => {
            let sig = sig_opt.ok_or_else(|| "source requires a signed index.json".to_string())?;
            if sig["schema_version"] != 1 || sig["algorithm"] != "ed25519" {
                return Err("unsupported signature schema/algorithm".into());
            }
            if sig["index_sha256"].as_str() != Some(prefixed_hash(index_bytes).as_str()) {
                return Err("index_sha256 does not match index.json".into());
            }
            let signing = store_meta
                .get("signing")
                .ok_or_else(|| "rspanel-store.yaml signing metadata is missing".to_string())?;
            if signing.get("algorithm").and_then(Value::as_str) != Some("ed25519") {
                return Err("store signing algorithm must be ed25519".into());
            }
            let pub_b64 = signing
                .get("public_key")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && !s.starts_with("base64:PENDING"))
                .ok_or_else(|| "store signing public_key is missing".to_string())?;
            let der = {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD
                    .decode(pub_b64)
                    .map_err(|_| "invalid store signing public_key".to_string())?
            };
            let computed_fp = prefixed_hash(&der);
            if let Some(declared) = signing.get("fingerprint").and_then(Value::as_str)
                && declared != computed_fp
            {
                return Err("store signing fingerprint does not match public_key".into());
            }
            if let Some(sig_fp) = sig.get("fingerprint").and_then(Value::as_str)
                && sig_fp != computed_fp
            {
                return Err("signature fingerprint does not match signing key".into());
            }
            let sig_raw = {
                use base64::Engine;
                let s = sig["signature"].as_str().unwrap_or("");
                base64::engine::general_purpose::STANDARD
                    .decode(s)
                    .map_err(|_| "invalid signature base64".to_string())?
            };
            verify_ed25519(pub_b64, index_bytes, &sig_raw)?;
            if trust_mode == "pinned_key" {
                let expected = pinned
                    .ok_or_else(|| "pinned_key source requires a pinned fingerprint".to_string())?;
                if computed_fp != expected {
                    return Err(format!(
                        "signing key fingerprint mismatch: expected {expected}, got {computed_fp}"
                    ));
                }
                Ok(TrustResult {
                    signature_status: "verified".into(),
                    trusted_fingerprint: Some(computed_fp),
                    pending_fingerprint: None,
                    active: true,
                    status: "active".into(),
                })
            } else if let Some(pinned_fp) = pinned {
                if computed_fp != pinned_fp {
                    return Err(format!(
                        "signing key fingerprint changed: pinned {pinned_fp}, got {computed_fp}"
                    ));
                }
                Ok(TrustResult {
                    signature_status: "verified".into(),
                    trusted_fingerprint: Some(computed_fp),
                    pending_fingerprint: None,
                    active: true,
                    status: "active".into(),
                })
            } else if let Some(file_pending) = pending
                && computed_fp != file_pending
            {
                Err(format!(
                    "pending TOFU fingerprint mismatch: expected {file_pending}, got {computed_fp}"
                ))
            } else {
                Ok(TrustResult {
                    signature_status: "awaiting_trust".into(),
                    trusted_fingerprint: None,
                    pending_fingerprint: Some(computed_fp),
                    active: false,
                    status: "awaiting_trust".into(),
                })
            }
        }
        other => Err(format!("unsupported trust mode: {other}")),
    }
}

fn safe_rel_path(p: &str) -> bool {
    if p.is_empty() || p.len() > 512 || p.starts_with('/') || p.contains('\\') || p.contains('\0') {
        return false;
    }
    Path::new(p)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
}

fn read_rel_nosymlink(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    if !safe_rel_path(rel) {
        return Err(format!("unsafe relative path: {rel}"));
    }
    let mut cur = root.to_path_buf();
    for comp in Path::new(rel).components() {
        cur.push(comp);
        let meta = fs::symlink_metadata(&cur).map_err(|_| format!("missing file: {rel}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!("symlink not allowed: {rel}"));
        }
    }
    fs::read(&cur).map_err(|e| format!("read {rel} failed: {e}"))
}

fn check_placeholders(compose: &str, vars: &HashSet<String>) -> Result<(), String> {
    let bytes = compose.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let end = compose[i + 2..]
                .find("}}")
                .ok_or_else(|| "unclosed placeholder in compose template".to_string())?
                + i
                + 2;
            let key = compose[i + 2..end].trim();
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err("invalid compose placeholder".into());
            }
            if !vars.contains(key) {
                return Err(format!(
                    "compose placeholder {key} is not declared in variables"
                ));
            }
            i = end + 2;
        } else if bytes[i] == b'{'
            && i + 2 < bytes.len()
            && (bytes[i + 1] == b'%' || bytes[i + 1] == b'#')
        {
            return Err("unsupported template syntax (only {{ var }} allowed)".into());
        } else {
            i += 1;
        }
    }
    let lower = compose.to_ascii_lowercase();
    for banned in [
        "privileged: true",
        "network_mode: host",
        "/var/run/docker.sock",
        "cap_add:",
        "devices:",
        "build:",
        "pid: host",
        "ipc: host",
    ] {
        if lower.contains(banned) {
            return Err(format!("forbidden compose setting: {banned}"));
        }
    }
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "symlink not allowed in source: {:?}",
                entry.file_name()
            ));
        }
        if meta.is_dir() {
            copy_dir(&entry.path(), &dst.join(entry.file_name()))?;
        } else if meta.is_file() {
            fs::copy(entry.path(), dst.join(entry.file_name())).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn parse_and_stage(
    clone_dir: &Path,
    snapshot_dir: &Path,
    trust_mode: &str,
    pinned: Option<&str>,
    pending: Option<&str>,
    source_id: &str,
    snapshot_id: &str,
    commit: String,
) -> Result<
    (
        AppSourceSnapshotRow,
        Vec<AppCatalogCacheRow>,
        String,
        Option<String>,
    ),
    String,
> {
    let store_bytes = read_rel_nosymlink(clone_dir, "rspanel-store.yaml")?;
    if store_bytes.len() > 256 * 1024 {
        return Err("rspanel-store.yaml exceeds 256 KiB".into());
    }
    let store_meta: Value = serde_yaml::from_slice(&store_bytes)
        .map_err(|e| format!("invalid rspanel-store.yaml: {e}"))?;
    if store_meta["schema_version"] != 1 {
        return Err("rspanel-store.yaml schema_version must be 1".into());
    }
    let store_id = store_meta["store_id"]
        .as_str()
        .ok_or_else(|| "store_id is required".to_string())?
        .to_string();
    if store_id.len() < 2
        || store_id.len() > 49
        || !store_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err("invalid store_id".into());
    }
    if store_meta["index"].as_str().unwrap_or("index.json") != "index.json" {
        return Err("store index must be index.json".into());
    }
    let index_bytes = read_rel_nosymlink(clone_dir, "index.json")?;
    if index_bytes.len() > 2 * 1024 * 1024 {
        return Err("index.json exceeds 2 MiB".into());
    }
    let sig_name = store_meta["signature"]
        .as_str()
        .unwrap_or("rspanel-store.sig");
    let sig_opt: Option<Value> = match read_rel_nosymlink(clone_dir, sig_name) {
        Ok(bytes) => Some(
            serde_json::from_slice(&bytes).map_err(|e| format!("invalid signature JSON: {e}"))?,
        ),
        Err(_) => None,
    };
    let trust = resolve_trust(
        trust_mode,
        pinned,
        pending,
        &store_meta,
        &index_bytes,
        sig_opt.as_ref(),
    )?;
    let index: Value =
        serde_json::from_slice(&index_bytes).map_err(|e| format!("invalid index.json: {e}"))?;
    if index["schema_version"] != 1 {
        return Err("index.json schema_version must be 1".into());
    }
    if index["store_id"].as_str() != Some(store_id.as_str()) {
        return Err("index.json store_id does not match rspanel-store.yaml".into());
    }
    let apps = index["apps"]
        .as_array()
        .ok_or_else(|| "index.json apps must be an array".to_string())?;
    if apps.len() > 500 {
        return Err("index.json has too many apps (max 500)".into());
    }
    // Stage files first in a private temp dir supplied by caller.
    let mut rows = Vec::new();
    let now = now_ms();
    for app in apps {
        let app_id = app["id"]
            .as_str()
            .ok_or_else(|| "app id missing".to_string())?;
        let name = app["name"].as_str().unwrap_or(app_id).to_string();
        let summary = app["summary"].as_str().map(str::to_string);
        let categories: Vec<String> = app["categories"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let versions = app["versions"]
            .as_array()
            .ok_or_else(|| format!("app {app_id} versions missing"))?;
        if versions.is_empty() || versions.len() > 100 {
            return Err(format!("app {app_id} must have 1..100 versions"));
        }
        for ver in versions {
            let version = ver["version"]
                .as_str()
                .ok_or_else(|| format!("app {app_id} version missing"))?;
            let manifest_rel = ver["manifest"].as_str().unwrap_or("");
            let compose_rel = ver["compose_template"].as_str().unwrap_or("");
            if manifest_rel != format!("templates/{app_id}/{version}/manifest.yaml")
                || compose_rel != format!("templates/{app_id}/{version}/compose.yaml.tmpl")
            {
                return Err(format!(
                    "app {app_id}@{version}: invalid manifest/compose path in index"
                ));
            }
            let files_obj = ver["files"]
                .as_object()
                .ok_or_else(|| format!("app {app_id}@{version}: files map missing"))?;
            let mut actual_names = HashSet::new();
            let mut total_size = 0usize;
            let mut manifest_bytes = Vec::new();
            let mut compose_bytes = Vec::new();
            for (fname, fhash) in files_obj {
                if !ALLOWED_TEMPLATE_FILES.contains(&fname.as_str()) {
                    return Err(format!(
                        "app {app_id}@{version}: unsupported template file {fname}"
                    ));
                }
                actual_names.insert(fname.clone());
                let rel = format!("templates/{app_id}/{version}/{fname}");
                let data = read_rel_nosymlink(clone_dir, &rel)?;
                if data.len() > 512 * 1024 {
                    return Err(format!("{rel} exceeds max file size"));
                }
                total_size += data.len();
                if total_size > 5 * 1024 * 1024 {
                    return Err(format!("app {app_id}@{version}: template exceeds 5 MiB"));
                }
                if fhash.as_str() != Some(prefixed_hash(&data).as_str()) {
                    return Err(format!("{rel}: sha256 mismatch"));
                }
                if fname == "manifest.yaml" {
                    manifest_bytes = data;
                } else if fname == "compose.yaml.tmpl" {
                    compose_bytes = data;
                }
            }
            if !actual_names.contains("manifest.yaml")
                || !actual_names.contains("compose.yaml.tmpl")
            {
                return Err(format!(
                    "app {app_id}@{version}: manifest.yaml and compose.yaml.tmpl must be listed"
                ));
            }
            if ver["manifest_sha256"].as_str() != Some(prefixed_hash(&manifest_bytes).as_str())
                || ver["compose_sha256"].as_str() != Some(prefixed_hash(&compose_bytes).as_str())
            {
                return Err(format!(
                    "app {app_id}@{version}: manifest/compose hash mismatch"
                ));
            }
            // Reject unlisted files in the version directory.
            let vdir = clone_dir.join("templates").join(app_id).join(version);
            let rd = fs::read_dir(&vdir)
                .map_err(|_| format!("missing template dir for {app_id}@{version}"))?;
            for entry in rd.flatten() {
                let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(format!(
                        "app {app_id}@{version}: symlink/subdir not allowed"
                    ));
                }
                let n = entry.file_name().to_string_lossy().to_string();
                if !actual_names.contains(&n) {
                    return Err(format!("app {app_id}@{version}: unlisted file {n}"));
                }
            }
            let manifest: Value = serde_yaml::from_slice(&manifest_bytes)
                .map_err(|e| format!("app {app_id}@{version}: invalid manifest.yaml: {e}"))?;
            if manifest["schema_version"] != 1
                || manifest["id"].as_str() != Some(app_id)
                || manifest["version"].as_str() != Some(version)
            {
                return Err(format!(
                    "app {app_id}@{version}: manifest id/version mismatch"
                ));
            }
            if manifest["min_rspanel_version"].as_str().is_none() {
                return Err(format!(
                    "app {app_id}@{version}: min_rspanel_version required"
                ));
            }
            let vars: HashSet<String> = manifest["variables"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v["key"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let compose_text = String::from_utf8_lossy(&compose_bytes);
            check_placeholders(&compose_text, &vars)?;
            rows.push(AppCatalogCacheRow {
                snapshot_id: snapshot_id.to_string(),
                source_id: source_id.to_string(),
                app_id: app_id.to_string(),
                version: version.to_string(),
                name: name.clone(),
                summary: summary.clone(),
                categories: categories.clone(),
                icon_path: ver["icon"].as_str().map(str::to_string),
                manifest,
                manifest_sha256: prefixed_hash(&manifest_bytes),
                compose_sha256: prefixed_hash(&compose_bytes),
                min_rspanel_version: ver["min_rspanel_version"]
                    .as_str()
                    .unwrap_or("0.1.0")
                    .to_string(),
                deprecated: ver["deprecated"].as_bool().unwrap_or(false),
                signature_status: trust.signature_status.clone(),
                synced_at: now,
            });
        }
    }
    // Copy verified tree to immutable snapshot dir (no symlinks).
    fs::create_dir_all(snapshot_dir).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(snapshot_dir, fs::Permissions::from_mode(0o700));
    fs::write(snapshot_dir.join("rspanel-store.yaml"), &store_bytes).map_err(|e| e.to_string())?;
    fs::write(snapshot_dir.join("index.json"), &index_bytes).map_err(|e| e.to_string())?;
    if let Some(sig) = &sig_opt {
        fs::write(
            snapshot_dir.join(sig_name),
            serde_json::to_vec(sig).unwrap_or_default(),
        )
        .map_err(|e| e.to_string())?;
    }
    copy_dir(
        &clone_dir.join("templates"),
        &snapshot_dir.join("templates"),
    )?;
    let snapshot = AppSourceSnapshotRow {
        id: snapshot_id.to_string(),
        source_id: source_id.to_string(),
        commit_sha: commit,
        index_sha256: prefixed_hash(&index_bytes),
        store_meta,
        signature_status: trust.signature_status,
        trusted_fingerprint: trust.trusted_fingerprint,
        status: trust.status,
        error: None,
        fetched_at: now,
        activated_at: if trust.active { Some(now) } else { None },
    };
    Ok((snapshot, rows, store_id, trust.pending_fingerprint))
}

pub async fn sync_source(state: &AppState, source_id: &str) -> Result<Value, String> {
    let source = state
        .store
        .get_app_source(source_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "source not found".to_string())?;
    if !valid_source_url(&source.url) {
        return Err("source url must be an https:// git repository".into());
    }
    let source_auth = match source.auth_secret_id.as_deref() {
        Some(secret_id) => match load_source_auth(state, &source.id, secret_id).await {
            Ok(v) => Some(v),
            Err(e) => {
                let mut updated = source.clone();
                updated.last_sync_at = Some(now_ms());
                updated.last_error = Some(e.chars().take(500).collect());
                updated.updated_at = now_ms();
                let _ = state.store.update_app_source(&updated).await;
                return Err(e);
            }
        },
        None => None,
    };
    let snapshot_id = new_id();
    let clone_dir =
        std::env::temp_dir().join(format!("rspanel-appstore-clone-{}", uuid::Uuid::now_v7()));
    let cache_root = PathBuf::from(&state.config.app_store.cache_dir);
    let snapshots_root = cache_root.join("snapshots");
    let snapshot_dir = snapshots_root.join(&snapshot_id);
    let outcome = tauri_blocking({
        let url = source.url.clone();
        let git_ref = source.git_ref.clone();
        let trust_mode = source.trust_mode.clone();
        let pinned = source.pinned_fingerprint.clone();
        let pending = source.pending_fingerprint.clone();
        let source_id = source_id.to_string();
        let snapshot_id = snapshot_id.clone();
        let clone_dir = clone_dir.clone();
        let snapshot_dir = snapshot_dir.clone();
        let source_auth = source_auth.clone();
        move || -> Result<(AppSourceSnapshotRow, Vec<AppCatalogCacheRow>, String, Option<String>), String> {
            let _ = fs::remove_dir_all(&clone_dir);
            let result = (|| -> Result<(AppSourceSnapshotRow, Vec<AppCatalogCacheRow>, String, Option<String>), String> {
                let askpass_dir = source_auth.as_ref().map(|_| {
                    std::env::temp_dir().join(format!(
                        "rspanel-git-askpass-{}",
                        uuid::Uuid::now_v7()
                    ))
                });
                let askpass_script = if let Some(dir) = &askpass_dir {
                    fs::create_dir_all(dir).map_err(|e| format!("create askpass dir failed: {e}"))?;
                    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
                    let script = dir.join("askpass.sh");
                    fs::write(
                        &script,
                        "#!/bin/sh\ncase \"$1\" in\n  Username*) printf '%s\\n' \"$RSPANEL_GIT_USERNAME\" ;;\n  Password*) printf '%s\\n' \"$RSPANEL_GIT_PASSWORD\" ;;\n  *) exit 1 ;;\nesac\n",
                    )
                    .map_err(|e| format!("write askpass script failed: {e}"))?;
                    let _ = fs::set_permissions(&script, fs::Permissions::from_mode(0o700));
                    Some(script)
                } else {
                    None
                };
                let clone_result = (|| -> Result<String, String> {
                    let pin = if url.starts_with("https://") {
                        https_git_resolve_config(&url)?
                    } else {
                        None
                    };
                    let askpass = match (&askpass_script, &source_auth) {
                        (Some(script), Some((username, password))) => Some(GitAskpass {
                            script,
                            username,
                            password,
                        }),
                        _ => None,
                    };
                    clone_source(&url, git_ref.as_deref(), pin.as_deref(), &clone_dir, askpass)
                })();
                if let Some(dir) = &askpass_dir {
                    let _ = fs::remove_dir_all(dir);
                }
                let commit = clone_result.map_err(|e| match &source_auth {
                    Some((_, password)) if !password.is_empty() => e.replace(password, "***"),
                    _ => e,
                })?;
                parse_and_stage(
                    &clone_dir,
                    &snapshot_dir,
                    &trust_mode,
                    pinned.as_deref(),
                    pending.as_deref(),
                    &source_id,
                    &snapshot_id,
                    commit,
                )
            })();
            let _ = fs::remove_dir_all(&clone_dir);
            match result {
                Ok(v) => Ok(v),
                Err(e) => {
                    let _ = fs::remove_dir_all(&snapshot_dir);
                    Err(e)
                }
            }
        }
    })
    .await
    .and_then(|r| r);
    let (snapshot, rows, store_id, pending_fp) = match outcome {
        Ok(v) => v,
        Err(e) => {
            let mut updated = source.clone();
            updated.last_sync_at = Some(now_ms());
            updated.last_error = Some(e.chars().take(500).collect());
            updated.updated_at = now_ms();
            let _ = state.store.update_app_source(&updated).await;
            return Err(e);
        }
    };
    let _ = store_id;
    let now = now_ms();
    state
        .store
        .insert_app_snapshot(&snapshot)
        .await
        .map_err(|e| e.to_string())?;
    for row in &rows {
        state
            .store
            .insert_app_catalog_row(row)
            .await
            .map_err(|e| e.to_string())?;
    }
    if snapshot.status == "active" {
        state
            .store
            .activate_app_snapshot(source_id, &snapshot_id, now)
            .await
            .map_err(|e| e.to_string())?;
    }
    let mut updated = source.clone();
    updated.last_sync_at = Some(now);
    updated.last_commit = Some(snapshot.commit_sha.clone());
    updated.last_index_sha256 = Some(snapshot.index_sha256.clone());
    updated.last_error = if snapshot.status == "awaiting_trust" {
        Some("awaiting trust confirmation".into())
    } else {
        None
    };
    if snapshot.status == "awaiting_trust" {
        if let Some(fp) = &pending_fp {
            updated.pending_fingerprint = Some(fp.clone());
        }
    } else if snapshot.signature_status == "verified" {
        updated.pending_fingerprint = None;
    }
    updated.updated_at = now;
    state
        .store
        .update_app_source(&updated)
        .await
        .map_err(|e| e.to_string())?;
    state.events.publish(EventEnvelope {
        topic: "resources".into(),
        event_type: "app_source.synced".into(),
        ts: now,
        payload: json!({
            "host_id": "local",
            "source_id": source_id,
            "snapshot_id": snapshot_id,
            "commit": snapshot.commit_sha,
            "signature_status": snapshot.signature_status,
            "status": snapshot.status,
            "apps": rows.iter().map(|r| r.app_id.clone()).collect::<HashSet<_>>().len(),
            "versions": rows.len()
        }),
    });
    Ok(json!({
        "source_id": source_id,
        "snapshot_id": snapshot_id,
        "commit": snapshot.commit_sha,
        "signature_status": snapshot.signature_status,
        "status": snapshot.status,
        "apps": rows.iter().map(|r| r.app_id.clone()).collect::<HashSet<_>>().len(),
        "versions": rows.len()
    }))
}

async fn tauri_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("sync task failed: {e}"))
}

pub async fn execute_sync_job(state: &AppState, job: &JobRow) -> Result<Value, Value> {
    let source_id = job
        .params
        .get("source_id")
        .and_then(Value::as_str)
        .ok_or_else(|| json!({"code":"invalid_argument","message":"source_id missing"}))?;
    sync_source(state, source_id)
        .await
        .map_err(|e| json!({"code":"app_source_sync_failed","message":e}))
}

pub fn auto_sync_due(source: &AppSourceRow, now: i64) -> bool {
    if !source.enabled || !source.auto_sync {
        return false;
    }
    let interval_ms = source
        .sync_interval_hours
        .clamp(1, 720)
        .saturating_mul(3_600_000);
    match source.last_sync_at {
        Some(last) => now.saturating_sub(last) >= interval_ms,
        None => true,
    }
}

fn auto_sync_audit(state: &AppState, source_id: &str, job_id: &str) {
    let row = AuditRow {
        id: new_id(),
        ts: now_ms(),
        host_id: Some("local".into()),
        actor_type: "system".into(),
        actor_id: None,
        actor_name: "appstore-scheduler".into(),
        action: "app_sources.sync".into(),
        resource_type: Some("app_source".into()),
        resource_id: Some(source_id.to_string()),
        result: "success".into(),
        error_code: None,
        source_ip: None,
        request_id: None,
        job_id: Some(job_id.to_string()),
        detail: Some(json!({"job_id": job_id, "auto": true})),
    };
    let store = state.store.clone();
    tokio::spawn(async move {
        if let Err(e) = store.insert_audit(&row).await {
            tracing::warn!("failed to write auto sync audit: {e}");
        }
    });
}

pub async fn cleanup_old_app_snapshots(
    state: &AppState,
    keep_superseded: usize,
) -> Result<usize, String> {
    let stacks = state
        .store
        .list_app_stacks(None)
        .await
        .map_err(|e| e.to_string())?;
    let protected: HashSet<String> = stacks
        .iter()
        .filter_map(|s| s.source_snapshot_id.clone())
        .collect();
    let sources = state
        .store
        .list_app_sources()
        .await
        .map_err(|e| e.to_string())?;
    let snapshots_root = PathBuf::from(&state.config.app_store.cache_dir).join("snapshots");
    let mut removed = 0usize;
    for source in sources {
        let snapshots = state
            .store
            .list_app_snapshots(&source.id)
            .await
            .map_err(|e| e.to_string())?;
        let mut kept_superseded = 0usize;
        for snap in snapshots {
            if matches!(snap.status.as_str(), "active" | "awaiting_trust")
                || protected.contains(&snap.id)
            {
                continue;
            }
            if kept_superseded < keep_superseded {
                kept_superseded += 1;
                continue;
            }
            if state
                .store
                .delete_app_snapshot(&snap.id)
                .await
                .map_err(|e| e.to_string())?
            {
                let _ = fs::remove_dir_all(snapshots_root.join(&snap.id));
                removed += 1;
            }
        }
    }
    Ok(removed)
}

pub async fn run_auto_sync_tick(state: &AppState) -> usize {
    let Ok(sources) = state.store.list_app_sources().await else {
        return 0;
    };
    let now = now_ms();
    let mut queued = 0usize;
    for source in sources {
        if !auto_sync_due(&source, now) {
            continue;
        }
        match state.store.has_active_app_sync_job(&source.id).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!("auto sync active job check failed: {e}");
                continue;
            }
        }
        let job_id = new_id();
        let job = JobRow {
            id: job_id.clone(),
            host_id: "local".into(),
            kind: "app-store.sync".into(),
            target_type: Some("app_source".into()),
            target_id: Some(source.id.clone()),
            status: "queued".into(),
            progress: Some(0),
            message: Some(format!("auto sync app source {}", source.name)),
            result_json: None,
            error_json: None,
            created_by: None,
            created_at: now,
            started_at: None,
            finished_at: None,
            params: json!({"source_id": source.id, "auto": true}),
            operation_id: Some(new_id()),
            fencing_token: Some(uuid::Uuid::now_v7().to_string()),
            attempt: 1,
            cancel_requested_at: None,
            lease_expires_at: None,
        };
        if let Err(e) = state.store.create_job(&job).await {
            tracing::warn!("auto sync job create failed: {e}");
            continue;
        }
        auto_sync_audit(state, &source.id, &job_id);
        state.events.publish(EventEnvelope {
            topic: "job".into(),
            event_type: "job.created".into(),
            ts: now,
            payload: json!({
                "job_id": job_id,
                "host_id": "local",
                "kind": "app-store.sync",
                "source_id": source.id,
                "status": "queued",
                "actor": "system",
                "auto": true
            }),
        });
        queued += 1;
    }
    let keep_superseded = std::env::var("RSPANEL_APPSTORE_SNAPSHOT_KEEP")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(2)
        .min(20);
    if let Err(e) = cleanup_old_app_snapshots(state, keep_superseded).await {
        tracing::warn!("appstore snapshot cleanup failed: {e}");
    }
    queued
}

pub fn spawn_auto_sync_scheduler(state: Arc<AppState>) {
    tokio::spawn(async move {
        let tick_secs = std::env::var("RSPANEL_APPSTORE_AUTO_SYNC_TICK_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(300)
            .max(1);
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(tick_secs)).await;
            let queued = run_auto_sync_tick(&state).await;
            if queued > 0 {
                tracing::info!(count = queued, "queued app source auto sync jobs");
            }
        }
    });
}

pub fn source_to_dto(s: &AppSourceRow, snapshot: Option<&AppSourceSnapshotRow>) -> Value {
    json!({
        "id": s.id,
        "name": s.name,
        "kind": s.kind,
        "url": s.url,
        "ref": s.git_ref,
        "trust_mode": s.trust_mode,
        "pinned_fingerprint": s.pinned_fingerprint,
        "pending_fingerprint": s.pending_fingerprint,
        "has_auth": s.auth_secret_id.is_some(),
        "enabled": s.enabled,
        "auto_sync": s.auto_sync,
        "sync_interval_hours": s.sync_interval_hours,
        "last_sync_at": s.last_sync_at,
        "last_commit": s.last_commit,
        "last_index_sha256": s.last_index_sha256,
        "last_error": s.last_error,
        "created_at": s.created_at,
        "updated_at": s.updated_at,
        "snapshot": snapshot.map(|sn| json!({
            "id": sn.id,
            "commit": sn.commit_sha,
            "index_sha256": sn.index_sha256,
            "signature_status": sn.signature_status,
            "trusted_fingerprint": sn.trusted_fingerprint,
            "status": sn.status,
            "fetched_at": sn.fetched_at,
            "activated_at": sn.activated_at
        }))
    })
}

pub fn catalog_key(
    rows: &[AppCatalogCacheRow],
) -> BTreeMap<(String, String), Vec<AppCatalogCacheRow>> {
    let mut map: BTreeMap<(String, String), Vec<AppCatalogCacheRow>> = BTreeMap::new();
    for r in rows {
        map.entry((r.source_id.clone(), r.app_id.clone()))
            .or_default()
            .push(r.clone());
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_source_validation_blocks_userinfo_insecure_and_private_targets() {
        assert!(valid_source_url("https://github.com/org/repo.git"));
        assert!(!valid_source_url(
            "https://user:pass@github.com/org/repo.git"
        ));
        assert!(!valid_source_url("http://github.com/org/repo.git"));
        assert!(!valid_source_url("https://github.com/org/repo with space"));
        assert!(valid_git_ref("main"));
        assert!(valid_git_ref("refs/tags/v1.0.0"));
        assert!(!valid_git_ref("-c"));
        assert!(!valid_git_ref("a b"));
        assert!(!valid_git_ref("a..b"));
        assert!(https_git_resolve_config("https://localhost/repo.git").is_err());
        assert!(https_git_resolve_config("https://127.0.0.1/repo.git").is_err());
        assert!(https_git_resolve_config("https://169.254.169.254/latest").is_err());
        assert!(
            https_git_resolve_config("https://93.184.216.34/org/repo.git")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn auto_sync_due_and_source_auth_validation() {
        let mut src = AppSourceRow {
            id: "s1".into(),
            name: "s".into(),
            kind: "custom".into(),
            url: "https://example.com/repo.git".into(),
            git_ref: None,
            trust_mode: "tofu".into(),
            pinned_fingerprint: None,
            pending_fingerprint: None,
            auth_secret_id: None,
            enabled: true,
            auto_sync: true,
            sync_interval_hours: 24,
            last_sync_at: None,
            last_commit: None,
            last_index_sha256: None,
            last_error: None,
            created_by: None,
            created_at: 0,
            updated_at: 0,
        };
        assert!(auto_sync_due(&src, 1_000));
        src.last_sync_at = Some(0);
        assert!(!auto_sync_due(&src, 24 * 3_600_000 - 1));
        assert!(auto_sync_due(&src, 24 * 3_600_000));
        src.auto_sync = false;
        assert!(!auto_sync_due(&src, 24 * 3_600_000));
        src.auto_sync = true;
        src.enabled = false;
        assert!(!auto_sync_due(&src, 24 * 3_600_000));
        assert!(valid_source_auth("token", "ghp_abc123"));
        assert!(!valid_source_auth("", "x"));
        assert!(!valid_source_auth("user", "line1\nline2"));
        assert!(!valid_source_auth("bad\nuser", "x"));
    }
}
