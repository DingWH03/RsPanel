//! fail2ban status, managed jail config and unban operations.
use crate::SecurityError;
use crate::context::{SecurityContext, is_valid_jail_name, now_ms, write_atomic};
use serde_json::{Value, json};
use std::fs;
use std::net::IpAddr;

const MANAGED_JAIL_REL: &str = "etc/fail2ban/jail.d/99-rspanel.local";
const MANAGED_JAIL_PATH: &str = "/etc/fail2ban/jail.d/99-rspanel.local";

#[derive(Debug, Clone, Default)]
struct JailSection {
    entries: Vec<(String, String)>,
}

fn parse_jail_config(text: &str) -> Vec<(String, JailSection)> {
    let mut sections: Vec<(String, JailSection)> = Vec::new();
    let mut current: Option<(String, JailSection)> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            if let Some(prev) = current.take() {
                sections.push(prev);
            }
            let name = line[1..line.len() - 1].trim().to_string();
            current = Some((name, JailSection::default()));
        } else if let Some((_, sec)) = current.as_mut()
            && let Some((k, v)) = line.split_once('=')
        {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if let Some(existing) = sec.entries.iter_mut().find(|(ek, _)| *ek == key) {
                existing.1 = val;
            } else {
                sec.entries.push((key, val));
            }
        }
    }
    if let Some(prev) = current.take() {
        sections.push(prev);
    }
    sections
}

fn render_jail_config(sections: &[(String, JailSection)]) -> String {
    let mut out = String::from("# Managed by RsPanel; changes may be overwritten.\n");
    for (name, sec) in sections {
        out.push_str(&format!("\n[{name}]\n"));
        for (k, v) in &sec.entries {
            out.push_str(&format!("{k} = {v}\n"));
        }
    }
    out
}

fn parse_status_jail(name: &str, text: &str) -> Value {
    let mut currently_banned = 0u64;
    let mut total_banned = 0u64;
    let mut banned_ips: Vec<String> = Vec::new();
    let mut currently_failed = 0u64;
    for line in text.lines() {
        let line = line.trim();
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_start_matches(['|', '`', '-', ' ']).trim();
        let val = rest.trim();
        match key {
            "Currently banned" => currently_banned = val.parse().unwrap_or(0),
            "Total banned" => total_banned = val.parse().unwrap_or(0),
            "Currently failed" => currently_failed = val.parse().unwrap_or(0),
            "Banned IP list" => banned_ips = val.split_whitespace().map(str::to_string).collect(),
            _ => {}
        }
    }
    json!({
        "name": name,
        "currently_banned": currently_banned,
        "total_banned": total_banned,
        "currently_failed": currently_failed,
        "banned_ips": banned_ips
    })
}

fn parse_jail_list(text: &str) -> Vec<String> {
    let mut jails = Vec::new();
    for line in text.lines() {
        if let Some((key, rest)) = line.split_once(':')
            && key.contains("Jail list")
        {
            for name in rest.split(',') {
                let name = name.trim();
                if is_valid_jail_name(name) {
                    jails.push(name.to_string());
                }
            }
        }
    }
    jails
}

pub fn fail2ban_status_with(ctx: &SecurityContext) -> Value {
    let installed = ctx.command_exists("fail2ban-client");
    let active = ctx
        .run_ok("systemctl", &["is-active", "fail2ban"])
        .map(|s| s.trim() == "active")
        .unwrap_or(false);
    let version = ctx
        .run_ok("fail2ban-client", &["--version"])
        .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
        .filter(|s| !s.is_empty());
    let status_text = if installed {
        ctx.run_ok("fail2ban-client", &["status"])
            .unwrap_or_default()
    } else {
        String::new()
    };
    let jails: Vec<Value> = parse_jail_list(&status_text)
        .into_iter()
        .map(|name| {
            let detail = ctx
                .run_ok("fail2ban-client", &["status", &name])
                .unwrap_or_default();
            parse_status_jail(&name, &detail)
        })
        .collect();
    let managed = fs::read_to_string(ctx.path(MANAGED_JAIL_REL)).ok();
    json!({
        "available": installed,
        "installed": installed,
        "active": active,
        "version": version,
        "jails": jails,
        "summary": status_text,
        "managed_config": managed,
        "managed_config_path": MANAGED_JAIL_PATH
    })
}

fn parse_jail_params(params: &Value) -> Result<Vec<(String, String)>, SecurityError> {
    let Some(map) = params.as_object() else {
        return Err(SecurityError::Invalid("params must be an object".into()));
    };
    let mut out = Vec::new();
    for (k, v) in map {
        if !matches!(k.as_str(), "maxretry" | "bantime" | "findtime") {
            return Err(SecurityError::Invalid(format!(
                "unsupported fail2ban jail parameter: {k}"
            )));
        }
        let n = v
            .as_u64()
            .ok_or_else(|| SecurityError::Invalid(format!("{k} must be a positive integer")))?;
        if n == 0 || n > 31_536_000 {
            return Err(SecurityError::Invalid(format!(
                "{k} must be between 1 and 31536000"
            )));
        }
        out.push((k.clone(), n.to_string()));
    }
    Ok(out)
}

