//! Fixed-path log query helpers exposed via Agent `logs.*` RPC methods.
use crate::AppState;
use rspanel_core::logging::{list_archives, prune_archives, read_gzip_limited, read_tail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

type RpcResult = Result<Value, (i32, String, String)>;

fn invalid(msg: impl Into<String>) -> (i32, String, String) {
    (-32602, "invalid_argument".into(), msg.into())
}
fn not_found(msg: impl Into<String>) -> (i32, String, String) {
    (-32004, "not_found".into(), msg.into())
}
fn failed(msg: impl Into<String>) -> (i32, String, String) {
    (-32000, "operation_failed".into(), msg.into())
}

fn param_u64(params: &Value, key: &str, default: u64, min: u64, max: u64) -> u64 {
    params
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(min, max)
}

fn param_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn panel_root(state: &AppState) -> PathBuf {
    Path::new(&state.config.log.dir)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/var/log/rspanel"))
}

fn valid_panel_source(source: &str) -> bool {
    matches!(source, "server" | "agent" | "ctl")
}

fn panel_paths(
    state: &AppState,
    source: &str,
) -> Result<(PathBuf, PathBuf), (i32, String, String)> {
    if !valid_panel_source(source) {
        return Err(invalid("source must be server, agent or ctl"));
    }
    let dir = panel_root(state).join(source);
    Ok((dir.join(format!("{source}.log")), dir.join("archive")))
}

fn filter_lines(
    lines: Vec<String>,
    q: Option<&str>,
    level: Option<&str>,
    max_lines: usize,
) -> (Vec<String>, bool) {
    let needle = q.map(|s| s.to_ascii_lowercase());
    let level_needle = level.map(|s| format!("\"level\":\"{}\"", s.to_ascii_lowercase()));
    let mut out: Vec<String> = lines
        .into_iter()
        .filter(|line| {
            if let Some(n) = &needle
                && !line.to_ascii_lowercase().contains(n)
            {
                return false;
            }
            if let Some(l) = &level_needle
                && !line.to_ascii_lowercase().contains(l)
            {
                return false;
            }
            true
        })
        .collect();
    let mut truncated = false;
    if out.len() > max_lines {
        out = out.split_off(out.len() - max_lines);
        truncated = true;
    }
    (out, truncated)
}

fn query_panel(state: &AppState, params: &Value) -> RpcResult {
    let source = param_str(params, "source").unwrap_or("server");
    let (file, _archive) = panel_paths(state, source)?;
    let lines = param_u64(params, "lines", 200, 1, 2000) as usize;
    let q = param_str(params, "q");
    let level = param_str(params, "level");
    if !file.exists() {
        return Ok(
            json!({ "source": source, "lines": [], "truncated": false, "message": "log file not found" }),
        );
    }
    let (raw, mut truncated) = read_tail(&file, lines * 4, 2 * 1024 * 1024)
        .map_err(|e| failed(format!("read log failed: {e}")))?;
    let (filtered, cut) = filter_lines(raw, q, level, lines);
    truncated = truncated || cut;
    Ok(json!({ "source": source, "lines": filtered, "truncated": truncated }))
}

fn archives_panel(state: &AppState, params: &Value) -> RpcResult {
    let source = param_str(params, "source").unwrap_or("server");
    let (_file, archive_dir) = panel_paths(state, source)?;
    let archives =
        list_archives(&archive_dir).map_err(|e| failed(format!("list archives failed: {e}")))?;
    Ok(json!({
        "source": source,
        "archives": archives.iter().map(|a| json!({"name": a.name, "size": a.size, "mtime_ms": a.mtime_ms})).collect::<Vec<_>>()
    }))
}

fn valid_archive_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 180
        && name.ends_with(".log.gz")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn archive_download(state: &AppState, params: &Value) -> RpcResult {
    let source = param_str(params, "source").unwrap_or("server");
    let name = param_str(params, "name").ok_or_else(|| invalid("missing archive name"))?;
    let (_file, archive_dir) = panel_paths(state, source)?;
    if !valid_archive_name(name) {
        return Err(invalid("invalid archive name"));
    }
    let path = archive_dir.join(name);
    if !path.exists() {
        return Err(not_found("archive not found"));
    }
    let data = read_gzip_limited(&path, 10 * 1024 * 1024)
        .map_err(|e| failed(format!("read archive failed: {e}")))?;
    Ok(json!({
        "source": source,
        "name": name,
        "content": String::from_utf8_lossy(&data),
        "size": data.len()
    }))
}

fn prune_panel(state: &AppState, params: &Value) -> RpcResult {
    let source = param_str(params, "source").unwrap_or("server");
    let (_file, archive_dir) = panel_paths(state, source)?;
    let days = param_u64(
        params,
        "older_than_days",
        state.config.log.retention_days,
        0,
        3650,
    );
    let max_bytes = param_u64(
        params,
        "max_bytes",
        state.config.log.archive_max_mb.saturating_mul(1024 * 1024),
        0,
        u64::MAX / 2,
    );
    prune_archives(&archive_dir, days, max_bytes)
        .map_err(|e| failed(format!("prune archives failed: {e}")))?;
    Ok(json!({ "source": source, "ok": true }))
}

fn valid_unit(unit: &str) -> bool {
    !unit.is_empty()
        && unit.len() <= 128
        && !unit.starts_with('-')
        && unit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '-' | ':'))
}

