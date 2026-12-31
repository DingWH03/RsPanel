//! Shared filesystem/command context with a test-friendly root and binary directory.
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::SecurityError;

#[derive(Debug, Clone)]
pub struct SecurityContext {
    pub root: PathBuf,
    /// When set, external commands are resolved only inside this directory (used by tests).
    pub bin_dir: Option<PathBuf>,
}

impl Default for SecurityContext {
    fn default() -> Self {
        let root = std::env::var("RSPANEL_SECURITY_ROOT")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self {
            root,
            bin_dir: None,
        }
    }
}

impl SecurityContext {
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            bin_dir: None,
        }
    }

    pub fn with_bin_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.bin_dir = Some(dir.into());
        self
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative.trim_start_matches('/'))
    }

    pub fn resolve_bin(&self, name: &str) -> Option<PathBuf> {
        if name.contains('/') {
            let p = PathBuf::from(name);
            return p.is_file().then_some(p);
        }
        if let Some(dir) = &self.bin_dir {
            let p = dir.join(name);
            return p.is_file().then_some(p);
        }
        let paths = std::env::var_os("PATH")?;
        std::env::split_paths(&paths)
            .map(|p| p.join(name))
            .find(|p| p.is_file())
    }

    pub fn command_exists(&self, name: &str) -> bool {
        self.resolve_bin(name).is_some()
    }

    pub fn run(&self, name: &str, args: &[&str]) -> std::io::Result<Output> {
        let bin = self.resolve_bin(name).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("command not found: {name}"),
            )
        })?;
        let mut cmd = Command::new(bin);
        cmd.args(args);
        cmd.output()
    }

    pub fn run_checked(&self, name: &str, args: &[&str]) -> Result<String, SecurityError> {
        let out = self.run(name, args).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                SecurityError::DependencyMissing(format!("required command not found: {name}"))
            } else {
                SecurityError::Io(e)
            }
        })?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() {
            Ok(format!("{stdout}{stderr}").trim().to_string())
        } else {
            let detail = stderr.trim();
            let detail = if detail.is_empty() {
                stdout.trim().to_string()
            } else {
                detail.to_string()
            };
            Err(SecurityError::Command(format!(
                "{} {} failed: {}",
                name,
                args.join(" "),
                if detail.is_empty() {
                    out.status.to_string()
                } else {
                    detail
                }
            )))
        }
    }

    pub fn run_ok(&self, name: &str, args: &[&str]) -> Option<String> {
        let out = self.run(name, args).ok()?;
        if !out.status.success() {
            return None;
        }
        Some(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }

    pub fn backup_dir(&self, kind: &str, id: &str) -> PathBuf {
        self.path(&format!(
            "var/lib/rspanel/agent/security/backups/{kind}/{id}"
        ))
    }

    pub fn pending_ssh_dir(&self) -> PathBuf {
        self.path("var/lib/rspanel/agent/pending")
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

pub fn random_token() -> String {
    use rand::RngCore;
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::now_v7()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all().ok();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub fn is_valid_jail_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}
