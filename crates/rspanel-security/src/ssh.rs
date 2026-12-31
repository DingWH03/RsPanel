//! SSH hardening with managed fragment, sshd validation and local confirmation/rollback window.
use crate::SecurityError;
use crate::context::{
    SecurityContext, ensure_private_dir, now_ms, random_token, sha256_hex, write_atomic,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::Path;

const MAIN_REL: &str = "etc/ssh/sshd_config";
const FRAGMENT_REL: &str = "etc/ssh/sshd_config.d/99-rspanel.conf";
const MANAGED_DISPLAY_PATH: &str = "/etc/ssh/sshd_config.d/99-rspanel.conf";
const INCLUDE_LINE: &str = "Include /etc/ssh/sshd_config.d/*.conf";

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SshOptions {
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub password_authentication: Option<bool>,
    #[serde(default)]
    pub permit_root_login: Option<String>,
    #[serde(default)]
    pub pubkey_authentication: Option<bool>,
    #[serde(default)]
    pub max_auth_tries: Option<u8>,
    #[serde(default)]
    pub permit_empty_passwords: Option<bool>,
    #[serde(default)]
    pub allow_tcp_forwarding: Option<String>,
    #[serde(default)]
    pub x11_forwarding: Option<bool>,
}

fn bool_opt(map: &Map<String, Value>, key: &str) -> Result<Option<bool>, SecurityError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(SecurityError::Invalid(format!("{key} must be a boolean"))),
    }
}

fn parse_options(value: &Value) -> Result<SshOptions, SecurityError> {
    let Some(map) = value.as_object() else {
        return Err(SecurityError::Invalid("options must be an object".into()));
    };
    const ALLOWED: &[&str] = &[
        "port",
        "password_authentication",
        "permit_root_login",
        "pubkey_authentication",
        "max_auth_tries",
        "permit_empty_passwords",
        "allow_tcp_forwarding",
        "x11_forwarding",
    ];
    for key in map.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(SecurityError::Invalid(format!(
                "unsupported ssh option: {key}"
            )));
        }
    }
    let port = match map.get("port") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_u64()
                .ok_or_else(|| SecurityError::Invalid("port must be a number".into()))?;
            if !(1..=65535).contains(&n) {
                return Err(SecurityError::Invalid("port must be 1..65535".into()));
            }
            Some(n as u16)
        }
    };
    let permit_root_login = match map.get("permit_root_login") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| SecurityError::Invalid("permit_root_login must be a string".into()))?
                .trim()
                .to_ascii_lowercase();
            if !matches!(
                s.as_str(),
                "yes" | "no" | "prohibit-password" | "forced-commands-only"
            ) {
                return Err(SecurityError::Invalid(
                    "permit_root_login must be yes|no|prohibit-password|forced-commands-only"
                        .into(),
                ));
            }
            Some(s)
        }
    };
    let allow_tcp_forwarding = match map.get("allow_tcp_forwarding") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| {
                    SecurityError::Invalid("allow_tcp_forwarding must be a string".into())
                })?
                .trim()
                .to_ascii_lowercase();
            if !matches!(s.as_str(), "yes" | "no" | "local" | "remote") {
                return Err(SecurityError::Invalid(
                    "allow_tcp_forwarding must be yes|no|local|remote".into(),
                ));
            }
            Some(s)
        }
    };
    let max_auth_tries = match map.get("max_auth_tries") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_u64()
                .ok_or_else(|| SecurityError::Invalid("max_auth_tries must be a number".into()))?;
            if !(1..=10).contains(&n) {
                return Err(SecurityError::Invalid(
                    "max_auth_tries must be 1..10".into(),
                ));
            }
            Some(n as u8)
        }
    };
    let opts = SshOptions {
        port,
        password_authentication: bool_opt(map, "password_authentication")?,
        permit_root_login,
        pubkey_authentication: bool_opt(map, "pubkey_authentication")?,
        max_auth_tries,
        permit_empty_passwords: bool_opt(map, "permit_empty_passwords")?,
        allow_tcp_forwarding,
        x11_forwarding: bool_opt(map, "x11_forwarding")?,
    };
    if opts == SshOptions::default() {
        return Err(SecurityError::Invalid(
            "at least one ssh option must be provided".into(),
        ));
    }
    Ok(opts)
}

