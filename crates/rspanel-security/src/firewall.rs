//! UFW / firewalld abstraction with snapshots, apply and rollback.
use crate::SecurityError;
use crate::context::{SecurityContext, now_ms, sha256_hex, write_atomic};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::IpAddr;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FirewallRule {
    pub action: String,
    #[serde(default = "default_proto")]
    pub protocol: String,
    #[serde(default, alias = "port_or_range")]
    pub port: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub interface: Option<String>,
    #[serde(default)]
    pub comment: Option<String>,
}

fn default_proto() -> String {
    "any".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirewallStatus {
    pub backend: Option<String>,
    pub available: bool,
    pub active: bool,
    pub default_inbound: String,
    pub rules: Vec<FirewallRule>,
    pub version: String,
    pub summary: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FirewallSpecInput {
    default_inbound: Option<String>,
    #[serde(default)]
    rules: Vec<FirewallRule>,
    #[serde(default, alias = "expected_version")]
    version: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Ufw,
    Firewalld,
}

impl Backend {
    fn name(self) -> &'static str {
        match self {
            Backend::Ufw => "ufw",
            Backend::Firewalld => "firewalld",
        }
    }
}

fn detect_backend(ctx: &SecurityContext) -> Option<Backend> {
    if ctx.command_exists("ufw") {
        Some(Backend::Ufw)
    } else if ctx.command_exists("firewall-cmd") {
        Some(Backend::Firewalld)
    } else {
        None
    }
}

fn parse_source(raw: Option<&str>) -> Result<Option<String>, SecurityError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("any") || s == "0.0.0.0/0" || s == "::/0" {
        return Ok(None);
    }
    if let Some((ip, prefix)) = s.split_once('/') {
        let ip: IpAddr = ip
            .parse()
            .map_err(|_| SecurityError::Invalid(format!("invalid source CIDR: {raw}")))?;
        let bits: u8 = prefix
            .parse()
            .map_err(|_| SecurityError::Invalid(format!("invalid source CIDR prefix: {raw}")))?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        if bits > max {
            return Err(SecurityError::Invalid(format!(
                "source prefix /{bits} out of range for {ip}"
            )));
        }
        Ok(Some(format!("{ip}/{bits}")))
    } else {
        let ip: IpAddr = s
            .parse()
            .map_err(|_| SecurityError::Invalid(format!("invalid source IP/CIDR: {raw}")))?;
        let bits = if ip.is_ipv4() { 32 } else { 128 };
        Ok(Some(format!("{ip}/{bits}")))
    }
}

fn normalize_port(raw: Option<&str>) -> Result<Option<String>, SecurityError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = s.split(&[':', '-'][..]).collect();
    if parts.len() == 1 || parts.len() == 2 {
        let start: u32 = parts[0]
            .parse()
            .map_err(|_| SecurityError::Invalid(format!("invalid port: {raw}")))?;
        let end: u32 = if parts.len() == 2 {
            parts[1]
                .parse()
                .map_err(|_| SecurityError::Invalid(format!("invalid port range: {raw}")))?
        } else {
            start
        };
        if start == 0 || end > 65535 || start > end {
            return Err(SecurityError::Invalid(format!(
                "port out of range or reversed: {raw}"
            )));
        }
        return Ok(Some(if start == end {
            start.to_string()
        } else {
            format!("{start}:{end}")
        }));
    }
    Err(SecurityError::Invalid(format!(
        "invalid port or range: {raw}"
    )))
}

