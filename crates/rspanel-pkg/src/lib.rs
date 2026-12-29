//! Linux package manager adapter (apt/dnf/pacman).
use serde::{Deserialize, Serialize};
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PkgError {
    #[error("unsupported package manager")]
    Unsupported,
    #[error("invalid package name: {0}")]
    InvalidName(String),
    #[error("command failed: {0}")]
    Command(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, PkgError>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PackageManager {
    Apt,
    Dnf,
    Pacman,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageInfo {
    pub manager: String,
    pub os_id: String,
    pub os_pretty_name: String,
    pub available: bool,
}

pub fn detect() -> PackageInfo {
    let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let field = |name: &str| {
        os_release
            .lines()
            .find(|l| l.starts_with(&format!("{name}=")))
            .map(|l| {
                l.split_once('=')
                    .map(|(_, v)| v.trim().trim_matches('"').to_string())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    };
    let manager = if command_exists("apt-get") {
        "apt"
    } else if command_exists("dnf") {
        "dnf"
    } else if command_exists("pacman") {
        "pacman"
    } else {
        "unknown"
    };
    PackageInfo {
        manager: manager.into(),
        os_id: field("ID"),
        os_pretty_name: field("PRETTY_NAME"),
        available: manager != "unknown",
    }
}

pub fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}

pub fn validate_package_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 256
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | ':'))
        || name.starts_with('-')
    {
        return Err(PkgError::InvalidName(name.to_string()));
    }
    Ok(())
}

fn run(args: &[&str]) -> Result<String> {
    let out = Command::new("env")
        .args(["DEBIAN_FRONTEND=noninteractive"])
        .args(args)
        .output()?;
    if out.status.success() {
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(PkgError::Command(if msg.is_empty() {
            format!("{} exited with {}", args.join(" "), out.status)
        } else {
            msg
        }))
    }
}

pub fn install(packages: &[String]) -> Result<String> {
    if packages.is_empty() {
        return Err(PkgError::InvalidName("no packages".into()));
    }
    for p in packages {
        validate_package_name(p)?;
    }
    let info = detect();
    match info.manager.as_str() {
        "apt" => {
            let mut a = vec!["apt-get", "install", "-y", "--no-install-recommends"];
            a.extend(packages.iter().map(String::as_str));
            run(&a)
        }
        "dnf" => {
            let mut a = vec!["dnf", "install", "-y"];
            a.extend(packages.iter().map(String::as_str));
            run(&a)
        }
        "pacman" => {
            let mut a = vec!["pacman", "-S", "--noconfirm", "--needed"];
            a.extend(packages.iter().map(String::as_str));
            run(&a)
        }
        _ => Err(PkgError::Unsupported),
    }
}

pub fn remove(packages: &[String]) -> Result<String> {
    if packages.is_empty() {
        return Err(PkgError::InvalidName("no packages".into()));
    }
    for p in packages {
        validate_package_name(p)?;
    }
    match detect().manager.as_str() {
        "apt" => {
            let mut a = vec!["apt-get", "remove", "-y"];
            a.extend(packages.iter().map(String::as_str));
            run(&a)
        }
        "dnf" => {
            let mut a = vec!["dnf", "remove", "-y"];
            a.extend(packages.iter().map(String::as_str));
            run(&a)
        }
        "pacman" => {
            let mut a = vec!["pacman", "-R", "--noconfirm"];
            a.extend(packages.iter().map(String::as_str));
            run(&a)
        }
        _ => Err(PkgError::Unsupported),
    }
}

pub fn list_installed() -> Result<String> {
    match detect().manager.as_str() {
        "apt" => run(&["dpkg-query", "-W", "-f=${Package}\\t${Version}\\n"]),
        "dnf" => run(&["rpm", "-qa", "--qf", "%{NAME}\\t%{VERSION}-%{RELEASE}\\n"]),
        "pacman" => run(&["pacman", "-Q"]),
        _ => Err(PkgError::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_package_names() {
        assert!(validate_package_name("nginx").is_ok());
        assert!(validate_package_name("libssl3:arm64").is_ok());
        assert!(validate_package_name("--option").is_err());
        assert!(validate_package_name("a;rm -rf /").is_err());
    }
    #[test]
    fn detects_manager() {
        let info = detect();
        assert!(!info.os_id.is_empty());
    }
}