fn yn(v: bool) -> &'static str {
    if v { "yes" } else { "no" }
}

fn render_fragment(opts: &SshOptions) -> String {
    let mut out = String::from("# Managed by RsPanel; changes may be overwritten.\n");
    if let Some(port) = opts.port {
        out.push_str(&format!("Port {port}\n"));
    }
    if let Some(v) = opts.password_authentication {
        out.push_str(&format!("PasswordAuthentication {}\n", yn(v)));
    }
    if let Some(v) = &opts.permit_root_login {
        out.push_str(&format!("PermitRootLogin {v}\n"));
    }
    if let Some(v) = opts.pubkey_authentication {
        out.push_str(&format!("PubkeyAuthentication {}\n", yn(v)));
    }
    if let Some(v) = opts.max_auth_tries {
        out.push_str(&format!("MaxAuthTries {v}\n"));
    }
    if let Some(v) = opts.permit_empty_passwords {
        out.push_str(&format!("PermitEmptyPasswords {}\n", yn(v)));
    }
    if let Some(v) = &opts.allow_tcp_forwarding {
        out.push_str(&format!("AllowTcpForwarding {v}\n"));
    }
    if let Some(v) = opts.x11_forwarding {
        out.push_str(&format!("X11Forwarding {}\n", yn(v)));
    }
    out
}

fn parse_fragment(text: &str) -> SshOptions {
    let mut opts = SshOptions::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("").to_ascii_lowercase();
        let val = parts.next().unwrap_or("").to_ascii_lowercase();
        match key.as_str() {
            "port" => opts.port = val.parse().ok(),
            "passwordauthentication" => opts.password_authentication = Some(val == "yes"),
            "permitrootlogin" => opts.permit_root_login = Some(val),
            "pubkeyauthentication" => opts.pubkey_authentication = Some(val == "yes"),
            "maxauthtries" => opts.max_auth_tries = val.parse().ok(),
            "permitemptypasswords" => opts.permit_empty_passwords = Some(val == "yes"),
            "allowtcpforwarding" => opts.allow_tcp_forwarding = Some(val),
            "x11forwarding" => opts.x11_forwarding = Some(val == "yes"),
            _ => {}
        }
    }
    opts
}

fn has_managed_include(main_text: &str) -> bool {
    main_text.lines().any(|line| {
        let t = line.trim();
        if t.starts_with('#') {
            return false;
        }
        let lower = t.to_ascii_lowercase();
        lower.starts_with("include ") && lower.contains("sshd_config.d")
    })
}

fn validate_sshd(ctx: &SecurityContext, main_path: &Path) -> Result<(), SecurityError> {
    let main_str = main_path.to_string_lossy().to_string();
    match ctx.run("sshd", &["-t", "-f", &main_str]) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let detail = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            Err(SecurityError::ConfigValidation(detail.trim().to_string()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(SecurityError::DependencyMissing(
                "sshd binary is required to validate SSH config".into(),
            ))
        }
        Err(e) => Err(SecurityError::Io(e)),
    }
}

