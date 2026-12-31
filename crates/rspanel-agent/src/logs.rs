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

fn encode_cursor(meta: &std::fs::Metadata, offset: u64) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", meta.ino(), offset)
}

fn follow_panel_file(
    file: &Path,
    cursor: Option<&str>,
    initial_lines: usize,
    max_bytes: usize,
) -> Result<Value, std::io::Error> {
    use std::io::{Read, Seek, SeekFrom};
    if !file.exists() {
        return Ok(json!({
            "lines": [],
            "cursor": null,
            "reset": false,
            "message": "log file not found"
        }));
    }
    let meta = std::fs::metadata(file)?;
    let Some(cursor) = cursor.filter(|c| !c.trim().is_empty()) else {
        let max_lines = initial_lines.clamp(1, 2000);
        let (lines, truncated) = read_tail(file, max_lines, 2 * 1024 * 1024)?;
        let cursor = encode_cursor(&meta, meta.len());
        return Ok(json!({
            "lines": lines,
            "cursor": cursor,
            "reset": false,
            "truncated": truncated
        }));
    };
    let (cur_ino, cur_off) = cursor
        .split_once(':')
        .and_then(|(i, o)| Some((i.parse::<u64>().ok()?, o.parse::<u64>().ok()?)))
        .unwrap_or((0, 0));
    use std::os::unix::fs::MetadataExt;
    let rotated = cur_ino != 0 && (meta.ino() != cur_ino || meta.len() < cur_off);
    let start = if rotated || cur_ino == 0 { 0 } else { cur_off };
    let mut file_handle = std::fs::File::open(file)?;
    file_handle.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; max_bytes];
    let n = file_handle.read(&mut buf)?;
    buf.truncate(n);
    if n == 0 {
        return Ok(json!({
            "lines": [],
            "cursor": encode_cursor(&meta, start),
            "reset": rotated
        }));
    }
    if let Some(pos) = buf.iter().rposition(|&b| b == b'\n') {
        let lines: Vec<String> = String::from_utf8_lossy(&buf[..pos])
            .lines()
            .map(str::to_string)
            .collect();
        let new_offset = start + pos as u64 + 1;
        Ok(json!({
            "lines": lines,
            "cursor": encode_cursor(&meta, new_offset),
            "reset": rotated
        }))
    } else if n >= max_bytes {
        let lines = vec![String::from_utf8_lossy(&buf).to_string()];
        Ok(json!({
            "lines": lines,
            "cursor": encode_cursor(&meta, start + n as u64),
            "reset": rotated
        }))
    } else {
        // Partial line; keep cursor so the full line is returned next poll.
        Ok(json!({
            "lines": [],
            "cursor": encode_cursor(&meta, start),
            "reset": rotated
        }))
    }
}

fn follow_panel(state: &AppState, params: &Value) -> RpcResult {
    let source = param_str(params, "source").unwrap_or("server");
    let (file, _archive) = panel_paths(state, source)?;
    let cursor = param_str(params, "cursor");
    let lines = param_u64(params, "lines", 200, 1, 2000) as usize;
    let mut value = follow_panel_file(&file, cursor, lines, 256 * 1024)
        .map_err(|e| failed(format!("follow log failed: {e}")))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("source".into(), json!(source));
    }
    Ok(value)
}

fn prune_site_logs_in(dirs: &[PathBuf], older_than_days: u64, now_ms: u64) -> (u64, u64) {
    let cutoff = if older_than_days == 0 {
        now_ms
    } else {
        now_ms.saturating_sub(older_than_days.saturating_mul(86_400_000))
    };
    let mut removed = 0u64;
    let mut bytes = 0u64;
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("rspanel-") || !name.contains(".log") || name.ends_with(".log") {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            if mtime_ms <= cutoff && std::fs::remove_file(&path).is_ok() {
                removed += 1;
                bytes += meta.len();
            }
        }
    }
    (removed, bytes)
}

fn prune_site_logs(_state: &AppState, params: &Value) -> RpcResult {
    let days = param_u64(params, "older_than_days", 14, 0, 3650);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let dirs = [
        PathBuf::from("/var/log/nginx"),
        PathBuf::from("/usr/local/openresty/nginx/logs"),
    ];
    let (removed, bytes) = prune_site_logs_in(&dirs, days, now);
    Ok(json!({
        "ok": true,
        "removed": removed,
        "bytes": bytes,
        "older_than_days": days
    }))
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
        "logs.panel.follow" => follow_panel(state, params),
        "logs.site.prune" => prune_site_logs(state, params),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn panel_follow_reads_incrementally_and_detects_rotation() {
        let dir =
            std::env::temp_dir().join(format!("rspanel-agent-log-follow-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("server.log");
        {
            let mut f = std::fs::File::create(&file).unwrap();
            writeln!(f, "line1").unwrap();
            writeln!(f, "line2").unwrap();
        }
        let first = follow_panel_file(&file, None, 10, 1024).unwrap();
        assert_eq!(first["lines"].as_array().unwrap().len(), 2);
        let cursor = first["cursor"].as_str().unwrap().to_string();
        {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            write!(f, "line3\npart").unwrap();
        }
        let second = follow_panel_file(&file, Some(&cursor), 10, 1024).unwrap();
        let lines: Vec<&str> = second["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(lines, vec!["line3"]);
        let cursor2 = second["cursor"].as_str().unwrap().to_string();
        {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            writeln!(f, "ial").unwrap();
        }
        let third = follow_panel_file(&file, Some(&cursor2), 10, 1024).unwrap();
        assert_eq!(third["lines"][0], "partial");
        let cursor3 = third["cursor"].as_str().unwrap().to_string();
        // Rotation: unlink + recreate produces a new inode and reset flag.
        std::fs::remove_file(&file).unwrap();
        {
            let mut f = std::fs::File::create(&file).unwrap();
            writeln!(f, "rotated").unwrap();
        }
        let fourth = follow_panel_file(&file, Some(&cursor3), 10, 1024).unwrap();
        assert_eq!(fourth["reset"], true);
        assert_eq!(fourth["lines"][0], "rotated");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_site_logs_only_removes_rotated_files() {
        let dir =
            std::env::temp_dir().join(format!("rspanel-agent-log-prune-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rspanel-site-access.log"), "active").unwrap();
        std::fs::write(dir.join("rspanel-site-access.log.1"), "old").unwrap();
        std::fs::write(dir.join("rspanel-site-access.log.2.gz"), "oldgz").unwrap();
        std::fs::write(dir.join("other.log.1"), "keep").unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let (removed, _) = prune_site_logs_in(std::slice::from_ref(&dir), 1, now);
        assert_eq!(removed, 0);
        let (removed, bytes) = prune_site_logs_in(std::slice::from_ref(&dir), 0, now);
        assert_eq!(removed, 2);
        assert!(bytes > 0);
        assert!(dir.join("rspanel-site-access.log").exists());
        assert!(dir.join("other.log.1").exists());
        assert!(!dir.join("rspanel-site-access.log.1").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
