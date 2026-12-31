//! Controlled host toolbox: timezone, journald vacuum, update check and system summary.
use crate::{HostError, Result};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub use rspanel_proto::system_contract::valid_timezone_syntax;

pub fn valid_timezone(tz: &str) -> bool {
    valid_timezone_syntax(tz) && Path::new("/usr/share/zoneinfo").join(tz).is_file()
}

pub fn get_timezone() -> String {
    if let Ok(out) = Command::new("timedatectl")
        .args(["show", "--property=Timezone", "--value"])
        .output()
        && out.status.success()
    {
        let tz = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !tz.is_empty() && valid_timezone_syntax(&tz) {
            return tz;
        }
    }
    if let Ok(tz) = fs::read_to_string("/etc/timezone") {
        let tz = tz.trim().to_string();
        if valid_timezone_syntax(&tz) {
            return tz;
        }
    }
    if let Ok(link) = fs::read_link("/etc/localtime") {
        let s = link.to_string_lossy();
        if let Some((_, tz)) = s.split_once("zoneinfo/")
            && valid_timezone_syntax(tz)
        {
            return tz.to_string();
        }
    }
    "UTC".into()
}

pub fn set_timezone(tz: &str) -> Result<Value> {
    if !valid_timezone(tz) {
        return Err(HostError::Invalid(
            "timezone must be a valid IANA zone under /usr/share/zoneinfo".into(),
        ));
    }
    let zone = Path::new("/usr/share/zoneinfo").join(tz);
    let timedatectl_ok = Path::new("/run/systemd/system").is_dir()
        && Command::new("timedatectl")
            .args(["set-timezone", tz])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    if !timedatectl_ok {
        if Path::new("/etc/localtime").exists()
            || Path::new("/etc/localtime").symlink_metadata().is_ok()
        {
            fs::remove_file("/etc/localtime")?;
        }
        std::os::unix::fs::symlink(&zone, "/etc/localtime")?;
        fs::write("/etc/timezone", format!("{tz}\n"))?;
    }
    Ok(json!({
        "timezone": tz,
        "timezone_now": get_timezone(),
        "ok": true
    }))
}

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}

pub fn toolbox_info() -> Result<Value> {
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_else(|_| "unknown".into())
        .trim()
        .to_string();
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .unwrap_or_else(|_| "unknown".into())
        .trim()
        .to_string();
    let os = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| {
                l.trim_start_matches("PRETTY_NAME=")
                    .trim_matches('"')
                    .to_string()
            })
        })
        .unwrap_or_else(|| "Linux".into());
    let uptime_secs = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| {
            s.split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
        })
        .unwrap_or(0.0) as u64;
    let reboot_required = Path::new("/var/run/reboot-required").exists()
        || Path::new("/run/reboot-required").exists()
        || Path::new("/var/run/reboot-required.pkgs").exists();
    let journal_disk_usage = match Command::new("journalctl").arg("--disk-usage").output() {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if text.is_empty() { None } else { Some(text) }
        }
        _ => None,
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Ok(json!({
        "hostname": hostname,
        "os": os,
        "kernel": kernel,
        "uptime_secs": uptime_secs,
        "timezone": get_timezone(),
        "reboot_required": reboot_required,
        "journal_disk_usage": journal_disk_usage,
        "journalctl_available": command_exists("journalctl"),
        "docker_cli_available": command_exists("docker"),
        "checked_at_ms": now
    }))
}

pub fn journal_vacuum(days: u32) -> Result<Value> {
    if !rspanel_proto::system_contract::valid_journal_days(days) {
        return Err(HostError::Invalid("days must be 1..=365".into()));
    }
    if !command_exists("journalctl") {
        return Err(HostError::Command("journalctl is not installed".into()));
    }
    let arg = format!("--vacuum-time={days}d");
    let out = Command::new("journalctl").arg(&arg).output()?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(HostError::Command(if msg.is_empty() {
            "journalctl vacuum failed".into()
        } else {
            msg
        }));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(json!({
        "days": days,
        "output": text.chars().take(2000).collect::<String>(),
        "ok": true
    }))
}

fn parse_apt_updates(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Listing"))
        .filter(|l| l.contains("/") && l.contains("upgradable from:"))
        .map(|l| l.split_whitespace().next().unwrap_or(l).to_string())
        .collect()
}