fn reload_sshd(ctx: &SecurityContext) -> Result<(), SecurityError> {
    if !ctx.command_exists("systemctl") {
        return Err(SecurityError::DependencyMissing(
            "systemctl is required to reload sshd".into(),
        ));
    }
    let mut last = String::new();
    for unit in ["ssh", "sshd"] {
        match ctx.run_checked("systemctl", &["reload", unit]) {
            Ok(_) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
    }
    for unit in ["ssh", "sshd"] {
        match ctx.run_checked("systemctl", &["try-reload-or-restart", unit]) {
            Ok(_) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
    }
    Err(SecurityError::Command(format!(
        "failed to reload sshd via systemctl: {last}"
    )))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SshPending {
    host_id: String,
    operation_id: String,
    created_at: i64,
    expires_at: i64,
    token_hash: String,
    new_fragment_hash: String,
    old_fragment: Option<String>,
    old_main: Option<String>,
    main_changed: bool,
    fragment_rel: String,
    main_rel: String,
}

fn pending_file(ctx: &SecurityContext, op_id: &str) -> std::path::PathBuf {
    ctx.pending_ssh_dir().join(format!("{op_id}.json"))
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn write_result(ctx: &SecurityContext, pending: &SshPending, status: &str, reason: Option<&str>) {
    let dir = ctx.backup_dir("ssh", &pending.operation_id);
    let path = dir.join("result.json");
    let body = json!({
        "operation_id": pending.operation_id,
        "host_id": pending.host_id,
        "status": status,
        "reason": reason,
        "ts": now_ms()
    });
    let _ = write_atomic(
        &path,
        serde_json::to_string_pretty(&body)
            .unwrap_or_default()
            .as_bytes(),
        0o600,
    );
}

fn restore_fragment(ctx: &SecurityContext, pending: &SshPending) -> Result<(), SecurityError> {
    let fragment_path = ctx.path(&pending.fragment_rel);
    match &pending.old_fragment {
        Some(old) => write_atomic(&fragment_path, old.as_bytes(), 0o644)?,
        None => {
            if fragment_path.exists() {
                fs::remove_file(&fragment_path)?;
            }
        }
    }
    if pending.main_changed
        && let Some(old_main) = &pending.old_main
    {
        let main_path = ctx.path(&pending.main_rel);
        write_atomic(&main_path, old_main.as_bytes(), 0o644)?;
    }
    Ok(())
}

fn rollback_pending(
    ctx: &SecurityContext,
    pending: &SshPending,
    reason: &str,
) -> Result<Value, SecurityError> {
    restore_fragment(ctx, pending)?;
    let reload = reload_sshd(ctx);
    let _ = fs::remove_file(pending_file(ctx, &pending.operation_id));
    write_result(
        ctx,
        pending,
        "rolled_back",
        Some(if reload.is_ok() {
            reason.to_string()
        } else {
            format!("{reason}; reload failed")
        })
        .as_deref(),
    );
    Ok(json!({
        "host_id": pending.host_id,
        "operation_id": pending.operation_id,
        "status": "rolled_back",
        "reason": reason,
        "reloaded": reload.is_ok()
    }))
}

pub fn ssh_apply_with(
    ctx: &SecurityContext,
    host_id: &str,
    params: &Value,
) -> Result<Value, SecurityError> {
    let options = parse_options(
        params
            .get("options")
            .ok_or_else(|| SecurityError::Invalid("options are required".into()))?,
    )?;
    let ttl_secs = params
        .get("ttl_secs")
        .and_then(Value::as_u64)
        .unwrap_or(60)
        .clamp(1, 600);
    let main_path = ctx.path(MAIN_REL);
    let fragment_path = ctx.path(FRAGMENT_REL);
    let main_text = fs::read_to_string(&main_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SecurityError::NotFound(format!("sshd main config not found: {main_path:?}"))
        } else {
            SecurityError::Io(e)
        }
    })?;
    let old_fragment = fs::read_to_string(&fragment_path).ok();
    let main_changed = !has_managed_include(&main_text);
    let old_main = main_changed.then(|| main_text.clone());
    if main_changed {
        let mut new_main = main_text.clone();
        if !new_main.ends_with('\n') {
            new_main.push('\n');
        }
        new_main.push_str(INCLUDE_LINE);
        new_main.push('\n');
        write_atomic(&main_path, new_main.as_bytes(), 0o644)?;
    }
    let new_fragment = render_fragment(&options);
    write_atomic(&fragment_path, new_fragment.as_bytes(), 0o644)?;
    if let Err(e) = validate_sshd(ctx, &main_path) {
        if let Some(old) = &old_fragment {
            let _ = write_atomic(&fragment_path, old.as_bytes(), 0o644);
        } else {
            let _ = fs::remove_file(&fragment_path);
        }
        if let Some(old) = &old_main {
            let _ = write_atomic(&main_path, old.as_bytes(), 0o644);
        }
        return Err(match e {
            SecurityError::ConfigValidation(m) => SecurityError::ConfigValidation(m),
            other => other,
        });
    }
    let operation_id = uuid::Uuid::now_v7().to_string();
    let token = random_token();
    let token_hash = sha256_hex(token.as_bytes());
    let created_at = now_ms();
    let expires_at = created_at + ttl_secs as i64 * 1000;
    let new_fragment_hash = sha256_hex(new_fragment.as_bytes());
    let pending = SshPending {
        host_id: host_id.to_string(),
        operation_id: operation_id.clone(),
        created_at,
        expires_at,
        token_hash,
        new_fragment_hash: new_fragment_hash.clone(),
        old_fragment: old_fragment.clone(),
        old_main: old_main.clone(),
        main_changed,
        fragment_rel: FRAGMENT_REL.into(),
        main_rel: MAIN_REL.into(),
    };
    let backup_dir = ctx.backup_dir("ssh", &operation_id);
    if let Some(old) = &old_fragment {
        let _ = write_atomic(&backup_dir.join("old-fragment.conf"), old.as_bytes(), 0o600);
    }
    if let Some(old) = &old_main {
        let _ = write_atomic(&backup_dir.join("old-main.conf"), old.as_bytes(), 0o600);
    }
    let pending_dir = ctx.pending_ssh_dir();
    ensure_private_dir(&pending_dir)?;
    let body = serde_json::to_string_pretty(&pending).unwrap_or_default();
    write_atomic(&pending_file(ctx, &operation_id), body.as_bytes(), 0o600)?;
    if let Err(e) = reload_sshd(ctx) {
        // Reload failed: immediately restore previous configuration and remove transaction.
        let _ = restore_fragment(ctx, &pending);
        let _ = fs::remove_file(pending_file(ctx, &operation_id));
        let _ = reload_sshd(ctx);
        write_result(ctx, &pending, "rolled_back", Some("reload failed"));
        return Err(SecurityError::ReloadFailed(format!(
            "sshd reload failed; previous configuration restored: {e}"
        )));
    }
    Ok(json!({
        "host_id": host_id,
        "operation_id": operation_id,
        "confirm_token": token,
        "created_at": created_at,
        "expires_at": expires_at,
        "fragment_hash": new_fragment_hash,
        "managed_fragment_path": MANAGED_DISPLAY_PATH,
        "options": options,
        "message": format!("SSH options applied; confirm within {ttl_secs}s or changes roll back automatically")
    }))
}

pub fn ssh_confirm_with(
    ctx: &SecurityContext,
    host_id: &str,
    token: &str,
) -> Result<Value, SecurityError> {
    let token = token.trim();
    if token.is_empty() || token.len() > 256 {
        return Err(SecurityError::Confirmation(
            "invalid confirmation token".into(),
        ));
    }
    let token_hash = sha256_hex(token.as_bytes());
    let dir = ctx.pending_ssh_dir();
    let mut found: Option<(std::path::PathBuf, SshPending)> = None;
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            if entry.path().extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(p) = serde_json::from_str::<SshPending>(&text) else {
                continue;
            };
            if p.host_id == host_id && constant_time_eq(&p.token_hash, &token_hash) {
                found = Some((entry.path(), p));
                break;
            }
        }
    }
    let Some((path, pending)) = found else {
        return Err(SecurityError::Confirmation(
            "confirmation token is invalid or already used".into(),
        ));
    };
    let now = now_ms();
    if pending.expires_at <= now {
        let _ = rollback_pending(ctx, &pending, "confirmation window expired");
        return Err(SecurityError::Confirmation(
            "confirmation window expired; SSH changes were rolled back".into(),
        ));
    }
    let fragment_path = ctx.path(&pending.fragment_rel);
    let current = fs::read_to_string(&fragment_path).unwrap_or_default();
    if sha256_hex(current.as_bytes()) != pending.new_fragment_hash {
        return Err(SecurityError::Confirmation(
            "managed SSH config changed after apply; confirmation rejected".into(),
        ));
    }
    fs::remove_file(&path)?;
    write_result(ctx, &pending, "confirmed", None);
    Ok(json!({
        "host_id": host_id,
        "operation_id": pending.operation_id,
        "confirmed": true,
        "confirmed_at": now
    }))
}

