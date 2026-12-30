//! Nginx/OpenResty site configuration rendering and safe apply.
use serde::{Deserialize, Serialize};
use std::fs;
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
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, SitesError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    pub kind: String,
    pub installed: bool,
    pub version: Option<String>,
    pub binary: Option<String>,
    pub managed_include_dir: Option<String>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyResult {
    pub config_path: String,
    pub config_hash: String,
    pub rendered: String,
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

pub fn validate(spec: &SiteSpec) -> Result<()> {
    if !valid_token(&spec.name, "-_.") {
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
    match spec.kind.as_str() {
        "static" => {
            let root = spec.root_path.as_deref().unwrap_or("");
            if root.is_empty()
                || !root.starts_with('/')
                || root.chars().any(|c| c.is_control() || c == ';')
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

pub fn render(spec: &SiteSpec) -> Result<String> {
    validate(spec)?;
    let safe_name = spec.name.replace(
        |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
        "_",
    );
    let log_dir = if find_bin("openresty").is_some() {
        "/usr/local/openresty/nginx/logs"
    } else {
        "/var/log/nginx"
    };
    let mut cfg = format!(
        "# managed by rspanel: site {}\nserver {{\n    listen {};\n    server_name {};\n    access_log {}/rspanel-{}-access.log;\n    error_log {}/rspanel-{}-error.log;\n",
        spec.name,
        spec.listen_port,
        spec.domains.join(" "),
        log_dir,
        safe_name,
        log_dir,
        safe_name
    );
    match spec.kind.as_str() {
        "static" => {
            let root = spec.root_path.as_deref().unwrap_or("/var/www/html");
            cfg.push_str(&format!("    root {};\n    index index.html index.htm;\n    location / {{ try_files $uri $uri/ =404; }}\n", root));
        }
        "proxy" | "reverse_proxy" => {
            let up = spec.upstream.as_deref().unwrap_or("http://127.0.0.1:8080");
            if up.starts_with("https://") {
                cfg.push_str("    # upstream uses TLS\n");
            }
            cfg.push_str(&format!("    location / {{\n        proxy_pass {};\n        proxy_http_version 1.1;\n        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n        proxy_set_header X-Forwarded-Proto $scheme;\n    }}\n", up));
        }
        _ => {}
    }
    cfg.push_str("}\n");
    Ok(cfg)
}

fn sha256_hex(data: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data.as_bytes());
    hex::encode(h.finalize())
}

pub fn apply(
    spec: &SiteSpec,
    managed_dir: &str,
    validate_with_binary: bool,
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
    let rendered = render(spec)?;
    let dir = PathBuf::from(managed_dir);
    fs::create_dir_all(&dir)?;
    let target = dir.join(format!(
        "rspanel-{}.conf",
        spec.name.replace(
            |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
            "_"
        )
    ));
    let tmp = dir.join(format!(".tmp-{}-{}", spec.name, uuid::Uuid::now_v7()));
    fs::write(&tmp, rendered.as_bytes())?;
    fs::rename(&tmp, &target)?;
    let config_hash = sha256_hex(&rendered);
    if validate_with_binary
        && let Some(info) = installed
        && let Some(bin) = &info.binary
    {
        let out = Command::new(bin).arg("-t").output()?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let _ = fs::remove_file(&target);
            return Err(SitesError::ConfigTest(msg));
        }
        let _ = Command::new("systemctl")
            .args(["reload", &info.kind])
            .output();
    }
    Ok(ApplyResult {
        config_path: target.to_string_lossy().into_owned(),
        config_hash,
        rendered,
    })
}

pub fn remove_site(name: &str, managed_dir: &str) -> Result<()> {
    if !valid_token(name, "-_.") {
        return Err(SitesError::Validation("invalid site name".into()));
    }
    let target = Path::new(managed_dir).join(format!("rspanel-{name}.conf"));
    if target.exists() {
        fs::remove_file(&target)?;
    }
    Ok(())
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
    fn applies_to_temp_dir() {
        let dir = std::env::temp_dir().join(format!("rspanel-sites-test-{}", uuid::Uuid::now_v7()));
        let res = apply(&spec("static"), &dir.to_string_lossy(), false).unwrap();
        assert!(Path::new(&res.config_path).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
