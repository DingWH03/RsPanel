//! Firewall / SSH / fail2ban / baseline inspection (read-mostly baseline).
use rspanel_proto::{BaselineCheck, SecurityOverview};
use serde_json::{Value, json};
use std::fs;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SecurityError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, SecurityError>;

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}
fn run_ok(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();
    if out.status.success() {
        Some(text)
    } else {
        None
    }
}

pub fn firewall() -> Value {
    if command_exists("ufw") {
        let status = run_ok("ufw", &["status", "verbose"]).unwrap_or_default();
        let active = status.to_ascii_lowercase().contains("status: active");
        let rules: Vec<String> = status
            .lines()
            .filter(|l| l.contains("ALLOW") || l.contains("DENY") || l.contains("REJECT"))
            .map(|l| l.trim().to_string())
            .collect();
        return json!({ "backend": "ufw", "available": true, "active": active, "rules": rules, "summary": status.lines().take(12).collect::<Vec<_>>().join("\n") });
    }
    if command_exists("firewall-cmd") {
        let state = run_ok("firewall-cmd", &["--state"]).unwrap_or_else(|| "unknown".into());
        let rules = run_ok("firewall-cmd", &["--list-all"]).unwrap_or_default();
        return json!({ "backend": "firewalld", "available": true, "active": state.trim() == "running", "rules": rules.lines().map(|s| s.to_string()).collect::<Vec<_>>(), "summary": rules });
    }
    json!({ "backend": null, "available": false, "active": false, "rules": [], "summary": "no supported firewall backend (ufw/firewalld) detected" })
}

pub fn ssh_status() -> Value {
    let managed_path = "/etc/ssh/sshd_config.d/99-rspanel.conf";
    let managed = fs::read_to_string(managed_path).ok();
    let effective = run_ok("sshd", &["-T"]).or_else(|| {
        run_ok(
            "sshd",
            &["-T", "-C", "user=root,host=localhost,addr=127.0.0.1"],
        )
    });
    let mut port = 22u16;
    let mut password_auth = "unknown".to_string();
    let mut root_login = "unknown".to_string();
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
                _ => {}
            }
        }
    }
    json!({ "available": command_exists("sshd") || command_exists("ssh"), "port": port, "password_authentication": password_auth, "permit_root_login": root_login, "managed_fragment": managed, "managed_fragment_path": managed_path, "effective_available": effective.is_some() })
}

pub fn fail2ban_status() -> Value {
    let installed = command_exists("fail2ban-client");
    let active = run_ok("systemctl", &["is-active", "fail2ban"])
        .map(|s| s.trim() == "active")
        .unwrap_or(false);
    let jails = if installed {
        run_ok("fail2ban-client", &["status"]).unwrap_or_default()
    } else {
        String::new()
    };
    json!({ "available": installed, "active": active, "summary": jails })
}

pub fn baseline() -> Vec<BaselineCheck> {
    let fw = firewall();
    let fw_active = fw.get("active").and_then(Value::as_bool).unwrap_or(false);
    let ssh = ssh_status();
    let f2b = fail2ban_status();
    let f2b_active = f2b.get("active").and_then(Value::as_bool).unwrap_or(false);
    let root_login = ssh
        .get("permit_root_login")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let password_auth = ssh
        .get("password_authentication")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    vec![
        BaselineCheck {
            id: "firewall_enabled".into(),
            title: "防火墙已启用".into(),
            status: if fw_active {
                "pass".into()
            } else {
                "warn".into()
            },
            detail: fw
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            remediation: if fw_active {
                None
            } else {
                Some("安装并启用 ufw 或 firewalld，仅放行必要端口".into())
            },
        },
        BaselineCheck {
            id: "ssh_root_login".into(),
            title: "SSH root 登录受限".into(),
            status: if root_login == "no" || root_login == "prohibit-password" {
                "pass".into()
            } else if root_login == "yes" {
                "warn".into()
            } else {
                "unknown".into()
            },
            detail: format!("PermitRootLogin={root_login}"),
            remediation: Some("建议设置 PermitRootLogin prohibit-password 或 no".into()),
        },
        BaselineCheck {
            id: "ssh_password_auth".into(),
            title: "SSH 密码认证".into(),
            status: if password_auth == "no" {
                "pass".into()
            } else if password_auth == "yes" {
                "warn".into()
            } else {
                "unknown".into()
            },
            detail: format!("PasswordAuthentication={password_auth}"),
            remediation: Some("建议使用公钥认证并关闭密码登录".into()),
        },
        BaselineCheck {
            id: "fail2ban".into(),
            title: "fail2ban 运行中".into(),
            status: if f2b_active {
                "pass".into()
            } else {
                "warn".into()
            },
            detail: if f2b_active {
                "active".into()
            } else {
                "not active or not installed".into()
            },
            remediation: Some("安装并启用 fail2ban 防止暴力破解".into()),
        },
    ]
}

pub fn overview(host_id: &str) -> SecurityOverview {
    SecurityOverview {
        host_id: host_id.into(),
        firewall: firewall(),
        ssh: ssh_status(),
        fail2ban: fail2ban_status(),
        baseline: baseline(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overview_has_baseline() {
        let o = overview("local");
        assert_eq!(o.host_id, "local");
        assert_eq!(o.baseline.len(), 4);
        assert!(o.firewall.is_object());
    }
}