pub fn ssh_pending_summaries_with(ctx: &SecurityContext) -> Vec<Value> {
    let mut items = Vec::new();
    if let Ok(rd) = fs::read_dir(ctx.pending_ssh_dir()) {
        for entry in rd.flatten() {
            if entry.path().extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(entry.path())
                && let Ok(p) = serde_json::from_str::<SshPending>(&text)
            {
                items.push(json!({
                    "operation_id": p.operation_id,
                    "host_id": p.host_id,
                    "created_at": p.created_at,
                    "expires_at": p.expires_at
                }));
            }
        }
    }
    items.sort_by_key(|v| v.get("created_at").and_then(Value::as_i64).unwrap_or(0));
    items
}

/// Scan pending SSH transactions and roll back any expired ones. Also called on Agent startup.
pub fn recover_pending_with(ctx: &SecurityContext, now: i64) -> Vec<Value> {
    let mut results = Vec::new();
    let dir = ctx.pending_ssh_dir();
    if let Ok(rd) = fs::read_dir(&dir) {
        for entry in rd.flatten() {
            if entry.path().extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(p) = serde_json::from_str::<SshPending>(&text) else {
                continue;
            };
            if p.expires_at <= now {
                match rollback_pending(ctx, &p, "confirmation window expired") {
                    Ok(v) => results.push(v),
                    Err(e) => results.push(json!({
                        "operation_id": p.operation_id,
                        "status": "rollback_failed",
                        "error": e.to_string()
                    })),
                }
            }
        }
    }
    results
}

