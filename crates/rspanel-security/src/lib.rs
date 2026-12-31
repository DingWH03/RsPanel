//! Host security: firewall, SSH hardening, fail2ban, baseline checks and SSH events.
pub mod context;
pub mod fail2ban;
pub mod firewall;
pub mod ssh;

use rspanel_proto::{BaselineCheck, SecurityOverview};
use serde_json::Value;
use std::process::Command;
use thiserror::Error;

pub use context::SecurityContext;
pub use fail2ban::{fail2ban_jail_set_with, fail2ban_status_with, fail2ban_unban_with};
pub use firewall::{
    FirewallRule, FirewallStatus, firewall_apply_with, firewall_capabilities,
    firewall_set_enabled_with, firewall_status_with,
};
pub use ssh::{
    SshOptions, recover_pending_with, ssh_apply_with, ssh_confirm_with, ssh_pending_summaries_with,
    ssh_status_with,
};

#[derive(Debug, Error)]
pub enum SecurityError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid argument: {0}")]
    Invalid(String),
    #[error("not supported: {0}")]
    NotSupported(String),
    #[error("dependency missing: {0}")]
    DependencyMissing(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("config validation failed: {0}")]
    ConfigValidation(String),
    #[error("command failed: {0}")]
    Command(String),
    #[error("apply failed and rolled back: {0}")]
    ApplyFailedRolledBack(String),
    #[error("reload failed: {0}")]
    ReloadFailed(String),
    #[error("confirmation failed: {0}")]
    Confirmation(String),
    #[error("not found: {0}")]
    NotFound(String),
}
pub type Result<T> = std::result::Result<T, SecurityError>;

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SshConnectionEvent {
    pub ts_ms: i64,
    pub kind: String,
    pub username: String,
    pub source_ip: String,
    pub source_port: Option<i64>,
    pub result: String,
    pub method: Option<String>,
}

fn parse_event_ts(raw: &str) -> Option<i64> {
    if let Ok(dt) = chrono::DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%z") {
        return Some(dt.timestamp_millis());
    }
    chrono::DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f%z")
        .ok()
        .map(|dt| dt.timestamp_millis())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SshActiveSession {
    pub username: String,
    pub tty: String,
    pub source_ip: Option<String>,
    pub login_time: String,
    pub idle: String,
    pub pid: Option<i64>,
}

pub fn parse_who_u_line(line: &str) -> Option<SshActiveSession> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 4 {
        return None;
    }
    let source_ip = tokens
        .last()
        .filter(|t| t.starts_with('(') && t.ends_with(')'))
        .map(|t| t.trim_matches(|c| c == '(' || c == ')').to_string());
    Some(SshActiveSession {
        username: tokens[0].to_string(),
        tty: tokens[1].to_string(),
        login_time: format!("{} {}", tokens[2], tokens[3]),
        source_ip,
        idle: tokens.get(4).copied().unwrap_or("").to_string(),
        pid: tokens.get(5).and_then(|s| s.parse::<i64>().ok()),
    })
}

/// Parse one journalctl short-iso sshd line for accepted/failed/disconnect events.
pub fn parse_ssh_line(line: &str) -> Option<SshConnectionEvent> {
    let (ts_raw, rest) = line.trim().split_once(' ')?;
    let ts_ms = parse_event_ts(ts_raw)?;
    let after_tag = if let Some(pos) = rest.find("sshd[") {
        let tail = &rest[pos..];
        tail.find("]: ").map(|idx| &tail[idx + 3..])?
    } else if let Some(pos) = rest.find("sshd-session[") {
        let tail = &rest[pos..];
        tail.find("]: ").map(|idx| &tail[idx + 3..])?
    } else {
        // Some journal formats may not include the tag; only accept known prefixes.
        rest.rsplit(": ").next()?
    };
    let tokens: Vec<&str> = after_tag.split_whitespace().collect();
    if after_tag.starts_with("Disconnected from user ") {
        if tokens.len() >= 7 && tokens.get(5) == Some(&"port") {
            return Some(SshConnectionEvent {
                ts_ms,
                kind: "ssh_logout".into(),
                username: tokens.get(3).copied()?.to_string(),
                source_ip: tokens.get(4).copied()?.to_string(),
                source_port: tokens.get(6).and_then(|s| s.parse::<i64>().ok()),
                result: "success".into(),
                method: Some("disconnect".into()),
            });
        }
        return None;
    }
    let (kind, result) = if after_tag.starts_with("Accepted ") {
        ("ssh_login", "success")
    } else if after_tag.starts_with("Failed ") {
        ("ssh_login_failed", "failure")
    } else {
        return None;
    };
    let method = tokens.get(1).map(|s| s.to_string());
    let (username, from_idx) = if tokens.get(2) == Some(&"for") {
        if tokens.get(3) == Some(&"invalid") && tokens.get(4) == Some(&"user") {
            (tokens.get(5).copied()?.to_string(), 6usize)
        } else {
            (tokens.get(3).copied()?.to_string(), 4usize)
        }
    } else {
        return None;
    };
    if tokens.get(from_idx) != Some(&"from") {
        return None;
    }
    let source_ip = tokens.get(from_idx + 1).copied()?.to_string();
    let port_idx = from_idx + 2;
    if tokens.get(port_idx) != Some(&"port") {
        return None;
    }
    let source_port = tokens.get(port_idx + 1).and_then(|s| s.parse::<i64>().ok());
    Some(SshConnectionEvent {
        ts_ms,
        kind: kind.into(),
        username,
        source_ip,
        source_port,
        result: result.into(),
        method,
    })
}