fn unit_query(_state: &AppState, params: &Value) -> RpcResult {
    let unit = param_str(params, "unit").ok_or_else(|| invalid("missing unit"))?;
    if !valid_unit(unit) {
        return Err(invalid("invalid unit name"));
    }
    if !rspanel_pkg::command_exists("journalctl") {
        return Err((
            -32012,
            "dependency_missing".into(),
            "journalctl not found".into(),
        ));
    }
    let lines = param_u64(params, "lines", 200, 1, 2000);
    let mut cmd = Command::new("journalctl");
    cmd.args([
        "-u",
        unit,
        "-n",
        &lines.to_string(),
        "--no-pager",
        "-o",
        "short-iso",
    ]);
    let out = cmd
        .output()
        .map_err(|e| failed(format!("journalctl failed: {e}")))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(failed(if msg.is_empty() {
            "journalctl command failed".into()
        } else {
            msg
        }));
    }
    let raw: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    let q = param_str(params, "q");
    let (filtered, truncated) = filter_lines(raw, q, None, lines as usize);
    Ok(json!({ "unit": unit, "lines": filtered, "truncated": truncated }))
}

fn site_query(state: &AppState, params: &Value) -> RpcResult {
    let site = param_str(params, "site_name").ok_or_else(|| invalid("missing site_name"))?;
    let kind = param_str(params, "kind").unwrap_or("access");
    if !matches!(kind, "access" | "error") {
        return Err(invalid("kind must be access or error"));
    }
    if site.is_empty()
        || site.len() > 100
        || !site
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(invalid("invalid site_name"));
    }
    let safe = site.replace(
        |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
        "_",
    );
    let log_dir = if rspanel_pkg::command_exists("openresty") {
        "/usr/local/openresty/nginx/logs"
    } else {
        "/var/log/nginx"
    };
    let path = Path::new(log_dir).join(format!("rspanel-{safe}-{kind}.log"));
    if !path.exists() {
        return Ok(json!({
            "site_name": site,
            "kind": kind,
            "path": path.to_string_lossy(),
            "lines": [],
            "truncated": false,
            "message": "site log file not found (managed log path may not have been generated yet)"
        }));
    }
    let _ = state;
    let lines = param_u64(params, "lines", 200, 1, 2000) as usize;
    let q = param_str(params, "q");
    let (raw, mut truncated) = read_tail(&path, lines * 4, 2 * 1024 * 1024)
        .map_err(|e| failed(format!("read site log failed: {e}")))?;
    let (filtered, cut) = filter_lines(raw, q, None, lines);
    truncated = truncated || cut;
    Ok(json!({
        "site_name": site,
        "kind": kind,
        "path": path.to_string_lossy(),
        "lines": filtered,
        "truncated": truncated
    }))
}

fn valid_container_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn container_query(_state: &AppState, params: &Value) -> RpcResult {
    let id = param_str(params, "id").ok_or_else(|| invalid("missing container id"))?;
    if !valid_container_id(id) {
        return Err(invalid("invalid container id/name"));
    }
    if !rspanel_pkg::command_exists("docker") {
        return Err((
            -32012,
            "dependency_missing".into(),
            "docker is not installed".into(),
        ));
    }
    let tail = param_u64(params, "tail", 200, 1, 2000);
    let timestamps = params
        .get("timestamps")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut cmd = Command::new("docker");
    cmd.arg("logs").arg("--tail").arg(tail.to_string());
    if timestamps {
        cmd.arg("--timestamps");
    }
    cmd.arg(id);
    let out = cmd
        .output()
        .map_err(|e| failed(format!("docker logs failed: {e}")))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if msg.to_ascii_lowercase().contains("no such container") {
            return Err(not_found("container not found"));
        }
        return Err(failed(if msg.is_empty() {
            "docker logs failed".into()
        } else {
            msg
        }));
    }
    let mut raw: Vec<String> = Vec::new();
    for part in [&out.stdout, &out.stderr] {
        for line in String::from_utf8_lossy(part).lines() {
            raw.push(line.to_string());
        }
    }
    let q = param_str(params, "q");
    let (filtered, truncated) = filter_lines(raw, q, None, tail as usize);
    Ok(json!({ "id": id, "lines": filtered, "truncated": truncated }))
}

/// Handle `logs.*` RPC methods; returns None if method is not a logs method.
pub fn handle(state: &AppState, method: &str, params: &Value) -> Option<RpcResult> {
    let res = match method {
        "logs.panel.query" => query_panel(state, params),
        "logs.panel.archives" => archives_panel(state, params),
        "logs.panel.archive_download" => archive_download(state, params),
        "logs.panel.prune" => prune_panel(state, params),
        "logs.unit.query" => unit_query(state, params),
        "logs.site.query" => site_query(state, params),
        "logs.container.query" => container_query(state, params),
        _ => return None,
    };
    Some(res)
}