fn normalize_rule(rule: &FirewallRule) -> Result<FirewallRule, SecurityError> {
    let action = rule.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "allow" | "deny" | "reject") {
        return Err(SecurityError::Invalid(format!(
            "rule action must be allow, deny or reject: {}",
            rule.action
        )));
    }
    let protocol = if rule.protocol.trim().is_empty() {
        "any".into()
    } else {
        rule.protocol.trim().to_ascii_lowercase()
    };
    if !matches!(protocol.as_str(), "tcp" | "udp" | "any") {
        return Err(SecurityError::Invalid(format!(
            "rule protocol must be tcp, udp or any: {}",
            rule.protocol
        )));
    }
    let port = normalize_port(rule.port.as_deref())?;
    let source = parse_source(rule.source.as_deref())?;
    let interface = match rule
        .interface
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(i) => {
            if i.len() > 15
                || !i
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                return Err(SecurityError::Invalid(format!(
                    "invalid interface name: {i}"
                )));
            }
            Some(i.to_string())
        }
    };
    let comment = match rule
        .comment
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(c) => {
            if c.len() > 64 || c.chars().any(|ch| ch.is_control()) {
                return Err(SecurityError::Invalid("invalid rule comment".into()));
            }
            Some(c.to_string())
        }
    };
    Ok(FirewallRule {
        action,
        protocol,
        port,
        source,
        interface,
        comment,
    })
}

fn parse_spec(value: &Value) -> Result<(String, Vec<FirewallRule>, Option<String>), SecurityError> {
    let input: FirewallSpecInput = serde_json::from_value(value.clone())
        .map_err(|e| SecurityError::Invalid(format!("invalid firewall spec: {e}")))?;
    let default_inbound = input
        .default_inbound
        .unwrap_or_else(|| "deny".into())
        .trim()
        .to_ascii_lowercase();
    if !matches!(default_inbound.as_str(), "allow" | "deny" | "reject") {
        return Err(SecurityError::Invalid(
            "default_inbound must be allow, deny or reject".into(),
        ));
    }
    if input.rules.len() > 200 {
        return Err(SecurityError::Invalid(
            "too many firewall rules (max 200)".into(),
        ));
    }
    let rules: Result<Vec<_>, _> = input.rules.iter().map(normalize_rule).collect();
    Ok((default_inbound, rules?, input.version))
}

fn core_key(rule: &FirewallRule) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}",
        rule.action,
        rule.protocol,
        rule.port.as_deref().unwrap_or(""),
        rule.source.as_deref().unwrap_or("")
    )
}

fn canonical_rules_key(rules: &[FirewallRule]) -> Vec<String> {
    let mut keys: Vec<String> = rules.iter().map(core_key).collect();
    keys.sort();
    keys
}

fn compute_version(backend: Option<&str>, default_inbound: &str, rules: &[FirewallRule]) -> String {
    let mut parts = vec![
        backend.unwrap_or("none").to_string(),
        default_inbound.to_string(),
    ];
    parts.extend(canonical_rules_key(rules));
    sha256_hex(parts.join("\n").as_bytes())[..16].to_string()
}

fn parse_ufw_rules(status: &str) -> Vec<FirewallRule> {
    let mut out = Vec::new();
    for line in status.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("Status:")
            || line.starts_with("Default:")
            || line.starts_with("Logging:")
            || line.starts_with("New profiles:")
            || line.starts_with("To ")
            || line.starts_with("--")
            || line.contains("(v6)")
        {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(action_idx) = tokens
            .iter()
            .position(|t| matches!(*t, "ALLOW" | "DENY" | "REJECT" | "LIMIT"))
        else {
            continue;
        };
        let dir = tokens.get(action_idx + 1).copied().unwrap_or("IN");
        if dir != "IN" {
            continue;
        }
        let target = tokens.first().copied().unwrap_or("");
        let (port_part, proto) = match target.split_once('/') {
            Some((p, proto)) => (p, proto.to_ascii_lowercase()),
            None => (target, "any".to_string()),
        };
        if port_part.is_empty() || !port_part.chars().all(|c| c.is_ascii_digit() || c == ':') {
            // App profile names / Anywhere lines are not modeled as port rules.
            continue;
        }
        let Ok(port) = normalize_port(Some(port_part)) else {
            continue;
        };
        let action = match tokens[action_idx] {
            "ALLOW" | "LIMIT" => "allow",
            "DENY" => "deny",
            _ => "reject",
        }
        .to_string();
        let mut source = None;
        let mut interface = None;
        let mut i = action_idx + 2;
        while i < tokens.len() {
            match tokens[i] {
                "on" => {
                    if let Some(iface) = tokens.get(i + 1) {
                        interface = Some((*iface).to_string());
                        i += 2;
                        continue;
                    }
                }
                "Anywhere" => {}
                tok => {
                    if source.is_none()
                        && let Ok(parsed) = parse_source(Some(tok))
                    {
                        source = parsed;
                    }
                }
            }
            i += 1;
        }
        out.push(FirewallRule {
            action,
            protocol: if matches!(proto.as_str(), "tcp" | "udp") {
                proto
            } else {
                "any".into()
            },
            port,
            source,
            interface,
            comment: None,
        });
    }
    out
}