pub fn ssh_active_sessions() -> Result<Vec<SshActiveSession>> {
    if !command_exists("who") {
        return Ok(Vec::new());
    }
    let out = Command::new("who").arg("-u").output()?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().filter_map(parse_who_u_line).collect())
}

/// Collect recent SSH authentication events from systemd journal (root/Agent only in production).
pub fn ssh_events(since_ms: i64) -> Result<Vec<SshConnectionEvent>> {
    if !command_exists("journalctl") {
        return Ok(Vec::new());
    }
    let mut cmd = Command::new("journalctl");
    cmd.args([
        "-t",
        "sshd",
        "-t",
        "sshd-session",
        "--no-pager",
        "-o",
        "short-iso",
        "-n",
        "5000",
    ]);
    if since_ms > 0 {
        let secs = (since_ms / 1000).saturating_sub(1).max(0);
        cmd.arg(format!("--since=@{secs}"));
    }
    let out = cmd.output()?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut events = Vec::new();
    for line in text.lines() {
        if let Some(ev) = parse_ssh_line(line)
            && ev.ts_ms >= since_ms
        {
            events.push(ev);
        }
    }
    events.sort_by_key(|e| e.ts_ms);
    // Bound per poll batch.
    if events.len() > 500 {
        events = events.split_off(events.len() - 500);
    }
    Ok(events)
}

fn default_ctx() -> SecurityContext {
    SecurityContext::default()
}

pub fn firewall() -> Value {
    serde_json::to_value(firewall_status_with(&default_ctx())).unwrap_or(Value::Null)
}

pub fn ssh_status() -> Value {
    ssh_status_with(&default_ctx())
}

pub fn fail2ban_status() -> Value {
    fail2ban_status_with(&default_ctx())
}

pub fn firewall_apply(params: &Value) -> Result<Value> {
    firewall_apply_with(&default_ctx(), params)
}

pub fn firewall_set_enabled(enabled: bool, confirm: bool) -> Result<Value> {
    firewall_set_enabled_with(&default_ctx(), enabled, confirm)
}

pub fn ssh_apply(host_id: &str, params: &Value) -> Result<Value> {
    ssh_apply_with(&default_ctx(), host_id, params)
}

pub fn ssh_confirm(host_id: &str, token: &str) -> Result<Value> {
    ssh_confirm_with(&default_ctx(), host_id, token)
}

pub fn fail2ban_jail_set(params: &Value) -> Result<Value> {
    fail2ban_jail_set_with(&default_ctx(), params)
}

pub fn fail2ban_unban(params: &Value) -> Result<Value> {
    fail2ban_unban_with(&default_ctx(), params)
}

pub fn recover_pending() -> Vec<Value> {
    recover_pending_with(&default_ctx(), context::now_ms())
}