pub fn ssh_status_with(ctx: &SecurityContext) -> Value {
    let managed_path = ctx.path(FRAGMENT_REL);
    let managed = fs::read_to_string(&managed_path).ok();
    let options = managed.as_deref().map(parse_fragment).unwrap_or_default();
    let effective = ctx.run_ok("sshd", &["-T"]).or_else(|| {
        ctx.run_ok(
            "sshd",
            &["-T", "-C", "user=root,host=localhost,addr=127.0.0.1"],
        )
    });
    let mut port: u16 = options.port.unwrap_or(22);
    let mut password_auth = "unknown".to_string();
    let mut root_login = "unknown".to_string();
    let mut pubkey_auth = "unknown".to_string();
    let mut max_auth_tries = "unknown".to_string();
    let mut permit_empty = "unknown".to_string();
    let mut tcp_forwarding = "unknown".to_string();
    let mut x11 = "unknown".to_string();
    if let Some(text) = &effective {
        for line in text.lines() {
            let mut p = line.split_whitespace();
            match (p.next(), p.next()) {
                (Some("port"), Some(v)) => {
                    if let Ok(n) = v.parse() {
                        port = n;
                    }
                }
                (Some("passwordauthentication"), Some(v)) => password_auth = v.to_string(),
                (Some("permitrootlogin"), Some(v)) => root_login = v.to_string(),
                (Some("pubkeyauthentication"), Some(v)) => pubkey_auth = v.to_string(),
                (Some("maxauthtries"), Some(v)) => max_auth_tries = v.to_string(),
                (Some("permitemptypasswords"), Some(v)) => permit_empty = v.to_string(),
                (Some("allowtcpforwarding"), Some(v)) => tcp_forwarding = v.to_string(),
                (Some("x11forwarding"), Some(v)) => x11 = v.to_string(),
                _ => {}
            }
        }
    }
    let pending = ssh_pending_summaries_with(ctx);
    json!({
        "available": ctx.command_exists("sshd") || ctx.command_exists("ssh"),
        "port": port,
        "password_authentication": password_auth,
        "permit_root_login": root_login,
        "pubkey_authentication": pubkey_auth,
        "max_auth_tries": max_auth_tries,
        "permit_empty_passwords": permit_empty,
        "allow_tcp_forwarding": tcp_forwarding,
        "x11_forwarding": x11,
        "managed_fragment": managed,
        "managed_fragment_path": MANAGED_DISPLAY_PATH,
        "options": options,
        "effective_available": effective.is_some(),
        "pending": pending
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn setup() -> (std::path::PathBuf, SecurityContext) {
        let root = std::env::temp_dir().join(format!(
            "rspanel-security-ssh-test-{}",
            uuid::Uuid::now_v7()
        ));
        let bin = root.join("bin");
        fs::create_dir_all(root.join("etc/ssh/sshd_config.d")).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let main = root.join("etc/ssh/sshd_config");
        fs::write(&main, "# test sshd config\n").unwrap();
        let sshd_script = format!(
            "#!/bin/sh\nif [ -f \"{bin}/fail_sshd\" ]; then echo bad config >&2; exit 1; fi\nexit 0\n",
            bin = bin.display()
        );
        let sshd_path = bin.join("sshd");
        fs::write(&sshd_path, sshd_script).unwrap();
        let systemctl_script = format!(
            "#!/bin/sh\necho \"$@\" >> \"{bin}/systemctl.log\"\nif [ -f \"{bin}/fail_systemctl\" ]; then echo reload failed >&2; exit 1; fi\nexit 0\n",
            bin = bin.display()
        );
        let sc_path = bin.join("systemctl");
        fs::write(&sc_path, systemctl_script).unwrap();
        for p in [&sshd_path, &sc_path] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let ctx = SecurityContext::with_root(&root).with_bin_dir(&bin);
        (root, ctx)
    }

    #[test]
    fn parses_and_validates_options() {
        let opts = parse_options(&json!({
            "port": 2222,
            "password_authentication": false,
            "permit_root_login": "prohibit-password",
            "max_auth_tries": 3
        }))
        .unwrap();
        assert_eq!(opts.port, Some(2222));
        assert_eq!(opts.max_auth_tries, Some(3));
        assert!(parse_options(&json!({"bogus": 1})).is_err());
        assert!(parse_options(&json!({"port": 70000})).is_err());
        assert!(parse_options(&json!({"permit_root_login": "maybe"})).is_err());
        assert!(parse_options(&json!({"password_authentication": "no"})).is_err());
        assert!(parse_options(&json!({})).is_err());
        let rendered = render_fragment(&opts);
        assert!(rendered.contains("Port 2222"));
        assert!(rendered.contains("PasswordAuthentication no"));
        assert!(rendered.contains("PermitRootLogin prohibit-password"));
        let parsed = parse_fragment(&rendered);
        assert_eq!(parsed.port, Some(2222));
        assert_eq!(parsed.password_authentication, Some(false));
    }

    #[test]
    fn apply_confirm_and_rollback_flow() {
        let (root, ctx) = setup();
        let main = root.join("etc/ssh/sshd_config");
        let fragment = root.join("etc/ssh/sshd_config.d/99-rspanel.conf");
        let applied = ssh_apply_with(
            &ctx,
            "local",
            &json!({
                "options": {
                    "port": 2222,
                    "password_authentication": false,
                    "permit_root_login": "prohibit-password",
                    "max_auth_tries": 3
                },
                "ttl_secs": 60
            }),
        )
        .unwrap();
        assert_eq!(applied["host_id"], "local");
        let token = applied["confirm_token"].as_str().unwrap().to_string();
        let op_id = applied["operation_id"].as_str().unwrap().to_string();
        let main_text = fs::read_to_string(&main).unwrap();
        assert!(main_text.contains("sshd_config.d"));
        let frag_text = fs::read_to_string(&fragment).unwrap();
        assert!(frag_text.contains("Port 2222"));
        assert!(frag_text.contains("PasswordAuthentication no"));
        assert_eq!(ssh_pending_summaries_with(&ctx).len(), 1);
        let status = ssh_status_with(&ctx);
        assert_eq!(status["options"]["port"], 2222);
        assert_eq!(status["pending"].as_array().unwrap().len(), 1);

        let confirm = ssh_confirm_with(&ctx, "local", &token).unwrap();
        assert_eq!(confirm["confirmed"], true);
        assert_eq!(confirm["operation_id"], op_id.as_str());
        assert!(ssh_pending_summaries_with(&ctx).is_empty());
        assert!(fs::read_to_string(&fragment).unwrap().contains("Port 2222"));
        // Token is one-time.
        assert!(ssh_confirm_with(&ctx, "local", &token).is_err());
        assert!(ssh_confirm_with(&ctx, "other", &token).is_err());

        // Apply a second change with a 1s window and let it expire.
        let applied2 = ssh_apply_with(
            &ctx,
            "local",
            &json!({
                "options": {"port": 2200, "max_auth_tries": 5},
                "ttl_secs": 1
            }),
        )
        .unwrap();
        assert!(applied2["confirm_token"].as_str().unwrap().len() >= 32);
        assert!(fs::read_to_string(&fragment).unwrap().contains("Port 2200"));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let rolled = recover_pending_with(&ctx, now_ms());
        assert_eq!(rolled.len(), 1);
        assert_eq!(rolled[0]["status"], "rolled_back");
        let frag_after = fs::read_to_string(&fragment).unwrap();
        assert!(frag_after.contains("Port 2222"));
        assert!(!frag_after.contains("Port 2200"));
        assert!(ssh_pending_summaries_with(&ctx).is_empty());
        // Confirm after expiration reports failure.
        let expired_token = applied2["confirm_token"].as_str().unwrap();
        assert!(ssh_confirm_with(&ctx, "local", expired_token).is_err());

        // Validation failure restores old fragment and does not create a pending record.
        fs::write(&fragment, "Port 2222\n").unwrap();
        let fail_marker = ctx.bin_dir.as_ref().unwrap().join("fail_sshd");
        fs::write(&fail_marker, "1").unwrap();
        let err = ssh_apply_with(
            &ctx,
            "local",
            &json!({"options": {"port": 2299, "password_authentication": true}}),
        )
        .unwrap_err();
        assert!(matches!(err, SecurityError::ConfigValidation(_)));
        assert_eq!(fs::read_to_string(&fragment).unwrap(), "Port 2222\n");
        assert!(ssh_pending_summaries_with(&ctx).is_empty());
        fs::remove_file(&fail_marker).unwrap();

        // Reload failure restores previous config and main include change.
        let main_before = fs::read_to_string(&main).unwrap();
        // Remove the include line to model a host that lacked it originally.
        let main_without = "# test sshd config\n";
        fs::write(&main, main_without).unwrap();
        let fail_sys = ctx.bin_dir.as_ref().unwrap().join("fail_systemctl");
        fs::write(&fail_sys, "1").unwrap();
        let err = ssh_apply_with(&ctx, "local", &json!({"options": {"port": 2288}})).unwrap_err();
        assert!(matches!(err, SecurityError::ReloadFailed(_)));
        assert_eq!(fs::read_to_string(&main).unwrap(), main_without);
        assert_eq!(fs::read_to_string(&fragment).unwrap(), "Port 2222\n");
        assert!(ssh_pending_summaries_with(&ctx).is_empty());
        fs::remove_file(&fail_sys).unwrap();
        let _ = main_before;
        let _ = std::fs::remove_dir_all(&root);
    }
}