fn parse_default_line(status: &str) -> String {
    for line in status.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Default:")
            && let Some(first) = rest.split_whitespace().next()
        {
            let v = match first.to_ascii_lowercase().as_str() {
                "allow" => "allow",
                "reject" => "reject",
                _ => "deny",
            };
            return v.into();
        }
    }
    "deny".into()
}

fn ufw_status(ctx: &SecurityContext) -> FirewallStatus {
    let out = ctx
        .run_ok("ufw", &["status", "verbose"])
        .unwrap_or_default();
    let active = out
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("Status: active"));
    let default_inbound = parse_default_line(&out);
    let rules = parse_ufw_rules(&out);
    let version = compute_version(Some("ufw"), &default_inbound, &rules);
    let summary = out.lines().take(12).collect::<Vec<_>>().join("\n");
    FirewallStatus {
        backend: Some("ufw".into()),
        available: true,
        active,
        default_inbound,
        rules,
        version,
        summary,
    }
}

fn firewalld_zone(ctx: &SecurityContext) -> String {
    ctx.run_ok("firewall-cmd", &["--get-default-zone"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "public".into())
}

fn firewalld_target_for_default(default: &str) -> &'static str {
    match default {
        "allow" => "ACCEPT",
        "reject" => "%%REJECT%%",
        _ => "DROP",
    }
}

fn parse_firewalld_target(raw: &str) -> String {
    match raw.trim() {
        "ACCEPT" => "allow".into(),
        "%%REJECT%%" | "REJECT" => "reject".into(),
        _ => "deny".into(),
    }
}