pub fn baseline() -> Vec<BaselineCheck> {
    let fw = firewall();
    let fw_active = fw.get("active").and_then(Value::as_bool).unwrap_or(false);
    let fw_backend = fw.get("backend").and_then(Value::as_str).unwrap_or("none");
    let fw_rules = fw
        .get("rules")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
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
    let ssh_port = ssh.get("port").and_then(Value::as_u64).unwrap_or(22);
    let max_auth = ssh
        .get("max_auth_tries")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<u64>().ok());
    let empty_pw = ssh
        .get("permit_empty_passwords")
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
            detail: if fw_active {
                format!("backend={fw_backend}, rules={fw_rules}")
            } else {
                format!("backend={fw_backend}, inactive")
            },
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
            id: "ssh_port".into(),
            title: "SSH 端口".into(),
            status: if ssh_port == 22 {
                "warn".into()
            } else {
                "pass".into()
            },
            detail: format!("Port={ssh_port}"),
            remediation: Some("建议改用非默认端口并在防火墙放行新端口后再变更".into()),
        },
        BaselineCheck {
            id: "ssh_max_auth_tries".into(),
            title: "SSH MaxAuthTries".into(),
            status: match max_auth {
                Some(n) if n <= 4 => "pass".into(),
                Some(_) => "warn".into(),
                None => "unknown".into(),
            },
            detail: format!(
                "MaxAuthTries={}",
                max_auth
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "unknown".into())
            ),
            remediation: Some("建议设置 MaxAuthTries 3 或 4".into()),
        },
        BaselineCheck {
            id: "ssh_empty_passwords".into(),
            title: "SSH 禁止空密码".into(),
            status: if empty_pw == "no" {
                "pass".into()
            } else if empty_pw == "yes" {
                "warn".into()
            } else {
                "unknown".into()
            },
            detail: format!("PermitEmptyPasswords={empty_pw}"),
            remediation: Some("设置 PermitEmptyPasswords no".into()),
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
                format!(
                    "active, jails={}",
                    f2b.get("jails")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0)
                )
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
    fn parses_ssh_connection_lines() {
        let ok = "2026-12-30T08:21:51+0800 armbian sshd[3867668]: Accepted password for dwh from 10.8.0.1 port 43084 ssh2";
        let ev = parse_ssh_line(ok).unwrap();
        assert_eq!(ev.kind, "ssh_login");
        assert_eq!(ev.username, "dwh");
        assert_eq!(ev.source_ip, "10.8.0.1");
        assert_eq!(ev.source_port, Some(43084));
        assert_eq!(ev.result, "success");
        let key = "2026-12-30T08:25:05+0800 host sshd-session[42]: Accepted publickey for root from 192.0.2.10 port 2222 ssh2: ED25519 SHA256:abc";
        let ev = parse_ssh_line(key).unwrap();
        assert_eq!(ev.method.as_deref(), Some("publickey"));
        let fail = "2026-12-30T08:26:00+0800 host sshd[99]: Failed password for invalid user bot from 198.51.100.7 port 5555 ssh2";
        let ev = parse_ssh_line(fail).unwrap();
        assert_eq!(ev.kind, "ssh_login_failed");
        assert_eq!(ev.username, "bot");
        assert_eq!(ev.source_ip, "198.51.100.7");
        assert_eq!(ev.result, "failure");
        assert!(
            parse_ssh_line("2026-12-30T08:26:00+0800 host sshd[99]: Connection closed by 1.2.3.4")
                .is_none()
        );
    }

    #[test]
    fn parses_disconnect_and_active_sessions() {
        let line =
            "2026-12-30T08:25:54+0800 host sshd[1]: Disconnected from user dwh 10.8.0.1 port 43084";
        let ev = parse_ssh_line(line).unwrap();
        assert_eq!(ev.kind, "ssh_logout");
        assert_eq!(ev.username, "dwh");
        assert_eq!(ev.source_ip, "10.8.0.1");
        assert_eq!(ev.source_port, Some(43084));
        let who = parse_who_u_line(
            "dwh      pts/0        2026-12-29 23:55 14:04     3001736 (192.168.4.118)",
        )
        .unwrap();
        assert_eq!(who.username, "dwh");
        assert_eq!(who.tty, "pts/0");
        assert_eq!(who.source_ip.as_deref(), Some("192.168.4.118"));
        assert_eq!(who.pid, Some(3001736));
        assert_eq!(who.login_time, "2026-12-29 23:55");
    }

    #[test]
    fn overview_has_baseline() {
        let o = overview("local");
        assert_eq!(o.host_id, "local");
        assert_eq!(o.baseline.len(), 7);
        assert!(o.firewall.is_object());
    }
}
