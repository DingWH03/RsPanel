//! Nginx/OpenResty site configuration rendering, versioned apply and TLS certificates.
pub mod acme;
pub mod health;
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SitesError {
    #[error("dependency missing: {0}")]
    DependencyMissing(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("config test failed: {0}")]
    ConfigTest(String),
    #[error("apply failed and rolled back: {0}")]
    ApplyFailedRolledBack(String),
    #[error("acme error: {0}")]
    Acme(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, SitesError>;

pub const DEFAULT_ACME_ROOT: &str = "/var/www/rspanel-acme";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    pub kind: String,
    pub installed: bool,
    pub version: Option<String>,
    pub binary: Option<String>,
    pub managed_include_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct SiteOptions {
    pub client_max_body_size: Option<String>,
    pub proxy_read_timeout: Option<u64>,
    pub gzip: Option<bool>,
    pub hsts: Option<bool>,
    pub spa_fallback: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteSpec {
    pub name: String,
    pub kind: String,
    pub domains: Vec<String>,
    pub listen_port: u16,
    #[serde(default)]
    pub root_path: Option<String>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ssl_enabled: bool,
    #[serde(default)]
    pub certificate_id: Option<String>,
    #[serde(default)]
    pub options: SiteOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyResult {
    pub config_path: String,
    pub config_hash: String,
    pub rendered: String,
    #[serde(default)]
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteStatusInfo {
    pub name: String,
    pub exists: bool,
    pub config_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CertificateInfo {
    pub domains: Vec<String>,
    pub issuer: Option<String>,
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
    pub fingerprint: String,
    pub has_private_key: bool,
}

pub fn valid_site_name(name: &str) -> bool {
    valid_token(name, "-_.")
}

pub fn valid_certificate_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn find_bin(name: &str) -> Option<String> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

pub fn detect_servers(managed_override: Option<&str>) -> Vec<ServerInfo> {
    let mut out = Vec::new();
    for (kind, bin) in [("openresty", "openresty"), ("nginx", "nginx")] {
        let binary = find_bin(bin);
        let version = binary
            .as_ref()
            .and_then(|b| Command::new(b).arg("-v").output().ok())
            .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string());
        let default_dir = if kind == "openresty" {
            "/usr/local/openresty/nginx/conf/conf.d"
        } else {
            "/etc/nginx/conf.d"
        };
        let dir = managed_override
            .filter(|s| !s.is_empty())
            .unwrap_or(default_dir)
            .to_string();
        out.push(ServerInfo {
            kind: kind.into(),
            installed: binary.is_some(),
            version,
            binary,
            managed_include_dir: Some(dir),
        });
    }
    out
}

fn valid_domain(d: &str) -> bool {
    if d.is_empty() || d.len() > 253 {
        return false;
    }
    let d = d.strip_prefix("*.").unwrap_or(d);
    !d.is_empty()
        && !d.starts_with('.')
        && !d.ends_with('.')
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !d.contains("..")
}

fn valid_token(s: &str, allow_chars: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || allow_chars.contains(c))
}

fn validate_body_size(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.len() > 16 {
        return false;
    }
    let digits = s.trim_end_matches(['k', 'K', 'm', 'M', 'g', 'G']);
    !digits.is_empty() && digits.len() <= 10 && digits.chars().all(|c| c.is_ascii_digit())
}

pub fn validate(spec: &SiteSpec) -> Result<()> {
    if !valid_site_name(&spec.name) {
        return Err(SitesError::Validation("invalid site name".into()));
    }
    if spec.domains.is_empty()
        || spec.domains.len() > 100
        || !spec.domains.iter().all(|d| valid_domain(d))
    {
        return Err(SitesError::Validation("invalid domains".into()));
    }
    if spec.listen_port == 0 {
        return Err(SitesError::Validation(
            "listen_port must be 1..=65535".into(),
        ));
    }
    if spec.ssl_enabled {
        match spec.certificate_id.as_deref() {
            Some(id) if valid_certificate_id(id) => {}
            _ => {
                return Err(SitesError::Validation(
                    "ssl_enabled requires a valid certificate_id".into(),
                ));
            }
        }
    } else if spec.certificate_id.is_some() {
        return Err(SitesError::Validation(
            "certificate_id requires ssl_enabled=true".into(),
        ));
    }
    if let Some(size) = &spec.options.client_max_body_size
        && !validate_body_size(size)
    {
        return Err(SitesError::Validation(
            "invalid client_max_body_size (digits with optional k/m/g suffix)".into(),
        ));
    }
    if let Some(t) = spec.options.proxy_read_timeout
        && !(1..=3600).contains(&t)
    {
        return Err(SitesError::Validation(
            "proxy_read_timeout must be 1..=3600 seconds".into(),
        ));
    }
    match spec.kind.as_str() {
        "static" => {
            let root = spec.root_path.as_deref().unwrap_or("");
            if root.is_empty()
                || !root.starts_with('/')
                || root.chars().any(|c| c.is_control() || c == ';')
                || root.contains("..")
            {
                return Err(SitesError::Validation(
                    "static site requires a valid absolute root_path".into(),
                ));
            }
        }
        "proxy" | "reverse_proxy" => {
            let up = spec.upstream.as_deref().unwrap_or("");
            let Some(rest) = up
                .strip_prefix("http://")
                .or_else(|| up.strip_prefix("https://"))
            else {
                return Err(SitesError::Validation(
                    "proxy upstream must start with http:// or https://".into(),
                ));
            };
            let hostport = rest.split('/').next().unwrap_or("");
            let host = hostport.split(':').next().unwrap_or("");
            if !valid_token(host, ".-[]") || hostport.chars().any(|c| c.is_whitespace() || c == ';')
            {
                return Err(SitesError::Validation("invalid upstream host".into()));
            }
            if let Some((_, port)) = hostport.rsplit_once(':')
                && port.parse::<u16>().map(|p| p == 0).unwrap_or(true)
            {
                return Err(SitesError::Validation("invalid upstream port".into()));
            }
        }
        other => {
            return Err(SitesError::Validation(format!(
                "unsupported site kind: {other}"
            )));
        }
    }
    Ok(())
}

fn push_server_options(cfg: &mut String, spec: &SiteSpec, tls: bool) {
    if let Some(size) = &spec.options.client_max_body_size {
        cfg.push_str(&format!("    client_max_body_size {};\n", size.trim()));
    }
    if let Some(gzip) = spec.options.gzip {
        cfg.push_str(&format!("    gzip {};\n", if gzip { "on" } else { "off" }));
    }
    if tls && spec.options.hsts.unwrap_or(false) {
        cfg.push_str("    add_header Strict-Transport-Security \"max-age=31536000\" always;\n");
    }
}

fn push_site_location(cfg: &mut String, spec: &SiteSpec) {
    match spec.kind.as_str() {
        "static" => {
            let root = spec.root_path.as_deref().unwrap_or("/var/www/html");
            let try_files = if spec.options.spa_fallback.unwrap_or(false) {
                "$uri $uri/ /index.html"
            } else {
                "$uri $uri/ =404"
            };
            cfg.push_str(&format!(
                "    root {};\n    index index.html index.htm;\n    location / {{ try_files {}; }}\n",
                root, try_files
            ));
        }
        "proxy" | "reverse_proxy" => {
            let up = spec.upstream.as_deref().unwrap_or("http://127.0.0.1:8080");
            if up.starts_with("https://") {
                cfg.push_str("    # upstream uses TLS\n");
            }
            cfg.push_str(&format!(
                "    location / {{\n        proxy_pass {};\n        proxy_http_version 1.1;\n        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n        proxy_set_header X-Forwarded-Proto $scheme;\n",
                up
            ));
            if let Some(timeout) = spec.options.proxy_read_timeout {
                cfg.push_str(&format!("        proxy_read_timeout {}s;\n", timeout));
            }
            cfg.push_str("    }\n");
        }
        _ => {}
    }
}

fn safe_managed_path(path: &str) -> bool {
    let p = path.trim();
    !p.is_empty()
        && p.starts_with('/')
        && p.len() <= 256
        && !p.contains("..")
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
}

pub fn render_with_cert_dir(spec: &SiteSpec, cert_dir: &str) -> Result<String> {
    render_with_paths(spec, cert_dir, DEFAULT_ACME_ROOT)
}

pub fn render_with_paths(spec: &SiteSpec, cert_dir: &str, acme_root: &str) -> Result<String> {
    validate(spec)?;
    if !safe_managed_path(cert_dir) {
        return Err(SitesError::Validation("invalid cert_dir path".into()));
    }
    if !safe_managed_path(acme_root) {
        return Err(SitesError::Validation("invalid acme_root path".into()));
    }
    let acme_base = acme_root.trim_end_matches('/');
    let safe_name = spec.name.replace(
        |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
        "_",
    );
    let log_dir = if find_bin("openresty").is_some() {
        "/usr/local/openresty/nginx/logs"
    } else {
        "/var/log/nginx"
    };
    let logs = format!(
        "    access_log {}/rspanel-{}-access.log;\n    error_log {}/rspanel-{}-error.log;\n",
        log_dir, safe_name, log_dir, safe_name
    );
    let mut cfg = format!("# managed by rspanel: site {}\n", spec.name);
    if spec.ssl_enabled {
        let http_listen = if spec.listen_port == 443 {
            80
        } else {
            spec.listen_port
        };
        cfg.push_str(&format!(
            "server {{\n    listen {};\n    server_name {};\n{}\n    location ^~ /.well-known/acme-challenge/ {{ root {}; }}\n    location / {{ return 301 https://$host$request_uri; }}\n}}\n",
            http_listen,
            spec.domains.join(" "),
            logs,
            acme_base
        ));
        let cert_id = spec.certificate_id.as_deref().unwrap_or_default();
        let cert_base = cert_dir.trim_end_matches('/');
        cfg.push_str(&format!(
            "server {{\n    listen 443 ssl;\n    server_name {};\n{}\n    ssl_certificate {}/{}/fullchain.pem;\n    ssl_certificate_key {}/{}/privkey.pem;\n    ssl_protocols TLSv1.2 TLSv1.3;\n",
            spec.domains.join(" "),
            logs,
            cert_base,
            cert_id,
            cert_base,
            cert_id
        ));
        push_server_options(&mut cfg, spec, true);
        push_site_location(&mut cfg, spec);
        cfg.push_str("}\n");
    } else {
        cfg.push_str(&format!(
            "server {{\n    listen {};\n    server_name {};\n{}\n    location ^~ /.well-known/acme-challenge/ {{ root {}; }}\n",
            spec.listen_port,
            spec.domains.join(" "),
            logs,
            acme_base
        ));
        push_server_options(&mut cfg, spec, false);
        push_site_location(&mut cfg, spec);
        cfg.push_str("}\n");
    }
    Ok(cfg)
}

pub fn render(spec: &SiteSpec) -> Result<String> {
    render_with_cert_dir(spec, "/etc/rspanel/certs")
}

fn sha256_hex(data: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data.as_bytes());
    hex::encode(h.finalize())
}

fn site_conf_path(spec_name: &str, managed_dir: &str) -> PathBuf {
    let safe = spec_name.replace(
        |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
        "_",
    );
    Path::new(managed_dir).join(format!("rspanel-{safe}.conf"))
}

pub fn status(name: &str, managed_dir: &str) -> SiteStatusInfo {
    let path = site_conf_path(name, managed_dir);
    match fs::read_to_string(&path) {
        Ok(text) => SiteStatusInfo {
            name: name.to_string(),
            exists: true,
            config_hash: Some(sha256_hex(&text)),
        },
        Err(_) => SiteStatusInfo {
            name: name.to_string(),
            exists: false,
            config_hash: None,
        },
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn prune_backups(dir: &Path, keep: usize) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().filter(|e| e.path().is_dir()).collect();
    entries.sort_by_key(|e| e.file_name());
    if entries.len() > keep {
        for e in entries.iter().take(entries.len() - keep) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

fn restore_target(target: &Path, old: &Option<Vec<u8>>) {
    match old {
        Some(bytes) => {
            let _ = fs::write(target, bytes);
        }
        None => {
            let _ = fs::remove_file(target);
        }
    }
}

fn reload_server(info: &ServerInfo) -> std::result::Result<(), String> {
    let out = Command::new("systemctl")
        .args(["reload", &info.kind])
        .output();
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let bin = info.binary.as_deref().unwrap_or(&info.kind);
            let out = Command::new(bin).args(["-s", "reload"]).output();
            match out {
                Ok(o) if o.status.success() => Ok(()),
                Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(e) => Err(e.to_string()),
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

fn apply_internal(
    spec: &SiteSpec,
    managed_dir: &str,
    validate_with_binary: bool,
    backup_root: Option<&Path>,
    cert_dir: &str,
    acme_root: &str,
    version: i64,
) -> Result<ApplyResult> {
    validate(spec)?;
    if managed_dir.is_empty() {
        return Err(SitesError::DependencyMissing(
            "managed_include_dir not configured".into(),
        ));
    }
    let servers = detect_servers(Some(managed_dir));
    let installed = servers.iter().find(|s| s.installed);
    if validate_with_binary && installed.is_none() {
        return Err(SitesError::DependencyMissing(
            "no supported web server (nginx/openresty) installed".into(),
        ));
    }
    let rendered = render_with_paths(spec, cert_dir, acme_root)?;
    let dir = PathBuf::from(managed_dir);
    fs::create_dir_all(&dir)?;
    let target = site_conf_path(&spec.name, managed_dir);
    let old = fs::read(&target).ok();
    let mut backup_path = None;
    if let (Some(root), Some(old_bytes)) = (backup_root, &old) {
        let safe = spec.name.replace(
            |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
            "_",
        );
        let site_backup_dir = root.join(&safe);
        fs::create_dir_all(&site_backup_dir)?;
        let _ = fs::set_permissions(&site_backup_dir, fs::Permissions::from_mode(0o700));
        let dest = site_backup_dir.join(format!("{}-v{}", now_ms(), version));
        fs::create_dir_all(&dest)?;
        let file = dest.join(format!("rspanel-{safe}.conf"));
        fs::write(&file, old_bytes)?;
        backup_path = Some(file.to_string_lossy().into_owned());
        prune_backups(&site_backup_dir, 10);
    }
    let tmp = dir.join(format!(".tmp-{}-{}", spec.name, uuid::Uuid::now_v7()));
    fs::write(&tmp, rendered.as_bytes())?;
    fs::rename(&tmp, &target)?;
    let config_hash = sha256_hex(&rendered);
    if validate_with_binary && let Some(info) = installed {
        if let Some(bin) = &info.binary {
            let out = Command::new(bin).arg("-t").output()?;
            if !out.status.success() {
                let msg = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                restore_target(&target, &old);
                return Err(SitesError::ConfigTest(msg.trim().to_string()));
            }
        }
        if let Err(e) = reload_server(info) {
            restore_target(&target, &old);
            let _ = reload_server(info);
            return Err(SitesError::ApplyFailedRolledBack(format!(
                "reload failed: {e}"
            )));
        }
    }
    Ok(ApplyResult {
        config_path: target.to_string_lossy().into_owned(),
        config_hash,
        rendered,
        backup_path,
    })
}

pub fn apply(
    spec: &SiteSpec,
    managed_dir: &str,
    validate_with_binary: bool,
) -> Result<ApplyResult> {
    apply_internal(
        spec,
        managed_dir,
        validate_with_binary,
        None,
        "/etc/rspanel/certs",
        DEFAULT_ACME_ROOT,
        0,
    )
}

pub fn apply_versioned(
    spec: &SiteSpec,
    managed_dir: &str,
    validate_with_binary: bool,
    backup_root: Option<&Path>,
    cert_dir: &str,
    version: i64,
) -> Result<ApplyResult> {
    apply_versioned_paths(
        spec,
        managed_dir,
        validate_with_binary,
        backup_root,
        cert_dir,
        DEFAULT_ACME_ROOT,
        version,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn apply_versioned_paths(
    spec: &SiteSpec,
    managed_dir: &str,
    validate_with_binary: bool,
    backup_root: Option<&Path>,
    cert_dir: &str,
    acme_root: &str,
    version: i64,
) -> Result<ApplyResult> {
    apply_internal(
        spec,
        managed_dir,
        validate_with_binary,
        backup_root,
        cert_dir,
        acme_root,
        version,
    )
}

pub fn remove_site(name: &str, managed_dir: &str) -> Result<()> {
    if !valid_token(name, "-_.") {
        return Err(SitesError::Validation("invalid site name".into()));
    }
    let target = site_conf_path(name, managed_dir);
    if target.exists() {
        fs::remove_file(&target)?;
    }
    Ok(())
}

fn run_openssl(args: &[&str]) -> Result<String> {
    let out = Command::new("openssl").args(args).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SitesError::DependencyMissing(
                "openssl binary is required for certificate operations".into(),
            )
        } else {
            SitesError::Io(e)
        }
    })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(SitesError::Validation(if msg.is_empty() {
            "openssl command failed".into()
        } else {
            msg
        }))
    }
}

fn parse_openssl_date(raw: &str) -> Option<i64> {
    let s = raw.trim().trim_end_matches(" GMT").trim();
    NaiveDateTime::parse_from_str(s, "%b %e %H:%M:%S %Y")
        .ok()
        .map(|dt| dt.and_utc().timestamp_millis())
}

fn extract_cn(subject: &str) -> Option<String> {
    for part in subject.split(',') {
        let p = part.trim();
        if let Some(cn) = p.strip_prefix("CN=") {
            let cn = cn.trim().trim_matches('"').to_ascii_lowercase();
            if valid_domain(&cn) {
                return Some(cn);
            }
        }
    }
    None
}

fn parse_san(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let Some((_, rest)) = part.split_once("DNS:") else {
            continue;
        };
        let Some(token) = rest.split_whitespace().next() else {
            continue;
        };
        let dns = token.trim().to_ascii_lowercase();
        if valid_domain(&dns) && !out.contains(&dns) {
            out.push(dns);
        }
    }
    out
}

pub fn parse_certificate(cert_pem: &str, key_pem: &str) -> Result<CertificateInfo> {
    if cert_pem.len() > 256 * 1024 || key_pem.len() > 256 * 1024 {
        return Err(SitesError::Validation(
            "certificate/key exceeds 256 KiB limit".into(),
        ));
    }
    if !cert_pem.contains("-----BEGIN CERTIFICATE-----") {
        return Err(SitesError::Validation(
            "cert_pem must contain PEM certificate".into(),
        ));
    }
    if !(key_pem.contains("-----BEGIN PRIVATE KEY-----")
        || key_pem.contains("-----BEGIN RSA PRIVATE KEY-----")
        || key_pem.contains("-----BEGIN EC PRIVATE KEY-----"))
    {
        return Err(SitesError::Validation(
            "key_pem must contain an unencrypted PEM private key".into(),
        ));
    }
    let dir = std::env::temp_dir().join(format!("rspanel-cert-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&dir)?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    fs::write(&cert_path, cert_pem)?;
    fs::write(&key_path, key_pem)?;
    let _ = fs::set_permissions(&cert_path, fs::Permissions::from_mode(0o600));
    let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
    let c = cert_path.to_string_lossy().to_string();
    let k = key_path.to_string_lossy().to_string();
    let result = (|| -> Result<CertificateInfo> {
        let fp_raw = run_openssl(&["x509", "-in", &c, "-noout", "-fingerprint", "-sha256"])?;
        let fingerprint = fp_raw
            .trim()
            .split_once('=')
            .map(|(_, v)| v.replace(':', "").to_ascii_lowercase())
            .ok_or_else(|| SitesError::Validation("cannot parse certificate fingerprint".into()))?;
        let meta = run_openssl(&[
            "x509",
            "-in",
            &c,
            "-noout",
            "-issuer",
            "-subject",
            "-startdate",
            "-enddate",
            "-nameopt",
            "RFC2253",
        ])?;
        let mut issuer: Option<String> = None;
        let mut subject = String::new();
        let mut not_before = None;
        let mut not_after = None;
        for line in meta.lines() {
            if let Some(v) = line.strip_prefix("issuer=") {
                let v = v.trim();
                issuer = (!v.is_empty()).then(|| v.chars().take(255).collect());
            } else if let Some(v) = line.strip_prefix("subject=") {
                subject = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("notBefore=") {
                not_before = parse_openssl_date(v);
            } else if let Some(v) = line.strip_prefix("notAfter=") {
                not_after = parse_openssl_date(v);
            }
        }
        let cert_pub = run_openssl(&["x509", "-in", &c, "-pubkey", "-noout"])?;
        let key_pub = run_openssl(&["pkey", "-in", &k, "-pubout"])?;
        if cert_pub.trim() != key_pub.trim() {
            return Err(SitesError::Validation(
                "private key does not match certificate".into(),
            ));
        }
        let mut domains =
            match run_openssl(&["x509", "-in", &c, "-noout", "-ext", "subjectAltName"]) {
                Ok(san) => parse_san(&san),
                Err(_) => Vec::new(),
            };
        if domains.is_empty()
            && let Some(cn) = extract_cn(&subject)
        {
            domains.push(cn);
        }
        if domains.is_empty() {
            return Err(SitesError::Validation(
                "certificate has no DNS SAN or CN domain".into(),
            ));
        }
        Ok(CertificateInfo {
            domains,
            issuer,
            not_before,
            not_after,
            fingerprint,
            has_private_key: true,
        })
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

pub fn upload_certificate(
    cert_dir: &str,
    cert_id: &str,
    cert_pem: &str,
    key_pem: &str,
) -> Result<CertificateInfo> {
    if !valid_certificate_id(cert_id) {
        return Err(SitesError::Validation("invalid certificate id".into()));
    }
    let info = parse_certificate(cert_pem, key_pem)?;
    let root = Path::new(cert_dir);
    let dir = root.join(cert_id);
    fs::create_dir_all(&dir)?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let write_atomic = |name: &str, data: &str, mode: u32| -> Result<()> {
        let tmp = dir.join(format!(".{name}.tmp-{}", uuid::Uuid::now_v7()));
        fs::write(&tmp, data)?;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
        fs::rename(&tmp, dir.join(name))?;
        Ok(())
    };
    if let Err(e) = write_atomic("fullchain.pem", cert_pem, 0o644)
        .and_then(|_| write_atomic("privkey.pem", key_pem, 0o600))
    {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(info)
}

pub fn delete_certificate(cert_dir: &str, cert_id: &str) -> Result<()> {
    if !valid_certificate_id(cert_id) {
        return Err(SitesError::Validation("invalid certificate id".into()));
    }
    let dir = Path::new(cert_dir).join(cert_id);
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

pub fn domain_covered(cert_domain: &str, host: &str) -> bool {
    let c = cert_domain.trim().to_ascii_lowercase();
    let h = host.trim().to_ascii_lowercase();
    if c == h {
        return true;
    }
    if h.starts_with("*.") {
        return false;
    }
    if let Some(suffix) = c.strip_prefix("*.")
        && let Some(prefix) = h.strip_suffix(suffix)
        && let Some(label) = prefix.strip_suffix('.')
        && !label.is_empty()
        && !label.contains('.')
    {
        return true;
    }
    false
}

pub fn certificate_covers_domains(cert_domains: &[String], site_domains: &[String]) -> bool {
    site_domains
        .iter()
        .all(|site| cert_domains.iter().any(|cert| domain_covered(cert, site)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec(kind: &str) -> SiteSpec {
        SiteSpec {
            name: "demo".into(),
            kind: kind.into(),
            domains: vec!["example.com".into()],
            listen_port: 80,
            root_path: Some("/var/www/demo".into()),
            upstream: Some("http://127.0.0.1:9000".into()),
            ssl_enabled: false,
            certificate_id: None,
            options: SiteOptions::default(),
        }
    }
    #[test]
    fn renders_static_and_proxy() {
        let s = render(&spec("static")).unwrap();
        assert!(s.contains("server_name example.com;"));
        assert!(s.contains("root /var/www/demo;"));
        let p = render(&spec("proxy")).unwrap();
        assert!(p.contains("proxy_pass http://127.0.0.1:9000;"));
        let alias = render(&spec("reverse_proxy")).unwrap();
        assert!(alias.contains("proxy_pass http://127.0.0.1:9000;"));
    }
    #[test]
    fn rejects_injection() {
        let mut bad = spec("proxy");
        bad.domains = vec!["example.com;\ninclude /etc/passwd".into()];
        assert!(render(&bad).is_err());
        let mut bad2 = spec("proxy");
        bad2.upstream = Some("http://127.0.0.1:9000; evil".into());
        assert!(render(&bad2).is_err());
    }
    #[test]
    fn renders_ssl_options_and_url_redirect() {
        let mut s = spec("proxy");
        s.ssl_enabled = true;
        s.certificate_id = Some("cert-1".into());
        s.options.client_max_body_size = Some("64m".into());
        s.options.proxy_read_timeout = Some(30);
        s.options.gzip = Some(true);
        s.options.hsts = Some(true);
        let out = render_with_cert_dir(&s, "/data/certs").unwrap();
        assert!(out.contains("listen 80;"));
        assert!(out.contains("return 301 https://$host$request_uri;"));
        assert!(out.contains("listen 443 ssl;"));
        assert!(out.contains("ssl_certificate /data/certs/cert-1/fullchain.pem;"));
        assert!(out.contains("ssl_certificate_key /data/certs/cert-1/privkey.pem;"));
        assert!(out.contains("client_max_body_size 64m;"));
        assert!(out.contains("proxy_read_timeout 30s;"));
        assert!(out.contains("Strict-Transport-Security"));
        assert!(render(&s).unwrap().contains("client_max_body_size 64m;"));
        s.ssl_enabled = false;
        assert!(render(&s).is_err());
        let mut bad = spec("static");
        bad.options.client_max_body_size = Some("10m; evil".into());
        assert!(render(&bad).is_err());
        bad.options.client_max_body_size = Some("10m".into());
        bad.options.spa_fallback = Some(true);
        assert!(render(&bad).unwrap().contains("/index.html"));
    }
    #[test]
    fn applies_to_temp_dir_and_versions_backups() {
        let dir = std::env::temp_dir().join(format!("rspanel-sites-test-{}", uuid::Uuid::now_v7()));
        let backups = dir.join("backups");
        fs::create_dir_all(&dir).unwrap();
        let managed = dir.join("conf.d");
        let res = apply(&spec("static"), &managed.to_string_lossy(), false);
        let _ = res;
        // First apply with no prior file, then second apply creates a backup of v1.
        fs::create_dir_all(&managed).unwrap();
        let r1 = apply_versioned(
            &spec("static"),
            &managed.to_string_lossy(),
            false,
            Some(&backups),
            "/etc/rspanel/certs",
            1,
        )
        .unwrap();
        assert!(Path::new(&r1.config_path).exists());
        let mut s2 = spec("static");
        s2.options.gzip = Some(true);
        let r2 = apply_versioned(
            &s2,
            &managed.to_string_lossy(),
            false,
            Some(&backups),
            "/etc/rspanel/certs",
            2,
        )
        .unwrap();
        assert!(r2.backup_path.is_some());
        assert!(Path::new(r2.backup_path.as_ref().unwrap()).exists());
        let st = status("demo", &managed.to_string_lossy());
        assert!(st.exists);
        assert_eq!(st.config_hash.as_deref(), Some(r2.config_hash.as_str()));
        assert_ne!(r1.config_hash, r2.config_hash);
        remove_site("demo", &managed.to_string_lossy()).unwrap();
        assert!(!status("demo", &managed.to_string_lossy()).exists);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_uploads_and_matches_certificates() {
        let dir = std::env::temp_dir().join(format!("rspanel-cert-test-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        let key = dir.join("key.pem");
        let cert = dir.join("cert.pem");
        let out = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                key.to_string_lossy().as_ref(),
                "-out",
                cert.to_string_lossy().as_ref(),
                "-days",
                "30",
                "-subj",
                "/CN=example.com",
                "-addext",
                "subjectAltName=DNS:example.com,DNS:*.example.com",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let cert_pem = fs::read_to_string(&cert).unwrap();
        let key_pem = fs::read_to_string(&key).unwrap();
        let info = parse_certificate(&cert_pem, &key_pem).unwrap();
        assert_eq!(info.domains, vec!["example.com", "*.example.com"]);
        assert!(info.issuer.unwrap().contains("example.com"));
        assert!(info.not_after.unwrap() > now_ms());
        assert!(info.fingerprint.len() == 64);
        assert!(info.has_private_key);

        let cert_dir = dir.join("certs");
        // Wrong key is rejected.
        let out2 = Command::new("openssl")
            .args(["genpkey", "-algorithm", "ed25519", "-out"])
            .arg(dir.join("other.key"))
            .output()
            .unwrap();
        assert!(out2.status.success());
        let other_key = fs::read_to_string(dir.join("other.key")).unwrap();
        assert!(parse_certificate(&cert_pem, &other_key).is_err());
        assert!(parse_certificate("not a cert", &key_pem).is_err());

        let up =
            upload_certificate(&cert_dir.to_string_lossy(), "cert-1", &cert_pem, &key_pem).unwrap();
        assert_eq!(up.domains.len(), 2);
        let priv_path = cert_dir.join("cert-1/privkey.pem");
        let mode = fs::metadata(&priv_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(cert_dir.join("cert-1/fullchain.pem").exists());
        delete_certificate(&cert_dir.to_string_lossy(), "cert-1").unwrap();
        assert!(!cert_dir.join("cert-1").exists());
        assert!(
            upload_certificate(&cert_dir.to_string_lossy(), "../evil", &cert_pem, &key_pem)
                .is_err()
        );

        assert!(domain_covered("example.com", "example.com"));
        assert!(domain_covered("*.example.com", "app.example.com"));
        assert!(!domain_covered("*.example.com", "a.b.example.com"));
        assert!(domain_covered("*.example.com", "*.example.com"));
        assert!(certificate_covers_domains(
            &["example.com".into(), "*.example.com".into()],
            &["example.com".into(), "api.example.com".into()]
        ));
        assert!(!certificate_covers_domains(
            &["example.com".into()],
            &["other.com".into()]
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