fn attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn parse_firewalld_rich(line: &str) -> Option<FirewallRule> {
    let trimmed = line.trim();
    if !trimmed.starts_with("rule ") {
        return None;
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let action = match tokens.last().copied()? {
        "accept" => "allow",
        "drop" => "deny",
        "reject" => "reject",
        _ => return None,
    };
    if !trimmed.contains("port port=") || !trimmed.contains("protocol=") {
        return None;
    }
    let port_raw = attr(trimmed, "port")?;
    let port = normalize_port(Some(&port_raw.replace('-', ":"))).ok()?;
    let protocol = attr(trimmed, "protocol")?.to_ascii_lowercase();
    if protocol != "tcp" && protocol != "udp" && protocol != "any" {
        return None;
    }
    let source = parse_source(attr(trimmed, "address")).ok().flatten();
    let comment = attr(trimmed, "comment").map(str::to_string);
    Some(FirewallRule {
        action: action.into(),
        protocol: if protocol == "any" {
            "any".into()
        } else {
            protocol
        },
        port,
        source,
        interface: None,
        comment,
    })
}

fn firewalld_rule_line(rule: &FirewallRule) -> String {
    let action = match rule.action.as_str() {
        "allow" => "accept",
        "reject" => "reject",
        _ => "drop",
    };
    let mut parts = vec!["rule".to_string()];
    if let Some(src) = &rule.source {
        if src.contains(':') {
            parts.push("family=\"ipv6\"".into());
        } else {
            parts.push("family=\"ipv4\"".into());
        }
        parts.push(format!("source address=\"{src}\""));
    }
    if let Some(port) = &rule.port {
        let p = port.replace(':', "-");
        let proto = if rule.protocol == "any" {
            "tcp"
        } else {
            rule.protocol.as_str()
        };
        parts.push(format!("port port=\"{p}\" protocol=\"{proto}\""));
    } else if rule.protocol != "any" {
        parts.push(format!("protocol=\"{}\"", rule.protocol));
    }
    if let Some(c) = &rule.comment {
        parts.push(format!("comment=\"{c}\""));
    }
    parts.push(action.into());
    parts.join(" ")
}

fn firewalld_status(ctx: &SecurityContext) -> FirewallStatus {
    let state = ctx
        .run_ok("firewall-cmd", &["--state"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "not running".into());
    let active = state == "running";
    let zone = firewalld_zone(ctx);
    let zone_arg = format!("--zone={zone}");
    let rich_text = ctx
        .run_ok("firewall-cmd", &[&zone_arg, "--list-rich-rules"])
        .unwrap_or_default();
    let raw_lines: Vec<String> = rich_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let rules: Vec<FirewallRule> = raw_lines
        .iter()
        .filter_map(|l| parse_firewalld_rich(l))
        .collect();
    let target = ctx
        .run_ok("firewall-cmd", &[&zone_arg, "--get-target"])
        .map(|s| parse_firewalld_target(&s))
        .unwrap_or_else(|| "deny".into());
    let version = compute_version(Some("firewalld"), &target, &rules);
    FirewallStatus {
        backend: Some("firewalld".into()),
        available: true,
        active,
        default_inbound: target,
        rules,
        version,
        summary: raw_lines.join("\n"),
    }
}

pub fn firewall_status_with(ctx: &SecurityContext) -> FirewallStatus {
    match detect_backend(ctx) {
        Some(Backend::Ufw) => ufw_status(ctx),
        Some(Backend::Firewalld) => firewalld_status(ctx),
        None => FirewallStatus {
            backend: None,
            available: false,
            active: false,
            default_inbound: "deny".into(),
            rules: Vec::new(),
            version: compute_version(None, "deny", &[]),
            summary: "no supported firewall backend (ufw/firewalld) detected".into(),
        },
    }
}

pub fn firewall_capabilities(ctx: &SecurityContext) -> Value {
    let ufw = ctx.command_exists("ufw");
    let firewalld = ctx.command_exists("firewall-cmd");
    let status = firewall_status_with(ctx);
    serde_json::json!({
        "backend": status.backend,
        "available": status.available,
        "active": status.active,
        "backends": { "ufw": ufw, "firewalld": firewalld },
        "supported": ["ufw", "firewalld"]
    })
}

fn ufw_rule_args(rule: &FirewallRule) -> Vec<String> {
    let mut args: Vec<String> = vec!["--force".into(), rule.action.clone()];
    if let Some(iface) = &rule.interface {
        args.extend(["in".into(), "on".into(), iface.clone()]);
    }
    args.extend([
        "from".into(),
        rule.source.clone().unwrap_or_else(|| "any".into()),
        "to".into(),
        "any".into(),
    ]);
    if let Some(port) = &rule.port {
        args.extend(["port".into(), port.clone()]);
    }
    if rule.protocol != "any" {
        args.extend(["proto".into(), rule.protocol.clone()]);
    }
    if let Some(comment) = &rule.comment {
        args.extend(["comment".into(), comment.clone()]);
    }
    args
}

fn run_ufw_rule(ctx: &SecurityContext, rule: &FirewallRule) -> Result<(), SecurityError> {
    let args = ufw_rule_args(rule);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    ctx.run_checked("ufw", &arg_refs).map(|_| ())
}

fn apply_ufw_spec(
    ctx: &SecurityContext,
    default_inbound: &str,
    rules: &[FirewallRule],
) -> Result<(), SecurityError> {
    ctx.run_checked("ufw", &["--force", "reset"])?;
    ctx.run_checked("ufw", &["--force", "default", default_inbound, "incoming"])?;
    for r in rules {
        run_ufw_rule(ctx, r)?;
    }
    Ok(())
}

fn rollback_ufw(ctx: &SecurityContext, snapshot: &FirewallStatus) -> Result<(), SecurityError> {
    ctx.run_checked("ufw", &["--force", "reset"])?;
    ctx.run_checked(
        "ufw",
        &["--force", "default", &snapshot.default_inbound, "incoming"],
    )?;
    for r in &snapshot.rules {
        let _ = run_ufw_rule(ctx, r);
    }
    if snapshot.active {
        ctx.run_checked("ufw", &["--force", "enable"])?;
    }
    Ok(())
}

fn save_firewall_snapshot(
    ctx: &SecurityContext,
    kind: &str,
    snapshot: &FirewallStatus,
) -> Result<String, SecurityError> {
    let id = uuid::Uuid::now_v7().to_string();
    let dir = ctx.backup_dir("firewall", &format!("{kind}-{id}"));
    let path = dir.join("snapshot.json");
    write_atomic(
        &path,
        serde_json::to_string_pretty(snapshot)
            .unwrap_or_default()
            .as_bytes(),
        0o600,
    )?;
    Ok(path.to_string_lossy().to_string())
}

fn verify_status(
    ctx: &SecurityContext,
    backend: Backend,
    default_inbound: &str,
    rules: &[FirewallRule],
) -> Result<(), SecurityError> {
    let current = firewall_status_with(ctx);
    if current.backend.as_deref() != Some(backend.name()) {
        return Err(SecurityError::ApplyFailedRolledBack(
            "backend changed during apply".into(),
        ));
    }
    if current.default_inbound != default_inbound {
        return Err(SecurityError::ApplyFailedRolledBack(format!(
            "default inbound mismatch: expected {default_inbound}, got {}",
            current.default_inbound
        )));
    }
    if canonical_rules_key(&current.rules) != canonical_rules_key(rules) {
        return Err(SecurityError::ApplyFailedRolledBack(
            "applied rules do not match desired rules".into(),
        ));
    }
    Ok(())
}

fn apply_firewalld_spec(
    ctx: &SecurityContext,
    default_inbound: &str,
    rules: &[FirewallRule],
) -> Result<(), SecurityError> {
    let zone = firewalld_zone(ctx);
    let zone_arg = format!("--zone={zone}");
    ctx.run_checked(
        "firewall-cmd",
        &[
            "--permanent",
            &zone_arg,
            &format!(
                "--set-target={}",
                firewalld_target_for_default(default_inbound)
            ),
        ],
    )?;
    let existing = ctx
        .run_ok("firewall-cmd", &[&zone_arg, "--list-rich-rules"])
        .unwrap_or_default();
    for line in existing.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let _ = ctx.run_checked(
            "firewall-cmd",
            &[
                "--permanent",
                &zone_arg,
                &format!("--remove-rich-rule={line}"),
            ],
        );
    }
    for rule in rules {
        let line = firewalld_rule_line(rule);
        ctx.run_checked(
            "firewall-cmd",
            &["--permanent", &zone_arg, &format!("--add-rich-rule={line}")],
        )?;
    }
    ctx.run_checked("firewall-cmd", &["--reload"])?;
    Ok(())
}

fn rollback_firewalld(
    ctx: &SecurityContext,
    snapshot: &FirewallStatus,
) -> Result<(), SecurityError> {
    let zone = firewalld_zone(ctx);
    let zone_arg = format!("--zone={zone}");
    let _ = ctx.run_checked(
        "firewall-cmd",
        &[
            "--permanent",
            &zone_arg,
            &format!(
                "--set-target={}",
                firewalld_target_for_default(&snapshot.default_inbound)
            ),
        ],
    );
    let existing = ctx
        .run_ok("firewall-cmd", &[&zone_arg, "--list-rich-rules"])
        .unwrap_or_default();
    for line in existing.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let _ = ctx.run_checked(
            "firewall-cmd",
            &[
                "--permanent",
                &zone_arg,
                &format!("--remove-rich-rule={line}"),
            ],
        );
    }
    for rule in &snapshot.rules {
        let line = firewalld_rule_line(rule);
        let _ = ctx.run_checked(
            "firewall-cmd",
            &["--permanent", &zone_arg, &format!("--add-rich-rule={line}")],
        );
    }
    ctx.run_checked("firewall-cmd", &["--reload"])?;
    Ok(())
}

