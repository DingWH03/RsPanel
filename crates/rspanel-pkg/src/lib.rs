//! Linux package manager adapter (apt/dnf/pacman) and whitelisted component provisioning.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PkgError {
    #[error("unsupported package manager")]
    Unsupported,
    #[error("unknown component: {0}")]
    UnknownComponent(String),
    #[error("component not available for this platform: {0}")]
    NotAvailable(String),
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub service: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentInstallResult {
    pub component: String,
    pub name: String,
    pub package_manager: String,
    pub packages: Vec<String>,
    pub already_installed: bool,
    pub installed: bool,
    pub service_enabled: bool,
    pub healthy: bool,
    pub config_applied: bool,
    pub message: String,
}

pub const COMPONENTS: &[&str] = &["nginx", "docker", "fail2ban"];

pub fn valid_component(component: &str) -> bool {
    COMPONENTS.contains(&component)
}

pub fn detect() -> PackageInfo {
    let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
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

/// Whitelisted distro package mapping for supported components.
pub fn component_packages(component: &str, info: &PackageInfo) -> Result<Vec<String>> {
    if !valid_component(component) {
        return Err(PkgError::UnknownComponent(component.to_string()));
    }
    let names: &[&str] = match (component, info.manager.as_str()) {
        ("nginx", "apt" | "dnf" | "pacman") => &["nginx"],
        ("fail2ban", "apt" | "dnf" | "pacman") => &["fail2ban"],
        ("docker", "apt") => &["docker.io"],
        ("docker", "pacman") => &["docker"],
        ("docker", "dnf") => {
            if matches!(
                info.os_id.as_str(),
                "fedora" | "centos" | "rhel" | "rocky" | "almalinux"
            ) {
                &["moby-engine"]
            } else {
                &["docker"]
            }
        }
        (_, "unknown") => return Err(PkgError::Unsupported),
        (_, _) => return Err(PkgError::Unsupported),
    };
    Ok(names.iter().map(|s| s.to_string()).collect())
}

fn service_active(unit: &str) -> bool {
    if !command_exists("systemctl") || !Path::new("/run/systemd/system").exists() {
        return false;
    }
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn ensure_service(unit: &str) -> Result<bool> {
    if !command_exists("systemctl") || !Path::new("/run/systemd/system").exists() {
        return Ok(false);
    }
    run(&["systemctl", "enable", "--now", unit])?;
    Ok(true)
}

fn command_output(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
}

fn nginx_binary() -> Option<&'static str> {
    if command_exists("openresty") {
        Some("openresty")
    } else if command_exists("nginx") {
        Some("nginx")
    } else {
        None
    }
}

fn docker_reachable() -> bool {
    Command::new("docker")
        .arg("info")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn docker_healthy() -> bool {
    for _ in 0..30 {
        if docker_reachable() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

pub fn component_status(component: &str) -> Result<ComponentStatus> {
    if !valid_component(component) {
        return Err(PkgError::UnknownComponent(component.to_string()));
    }
    match component {
        "nginx" => {
            let bin = nginx_binary();
            let installed = bin.is_some();
            let service = if command_exists("openresty") {
                "openresty"
            } else {
                "nginx"
            };
            let running = installed && service_active(service);
            Ok(ComponentStatus {
                id: "nginx".into(),
                name: "Nginx / OpenResty".into(),
                installed,
                running,
                version: bin.and_then(|b| command_output(b, &["-v"])),
                service: Some(service.into()),
                message: if installed {
                    if running {
                        None
                    } else {
                        Some("web server is installed but not running".into())
                    }
                } else {
                    Some("no supported web server (nginx/openresty) installed".into())
                },
            })
        }
        "docker" => {
            let installed = command_exists("docker");
            let version = installed
                .then(|| command_output("docker", &["--version"]))
                .flatten();
            let running = installed && docker_reachable();
            Ok(ComponentStatus {
                id: "docker".into(),
                name: "Docker".into(),
                installed,
                running,
                version,
                service: Some("docker".into()),
                message: if !installed {
                    Some("docker CLI is not installed".into())
                } else if !running {
                    Some("docker daemon is not reachable".into())
                } else {
                    None
                },
            })
        }
        "fail2ban" => {
            let installed = command_exists("fail2ban-client");
            let version = installed
                .then(|| command_output("fail2ban-client", &["--version"]))
                .flatten();
            let running = installed && service_active("fail2ban");
            Ok(ComponentStatus {
                id: "fail2ban".into(),
                name: "fail2ban".into(),
                installed,
                running,
                version,
                service: Some("fail2ban".into()),
                message: if !installed {
                    Some("fail2ban-client is not installed".into())
                } else if !running {
                    Some("fail2ban service is not active".into())
                } else {
                    None
                },
            })
        }
        _ => unreachable!(),
    }
}

const DEFAULT_DOCKER_DAEMON_JSON: &str = "{\n  \"log-driver\": \"json-file\",\n  \"log-opts\": {\n    \"max-size\": \"10m\",\n    \"max-file\": \"3\"\n  }\n}\n";

fn ensure_docker_default_config() -> Result<bool> {
    let dir = Path::new("/etc/docker");
    let path = dir.join("daemon.json");
    if path.exists() {
        return Ok(false);
    }
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".daemon.json.tmp-{}", uuid::Uuid::now_v7()));
    fs::write(&tmp, DEFAULT_DOCKER_DAEMON_JSON)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644));
    }
    fs::rename(&tmp, &path)?;
    Ok(true)
}