fn parse_dnf_updates(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter(|l| {
            let lower = l.to_ascii_lowercase();
            !lower.starts_with("last metadata")
                && !lower.starts_with("obsoleting")
                && !lower.starts_with("security:")
                && !lower.starts_with("updates information")
                && !lower.starts_with("metadata cache")
        })
        .filter(|l| l.split_whitespace().count() >= 2)
        .map(|l| l.split_whitespace().next().unwrap_or(l).to_string())
        .collect()
}

fn parse_pacman_updates(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}

pub fn updates_check() -> Result<Value> {
    let manager = if command_exists("apt-get") {
        "apt"
    } else if command_exists("dnf") {
        "dnf"
    } else if command_exists("pacman") {
        "pacman"
    } else {
        return Ok(json!({
            "manager": "unknown",
            "available": false,
            "count": 0,
            "packages": [],
            "message": "no supported package manager found (apt/dnf/pacman)"
        }));
    };
    let packages = match manager {
        "apt" => {
            let out = Command::new("apt")
                .args(["list", "--upgradable"])
                .env("LC_ALL", "C")
                .output()?;
            if !out.status.success() {
                let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(HostError::Command(if msg.is_empty() {
                    "apt list --upgradable failed".into()
                } else {
                    msg
                }));
            }
            parse_apt_updates(&String::from_utf8_lossy(&out.stdout))
        }
        "dnf" => {
            let out = Command::new("dnf")
                .args(["-q", "check-update"])
                .env("LC_ALL", "C")
                .output()?;
            let code = out.status.code().unwrap_or(-1);
            if out.status.success() || code == 100 {
                parse_dnf_updates(&String::from_utf8_lossy(&out.stdout))
            } else {
                let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(HostError::Command(if msg.is_empty() {
                    "dnf check-update failed".into()
                } else {
                    msg
                }));
            }
        }
        _ => {
            let out = Command::new("pacman")
                .args(["-Qu"])
                .env("LC_ALL", "C")
                .output()?;
            if out.status.success() || out.status.code() == Some(1) {
                parse_pacman_updates(&String::from_utf8_lossy(&out.stdout))
            } else {
                let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(HostError::Command(if msg.is_empty() {
                    "pacman -Qu failed".into()
                } else {
                    msg
                }));
            }
        }
    };
    let count = packages.len();
    let truncated: Vec<String> = packages.into_iter().take(100).collect();
    Ok(json!({
        "manager": manager,
        "available": true,
        "count": count,
        "packages": truncated,
        "truncated": count > 100
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_timezone_syntax_and_paths() {
        assert!(valid_timezone_syntax("UTC"));
        assert!(valid_timezone_syntax("Europe/Berlin"));
        assert!(valid_timezone_syntax("America/Argentina/Buenos_Aires"));
        assert!(!valid_timezone_syntax(""));
        assert!(!valid_timezone_syntax("../etc/passwd"));
        assert!(!valid_timezone_syntax("/UTC"));
        assert!(!valid_timezone_syntax("Europe/"));
        assert!(!valid_timezone_syntax("Europe//Berlin"));
        assert!(!valid_timezone_syntax("Europe/Ber lin"));
        assert!(!valid_timezone("../etc/passwd"));
    }

    #[test]
    fn parses_package_manager_update_outputs() {
        let apt = "Listing...\ncurl/noble-updates 8.5.0-2 arm64 [upgradable from: 8.4.0-1]\nopenssl/noble 3.0-1 amd64 [upgradable from: 3.0-0]\n";
        assert_eq!(
            parse_apt_updates(apt),
            vec!["curl/noble-updates", "openssl/noble"]
        );
        let dnf = "Last metadata expiration check: 0:00:01 ago\ncurl.x86_64 8.5-1 updates\nopenssl.x86_64 3.0-1 updates\n";
        assert_eq!(
            parse_dnf_updates(dnf),
            vec!["curl.x86_64", "openssl.x86_64"]
        );
        let pacman = "curl 8.5-1 -> 8.5-2\nopenssl 3.0-1 -> 3.0-2\n";
        assert_eq!(parse_pacman_updates(pacman), vec!["curl", "openssl"]);
    }

    #[test]
    fn rejects_invalid_vacuum_days() {
        assert!(journal_vacuum(0).is_err());
        assert!(journal_vacuum(366).is_err());
    }
}