pub fn fail2ban_jail_set_with(
    ctx: &SecurityContext,
    params_value: &Value,
) -> Result<Value, SecurityError> {
    let jail = params_value
        .get("jail")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| SecurityError::Invalid("jail is required".into()))?;
    if !is_valid_jail_name(jail) {
        return Err(SecurityError::Invalid(format!("invalid jail name: {jail}")));
    }
    let enabled = match params_value.get("enabled") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(SecurityError::Invalid("enabled must be a boolean".into())),
    };
    let extra = match params_value.get("params") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => parse_jail_params(v)?,
    };
    if enabled.is_none() && extra.is_empty() {
        return Err(SecurityError::Invalid(
            "enabled or params must be provided".into(),
        ));
    }
    if !ctx.command_exists("fail2ban-client") {
        return Err(SecurityError::DependencyMissing(
            "fail2ban is not installed (install the fail2ban component first)".into(),
        ));
    }
    let path = ctx.path(MANAGED_JAIL_REL);
    let old_content = fs::read_to_string(&path).ok();
    let mut sections = old_content
        .as_deref()
        .map(parse_jail_config)
        .unwrap_or_default();
    let pos = sections.iter().position(|(n, _)| n == jail);
    let sec = if let Some(idx) = pos {
        &mut sections[idx].1
    } else {
        sections.push((jail.to_string(), JailSection::default()));
        &mut sections.last_mut().unwrap().1
    };
    if let Some(en) = enabled {
        let val = if en { "true" } else { "false" }.to_string();
        if let Some(e) = sec.entries.iter_mut().find(|(k, _)| k == "enabled") {
            e.1 = val;
        } else {
            sec.entries.insert(0, ("enabled".into(), val));
        }
    }
    for (k, v) in extra {
        if let Some(e) = sec.entries.iter_mut().find(|(ek, _)| *ek == k) {
            e.1 = v;
        } else {
            sec.entries.push((k, v));
        }
    }
    // Deterministic ordering inside section: enabled first, then others as provided.
    if let Some(idx) = sections.iter().position(|(n, _)| n == jail) {
        let entries = &mut sections[idx].1.entries;
        entries.sort_by_key(|(k, _)| (if k == "enabled" { 0 } else { 1 }, k.clone()));
    }
    let rendered = render_jail_config(&sections);
    let op_id = uuid::Uuid::now_v7().to_string();
    if let Some(old) = &old_content {
        let backup = ctx.backup_dir("fail2ban", &op_id).join("old-jail.local");
        let _ = write_atomic(&backup, old.as_bytes(), 0o600);
    }
    write_atomic(&path, rendered.as_bytes(), 0o644)?;
    if let Err(e) = ctx.run_checked("fail2ban-client", &["reload"]) {
        match &old_content {
            Some(old) => {
                let _ = write_atomic(&path, old.as_bytes(), 0o644);
            }
            None => {
                let _ = fs::remove_file(&path);
            }
        }
        let _ = ctx.run_checked("fail2ban-client", &["reload"]);
        return Err(SecurityError::ReloadFailed(format!(
            "fail2ban reload failed; configuration rolled back: {e}"
        )));
    }
    let status = fail2ban_status_with(ctx);
    Ok(json!({
        "ok": true,
        "jail": jail,
        "config_path": MANAGED_JAIL_PATH,
        "reloaded": true,
        "ts": now_ms(),
        "status": status
    }))
}