/// Install a whitelisted component using the distro package manager, enable its
/// systemd unit, and apply safe baseline configuration.
pub fn ensure_component(component: &str) -> Result<ComponentInstallResult> {
    if !valid_component(component) {
        return Err(PkgError::UnknownComponent(component.to_string()));
    }
    let info = detect();
    if info.manager == "unknown" {
        return Err(PkgError::Unsupported);
    }
    let packages = component_packages(component, &info)?;
    let package_names: Vec<String> = packages.clone();
    let already_installed = match component {
        "nginx" => nginx_binary().is_some(),
        "docker" => command_exists("docker"),
        "fail2ban" => command_exists("fail2ban-client"),
        _ => false,
    };
    if !already_installed {
        install(&package_names)?;
    }
    let mut config_applied = false;
    let service_enabled: bool;
    let healthy: bool;
    let name;
    let message;
    match component {
        "nginx" => {
            name = "Nginx / OpenResty".to_string();
            if !nginx_binary().is_some() {
                return Err(PkgError::NotAvailable(
                    "nginx binary is still missing after installation".into(),
                ));
            }
            let service = if command_exists("openresty") {
                "openresty"
            } else {
                "nginx"
            };
            service_enabled = ensure_service(service)?;
            let bin = nginx_binary().unwrap_or("nginx");
            let out = Command::new(bin).arg("-t").output()?;
            if !out.status.success() {
                return Err(PkgError::Command(format!(
                    "nginx configuration test failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            healthy = true;
            message = if already_installed {
                "nginx was already installed; configuration validated and service started".into()
            } else {
                "nginx installed, configuration validated and service enabled".into()
            };
        }
        "docker" => {
            name = "Docker".to_string();
            if !command_exists("docker") {
                return Err(PkgError::NotAvailable(
                    "docker binary is still missing after installation".into(),
                ));
            }
            if !already_installed {
                config_applied = ensure_docker_default_config()?;
            }
            service_enabled = ensure_service("docker")?;
            healthy = docker_healthy();
            if !healthy {
                return Err(PkgError::Command(
                    "docker installed but daemon is not reachable (check systemctl status docker)"
                        .into(),
                ));
            }
            message = if already_installed {
                "docker was already installed; service verified".into()
            } else if config_applied {
                "docker installed with default log rotation config and service enabled".into()
            } else {
                "docker installed and service enabled; existing daemon.json preserved".into()
            };
        }
        "fail2ban" => {
            name = "fail2ban".to_string();
            if !command_exists("fail2ban-client") {
                return Err(PkgError::NotAvailable(
                    "fail2ban-client is still missing after installation".into(),
                ));
            }
            service_enabled = ensure_service("fail2ban")?;
            let out = Command::new("fail2ban-client").arg("--version").output()?;
            healthy = out.status.success();
            if !healthy {
                return Err(PkgError::Command(
                    "fail2ban installed but fail2ban-client check failed".into(),
                ));
            }
            message = if already_installed {
                "fail2ban was already installed; service verified".into()
            } else {
                "fail2ban installed and service enabled".into()
            };
        }
        _ => unreachable!(),
    }
    Ok(ComponentInstallResult {
        component: component.to_string(),
        name,
        package_manager: info.manager,
        packages,
        already_installed,
        installed: true,
        service_enabled,
        healthy,
        config_applied,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(manager: &str, os_id: &str) -> PackageInfo {
        PackageInfo {
            manager: manager.into(),
            os_id: os_id.into(),
            os_pretty_name: "Test Linux".into(),
            available: manager != "unknown",
        }
    }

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
    #[test]
    fn component_whitelist_and_package_mapping() {
        assert!(valid_component("nginx"));
        assert!(valid_component("docker"));
        assert!(valid_component("fail2ban"));
        assert!(!valid_component("bash"));
        assert_eq!(
            component_packages("nginx", &info("apt", "debian")).unwrap(),
            vec!["nginx"]
        );
        assert_eq!(
            component_packages("docker", &info("apt", "debian")).unwrap(),
            vec!["docker.io"]
        );
        assert_eq!(
            component_packages("fail2ban", &info("apt", "debian")).unwrap(),
            vec!["fail2ban"]
        );
        assert_eq!(
            component_packages("docker", &info("pacman", "arch")).unwrap(),
            vec!["docker"]
        );
        assert_eq!(
            component_packages("docker", &info("dnf", "fedora")).unwrap(),
            vec!["moby-engine"]
        );
        assert_eq!(
            component_packages("docker", &info("dnf", "rhel")).unwrap(),
            vec!["moby-engine"]
        );
        assert!(component_packages("bash", &info("apt", "debian")).is_err());
        assert!(component_packages("docker", &info("unknown", "")).is_err());
    }
}