pub fn firewall_apply_with(ctx: &SecurityContext, params: &Value) -> Result<Value, SecurityError> {
    let Some(backend) = detect_backend(ctx) else {
        return Err(SecurityError::NotSupported(
            "no supported firewall backend (ufw/firewalld) detected".into(),
        ));
    };
    let (default_inbound, rules, expected_version) = parse_spec(params)?;
    if backend == Backend::Firewalld && rules.iter().any(|r| r.interface.is_some()) {
        return Err(SecurityError::Invalid(
            "interface-bound rules are not supported by firewalld abstraction".into(),
        ));
    }
    let snapshot = firewall_status_with(ctx);
    if let Some(expected) = expected_version
        && !expected.is_empty()
        && expected != snapshot.version
    {
        return Err(SecurityError::Conflict(format!(
            "firewall version mismatch: expected {expected}, current {}",
            snapshot.version
        )));
    }
    let snapshot_path = save_firewall_snapshot(ctx, "apply", &snapshot)?;
    let apply_res = match backend {
        Backend::Ufw => apply_ufw_spec(ctx, &default_inbound, &rules),
        Backend::Firewalld => apply_firewalld_spec(ctx, &default_inbound, &rules),
    };
    if let Err(e) = apply_res {
        let rb = match backend {
            Backend::Ufw => rollback_ufw(ctx, &snapshot),
            Backend::Firewalld => rollback_firewalld(ctx, &snapshot),
        };
        return Err(SecurityError::ApplyFailedRolledBack(format!(
            "{e}; rollback {}",
            if rb.is_ok() { "ok" } else { "failed" }
        )));
    }
    if let Err(e) = verify_status(ctx, backend, &default_inbound, &rules) {
        let rb = match backend {
            Backend::Ufw => rollback_ufw(ctx, &snapshot),
            Backend::Firewalld => rollback_firewalld(ctx, &snapshot),
        };
        return Err(SecurityError::ApplyFailedRolledBack(format!(
            "{e}; rollback {}",
            if rb.is_ok() { "ok" } else { "failed" }
        )));
    }
    let status = firewall_status_with(ctx);
    Ok(serde_json::json!({
        "status": status,
        "snapshot": snapshot_path,
        "rolled_back": false
    }))
}