pub fn fail2ban_unban_with(
    ctx: &SecurityContext,
    params_value: &Value,
) -> Result<Value, SecurityError> {
    let jail = params_value
        .get("jail")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| SecurityError::Invalid("jail is required".into()))?;
    if !is_valid_jail_name(jail) {
        return Err(SecurityError::Invalid(format!("invalid jail name: {jail}")));
    }
    let ip_raw = params_value
        .get("ip")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| SecurityError::Invalid("ip is required".into()))?;
    let ip: IpAddr = ip_raw
        .parse()
        .map_err(|_| SecurityError::Invalid(format!("invalid IP address: {ip_raw}")))?;
    if !ctx.command_exists("fail2ban-client") {
        return Err(SecurityError::DependencyMissing(
            "fail2ban is not installed".into(),
        ));
    }
    ctx.run_checked(
        "fail2ban-client",
        &["set", jail, "unbanip", &ip.to_string()],
    )?;
    Ok(json!({
        "ok": true,
        "jail": jail,
        "ip": ip.to_string(),
        "ts": now_ms()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn setup() -> (std::path::PathBuf, SecurityContext) {
        let root = std::env::temp_dir().join(format!(
            "rspanel-security-f2b-test-{}",
            uuid::Uuid::now_v7()
        ));
        let bin = root.join("bin");
        fs::create_dir_all(root.join("etc/fail2ban/jail.d")).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{bin}/calls.log"
if [ "$1" = "--version" ]; then echo "Fail2Ban v1.0.2"; exit 0; fi
if [ "$1" = "status" ] && [ "$#" -eq 1 ]; then
  if [ -f "{bin}/empty" ]; then echo "No jails"; else
  echo "Status"
  echo "|- Number of jail:	1"
  echo "\`- Jail list:	sshd"
  fi
  exit 0
fi
if [ "$1" = "status" ] && [ "$2" = "sshd" ]; then
  echo "Status for the jail: sshd"
  echo "|- Currently banned:	2"
  echo "|- Total banned:	5"
  echo "\`- Banned IP list:	1.2.3.4 5.6.7.8"
  exit 0
fi
if [ "$1" = "reload" ]; then
  if [ -f "{bin}/fail_reload" ]; then echo "reload failed" >&2; exit 1; fi
  exit 0
fi
if [ "$1" = "set" ]; then exit 0; fi
exit 0
"#,
            bin = bin.display()
        );
        let script_path = bin.join("fail2ban-client");
        fs::write(&script_path, script).unwrap();
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();
        let sc = bin.join("systemctl");
        fs::write(&sc, "#!/bin/sh\necho active\n").unwrap();
        fs::set_permissions(&sc, fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = SecurityContext::with_root(&root).with_bin_dir(&bin);
        (root, ctx)
    }

    #[test]
    fn status_set_and_unban_flow() {
        let (root, ctx) = setup();
        let status = fail2ban_status_with(&ctx);
        assert_eq!(status["installed"], true);
        assert_eq!(status["active"], true);
        let jails = status["jails"].as_array().unwrap();
        assert_eq!(jails.len(), 1);
        assert_eq!(jails[0]["name"], "sshd");
        assert_eq!(jails[0]["currently_banned"], 2);
        assert_eq!(jails[0]["banned_ips"].as_array().unwrap().len(), 2);

        // Preserve existing sections while updating the target jail.
        let cfg_path = root.join("etc/fail2ban/jail.d/99-rspanel.local");
        fs::write(&cfg_path, "[dropbear]\nenabled = false\n").unwrap();
        assert!(
            fail2ban_jail_set_with(&ctx, &json!({"jail": "bad jail", "enabled": true})).is_err()
        );
        assert!(
            fail2ban_jail_set_with(&ctx, &json!({"jail": "sshd", "params": {"bogus": 1}})).is_err()
        );
        assert!(
            fail2ban_jail_set_with(&ctx, &json!({"jail": "sshd", "params": {"maxretry": 0}}))
                .is_err()
        );
        let res = fail2ban_jail_set_with(
            &ctx,
            &json!({"jail": "sshd", "enabled": true, "params": {"maxretry": 3, "bantime": 600}}),
        )
        .unwrap();
        assert_eq!(res["ok"], true);
        let text = fs::read_to_string(&cfg_path).unwrap();
        assert!(text.contains("[dropbear]"));
        assert!(text.contains("[sshd]"));
        assert!(text.contains("enabled = true"));
        assert!(text.contains("maxretry = 3"));
        assert!(text.contains("bantime = 600"));

        // Reload failure rolls back the managed file.
        let fail_reload = ctx.bin_dir.as_ref().unwrap().join("fail_reload");
        fs::write(&fail_reload, "1").unwrap();
        let before = fs::read_to_string(&cfg_path).unwrap();
        let err =
            fail2ban_jail_set_with(&ctx, &json!({"jail": "sshd", "enabled": false})).unwrap_err();
        assert!(matches!(err, SecurityError::ReloadFailed(_)));
        assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before);
        fs::remove_file(&fail_reload).unwrap();

        let unban = fail2ban_unban_with(&ctx, &json!({"jail": "sshd", "ip": "1.2.3.4"})).unwrap();
        assert_eq!(unban["ok"], true);
        let calls = fs::read_to_string(ctx.bin_dir.as_ref().unwrap().join("calls.log")).unwrap();
        assert!(calls.contains("set sshd unbanip 1.2.3.4"));
        assert!(fail2ban_unban_with(&ctx, &json!({"jail": "sshd", "ip": "not-an-ip"})).is_err());
        assert!(fail2ban_unban_with(&ctx, &json!({"jail": "../x", "ip": "1.2.3.4"})).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