pub fn firewall_set_enabled_with(
    ctx: &SecurityContext,
    enabled: bool,
    confirm: bool,
) -> Result<Value, SecurityError> {
    if !confirm {
        return Err(SecurityError::Confirmation(
            "explicit confirmation is required before enabling/disabling the firewall".into(),
        ));
    }
    let Some(backend) = detect_backend(ctx) else {
        return Err(SecurityError::NotSupported(
            "no supported firewall backend (ufw/firewalld) detected".into(),
        ));
    };
    let snapshot = firewall_status_with(ctx);
    let snapshot_path = save_firewall_snapshot(ctx, "toggle", &snapshot)?;
    let res = match backend {
        Backend::Ufw => {
            if enabled {
                ctx.run_checked("ufw", &["--force", "enable"]).map(|_| ())
            } else {
                ctx.run_checked("ufw", &["--force", "disable"]).map(|_| ())
            }
        }
        Backend::Firewalld => ctx
            .run_checked(
                "systemctl",
                &[if enabled { "start" } else { "stop" }, "firewalld"],
            )
            .map(|_| ()),
    };
    if let Err(e) = res {
        let _ = match backend {
            Backend::Ufw => {
                if snapshot.active {
                    ctx.run_checked("ufw", &["--force", "enable"]).map(|_| ())
                } else {
                    ctx.run_checked("ufw", &["--force", "disable"]).map(|_| ())
                }
            }
            Backend::Firewalld => ctx
                .run_checked(
                    "systemctl",
                    &[if snapshot.active { "start" } else { "stop" }, "firewalld"],
                )
                .map(|_| ()),
        };
        return Err(SecurityError::ApplyFailedRolledBack(format!(
            "{e}; state restored"
        )));
    }
    let now_status = firewall_status_with(ctx);
    if now_status.active != enabled {
        let _ = match backend {
            Backend::Ufw => {
                if snapshot.active {
                    ctx.run_checked("ufw", &["--force", "enable"]).map(|_| ())
                } else {
                    ctx.run_checked("ufw", &["--force", "disable"]).map(|_| ())
                }
            }
            Backend::Firewalld => ctx
                .run_checked(
                    "systemctl",
                    &[if snapshot.active { "start" } else { "stop" }, "firewalld"],
                )
                .map(|_| ()),
        };
        return Err(SecurityError::ApplyFailedRolledBack(
            "firewall enabled state did not match desired after command; state restored".into(),
        ));
    }
    Ok(serde_json::json!({
        "status": now_status,
        "snapshot": snapshot_path,
        "changed": snapshot.active != enabled,
        "ts": now_ms()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_rules_and_rejects_bad_input() {
        let r = normalize_rule(&FirewallRule {
            action: "Allow".into(),
            protocol: "TCP".into(),
            port: Some("22".into()),
            source: Some("10.0.0.5".into()),
            interface: Some("eth0".into()),
            comment: Some("ssh".into()),
        })
        .unwrap();
        assert_eq!(r.action, "allow");
        assert_eq!(r.protocol, "tcp");
        assert_eq!(r.port.as_deref(), Some("22"));
        assert_eq!(r.source.as_deref(), Some("10.0.0.5/32"));
        assert!(
            normalize_rule(&FirewallRule {
                action: "allow".into(),
                protocol: "icmp".into(),
                port: None,
                source: None,
                interface: None,
                comment: None,
            })
            .is_err()
        );
        assert!(
            normalize_rule(&FirewallRule {
                action: "allow".into(),
                protocol: "tcp".into(),
                port: Some("70000".into()),
                source: None,
                interface: None,
                comment: None,
            })
            .is_err()
        );
        assert!(
            normalize_rule(&FirewallRule {
                action: "allow".into(),
                protocol: "tcp".into(),
                port: Some("22".into()),
                source: Some("999.1.1.1/24".into()),
                interface: None,
                comment: None,
            })
            .is_err()
        );
        assert!(normalize_port(Some("8000:8010")).unwrap().as_deref() == Some("8000:8010"));
        assert!(normalize_port(Some("8010:8000")).is_err());
        assert!(parse_spec(&serde_json::json!({"default_inbound":"deny","rules":[{"action":"allow","protocol":"tcp","port":"22"}],"evil":1})).is_err());
    }

    #[test]
    fn parses_ufw_and_firewalld_status() {
        let ufw = "Status: active\nLogging: on (low)\nDefault: deny (incoming), allow (outgoing), disabled (routed)\nNew profiles: skip\n\nTo                         Action      From\n--                         ------      ----\n22/tcp                     ALLOW IN    Anywhere\n443/tcp                    ALLOW IN    10.0.0.0/8\n8080:8090/udp              DENY IN     Anywhere on eth0\n";
        assert!(ufw.lines().any(|l| l.contains("Status: active")));
        let rules = parse_ufw_rules(ufw);
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].port.as_deref(), Some("22"));
        assert_eq!(rules[0].protocol, "tcp");
        assert_eq!(rules[1].source.as_deref(), Some("10.0.0.0/8"));
        assert_eq!(rules[2].port.as_deref(), Some("8080:8090"));
        assert_eq!(rules[2].interface.as_deref(), Some("eth0"));
        assert_eq!(parse_default_line(ufw), "deny");

        let rich = "rule family=\"ipv4\" source address=\"10.0.0.0/24\" port port=\"22\" protocol=\"tcp\" accept";
        let r = parse_firewalld_rich(rich).unwrap();
        assert_eq!(r.action, "allow");
        assert_eq!(r.protocol, "tcp");
        assert_eq!(r.port.as_deref(), Some("22"));
        assert_eq!(r.source.as_deref(), Some("10.0.0.0/24"));
        let line = firewalld_rule_line(&FirewallRule {
            action: "deny".into(),
            protocol: "udp".into(),
            port: Some("8000:8010".into()),
            source: None,
            interface: None,
            comment: None,
        });
        assert!(line.contains("port port=\"8000-8010\""));
        assert!(line.ends_with("drop"));
    }
}
