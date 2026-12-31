//! Managed Compose stack lifecycle in the privileged agent.
use crate::{ContainerError, Result, command_exists};
use rspanel_stack::{sha256_prefixed, valid_stack_id, validate_compose};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path as StdPath;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn run_cmd(
    program: &str,
    args: &[String],
    cwd: Option<&StdPath>,
    timeout_secs: u64,
) -> Result<(bool, String, String)> {
    let mut cmd = if command_exists("timeout") {
        let mut c = Command::new("timeout");
        c.arg("--signal=TERM")
            .arg(format!("{timeout_secs}s"))
            .arg(program);
        c
    } else {
        Command::new(program)
    };
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ContainerError::DependencyMissing(program.to_string())
        } else {
            ContainerError::Io(e)
        }
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let code = out.status.code();
    if code == Some(124) || code == Some(137) {
        return Err(ContainerError::Command(format!(
            "{program} timed out after {timeout_secs}s"
        )));
    }
    Ok((out.status.success(), stdout, stderr))
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn cmd_error(action: &str, stdout: &str, stderr: &str) -> ContainerError {
    let detail = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    ContainerError::Command(format!(
        "{action} failed: {}",
        truncate(detail, 1200).if_empty("no output")
    ))
}

trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}
impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

fn ensure_compose() -> Result<()> {
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    let args = vec!["compose".to_string(), "version".to_string()];
    let (ok, _, stderr) = run_cmd("docker", &args, None, 15)?;
    if !ok {
        return Err(ContainerError::DependencyMissing(format!(
            "docker compose: {}",
            truncate(stderr.trim(), 300)
        )));
    }
    Ok(())
}

fn stack_dir(root: &str, stack_id: &str) -> Result<PathBuf> {
    if !valid_stack_id(stack_id) {
        return Err(ContainerError::Invalid("invalid stack id".into()));
    }
    let root = StdPath::new(root);
    if !root.is_absolute() {
        return Err(ContainerError::Invalid(
            "stacks root must be an absolute path".into(),
        ));
    }
    if !root.exists() {
        fs::create_dir_all(root)?;
        let _ = fs::set_permissions(root, fs::Permissions::from_mode(0o700));
    }
    let root_meta = fs::symlink_metadata(root)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(ContainerError::Invalid(
            "stacks root must be a real directory".into(),
        ));
    }
    let dir = root.join(stack_id);
    if dir.exists() {
        let m = fs::symlink_metadata(&dir)?;
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(ContainerError::Invalid(
                "stack directory must be a real directory".into(),
            ));
        }
    }
    Ok(dir)
}

fn valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn validate_env(env: &BTreeMap<String, String>) -> Result<()> {
    if env.len() > 128 {
        return Err(ContainerError::Invalid("too many env entries".into()));
    }
    for (k, v) in env {
        if !valid_env_key(k) {
            return Err(ContainerError::Invalid(format!("invalid env key '{k}'")));
        }
        if v.len() > 4096
            || v.chars()
                .any(|c| c == '\n' || c == '\r' || c == '\0' || c == '\'' || c.is_control())
        {
            return Err(ContainerError::Invalid(format!(
                "invalid env value for '{k}'"
            )));
        }
    }
    Ok(())
}

fn format_env(env: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (k, v) in env {
        out.push_str(k);
        out.push_str("='");
        out.push_str(v);
        out.push_str("'\n");
    }
    out
}

fn write_atomic(path: &StdPath, data: &[u8], mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| ContainerError::Invalid("invalid target path".into()))?;
    let tmp = parent.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::write(&tmp, data)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn compose_args(dir: &StdPath, stack_id: &str) -> Vec<String> {
    let compose = dir.join("compose.yaml");
    let env = dir.join(".env");
    let mut args = vec![
        "compose".into(),
        "-p".into(),
        format!("rp_{stack_id}"),
        "-f".into(),
        compose.to_string_lossy().to_string(),
        "--project-directory".into(),
        dir.to_string_lossy().to_string(),
    ];
    if env.exists() {
        args.push("--env-file".into());
        args.push(env.to_string_lossy().to_string());
    }
    args
}

fn run_compose(
    dir: &StdPath,
    stack_id: &str,
    sub: &[&str],
    timeout_secs: u64,
) -> Result<(bool, String, String)> {
    let mut args = compose_args(dir, stack_id);
    args.extend(sub.iter().map(|s| s.to_string()));
    run_cmd("docker", &args, Some(dir), timeout_secs)
}

fn compose_ok(
    dir: &StdPath,
    stack_id: &str,
    sub: &[&str],
    action: &str,
    timeout_secs: u64,
) -> Result<String> {
    let (ok, stdout, stderr) = run_compose(dir, stack_id, sub, timeout_secs)?;
    if ok {
        Ok(stdout)
    } else {
        Err(cmd_error(action, &stdout, &stderr))
    }
}

fn parse_ps_json(stdout: &str) -> Vec<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed)
    {
        return arr;
    }
    let mut out = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            out.push(v);
        }
    }
    out
}

fn container_summary(v: &Value) -> Value {
    let pick = |keys: &[&str]| -> Value {
        for k in keys {
            for path in [v.get(*k), v.get("Labels").and_then(|l| l.get(*k))]
                .into_iter()
                .flatten()
            {
                if !path.is_null() {
                    return path.clone();
                }
            }
        }
        Value::Null
    };
    json!({
        "name": pick(&["Name", "name"]),
        "service": pick(&["Service", "service"]),
        "state": pick(&["State", "state"]),
        "status": pick(&["Status", "status"]),
        "health": pick(&["Health", "health"]),
        "image": pick(&["Image", "image"]),
        "ports": pick(&["Publishers", "ports"])
    })
}

fn status_value(dir: &StdPath, stack_id: &str) -> Result<Value> {
    let compose_path = dir.join("compose.yaml");
    if !compose_path.exists() {
        return Ok(json!({
            "stack_id": stack_id,
            "exists": false,
            "state": "missing",
            "drifted": false,
            "compose_hash": null,
            "services": [],
            "containers": []
        }));
    }
    let compose_text = fs::read_to_string(&compose_path)?;
    let compose_hash = sha256_prefixed(compose_text.as_bytes());
    let recorded_hash = fs::read_to_string(dir.join("meta.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| {
            v.get("compose_hash")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let drifted = recorded_hash.as_deref().is_some_and(|h| h != compose_hash);
    let summary = validate_compose(&compose_text).ok();
    let services = summary.map(|s| s.services).unwrap_or_default();
    ensure_compose()?;
    let (ok, stdout, stderr) = run_compose(dir, stack_id, &["ps", "--format", "json"], 30)?;
    if !ok {
        return Err(cmd_error("docker compose ps", &stdout, &stderr));
    }
    let containers: Vec<Value> = parse_ps_json(&stdout)
        .iter()
        .map(container_summary)
        .collect();
    let state_names: Vec<String> = containers
        .iter()
        .filter_map(|c| {
            c.get("state")
                .and_then(Value::as_str)
                .map(|s| s.to_ascii_lowercase())
        })
        .collect();
    let state = if containers.is_empty() {
        "stopped"
    } else if state_names.iter().all(|s| s == "running") {
        "running"
    } else if state_names.iter().any(|s| s == "running") {
        "degraded"
    } else {
        "stopped"
    };
    let health = if state_names.iter().any(|s| s == "restarting" || s == "dead") {
        "unhealthy"
    } else if state == "running" {
        "healthy"
    } else {
        "unknown"
    };
    Ok(json!({
        "stack_id": stack_id,
        "exists": true,
        "state": state,
        "health_status": health,
        "drifted": drifted,
        "compose_hash": compose_hash,
        "recorded_hash": recorded_hash,
        "services": services,
        "containers": containers
    }))
}

fn backup_existing(dir: &StdPath, backup_dir: &StdPath) -> Result<bool> {
    let names = ["compose.yaml", ".env", "meta.json"];
    let existing: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| dir.join(n).exists())
        .collect();
    if existing.is_empty() {
        return Ok(false);
    }
    fs::create_dir_all(backup_dir)?;
    let _ = fs::set_permissions(backup_dir, fs::Permissions::from_mode(0o700));
    for name in existing {
        let src = dir.join(name);
        if fs::symlink_metadata(&src)?.file_type().is_symlink() {
            return Err(ContainerError::Invalid(format!(
                "managed file {name} must not be a symlink"
            )));
        }
        fs::copy(&src, backup_dir.join(name))?;
        let _ = fs::set_permissions(backup_dir.join(name), fs::Permissions::from_mode(0o600));
    }
    Ok(true)
}

fn restore_existing(dir: &StdPath, backup_dir: &StdPath, had_previous: bool) -> Result<()> {
    if had_previous {
        for name in ["compose.yaml", ".env", "meta.json"] {
            let src = backup_dir.join(name);
            let dst = dir.join(name);
            if src.exists() {
                fs::copy(&src, &dst)?;
                let mode = if name == "compose.yaml" { 0o640 } else { 0o600 };
                let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(mode));
            } else if dst.exists() {
                let _ = fs::remove_file(&dst);
            }
        }
    } else {
        for name in ["compose.yaml", ".env", "meta.json"] {
            let _ = fs::remove_file(dir.join(name));
        }
    }
    Ok(())
}

pub fn apply(
    root: &str,
    stack_id: &str,
    compose_yaml: &str,
    env: &BTreeMap<String, String>,
    primary_service: Option<&str>,
    template_meta: Option<Value>,
) -> Result<Value> {
    let summary =
        validate_compose(compose_yaml).map_err(|e| ContainerError::Validation(e.to_string()))?;
    if let Some(primary) = primary_service
        && !summary.services.iter().any(|s| s == primary)
    {
        return Err(ContainerError::Validation(format!(
            "primary_service '{primary}' not found in services"
        )));
    }
    validate_env(env)?;
    ensure_compose()?;
    let dir = stack_dir(root, stack_id)?;
    fs::create_dir_all(&dir)?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let had_previous = dir.join("compose.yaml").exists();
    let backup_dir = dir.join("backups").join(format!("ts-{}", now_ms()));
    let backup_created = backup_existing(&dir, &backup_dir)?;
    let compose_hash = sha256_prefixed(compose_yaml.as_bytes());
    write_atomic(&dir.join("compose.yaml"), compose_yaml.as_bytes(), 0o640)?;
    if env.is_empty() {
        let _ = fs::remove_file(dir.join(".env"));
    } else {
        write_atomic(&dir.join(".env"), format_env(env).as_bytes(), 0o600)?;
    }
    let meta = json!({
        "stack_id": stack_id,
        "compose_project": format!("rp_{stack_id}"),
        "compose_hash": compose_hash,
        "primary_service": primary_service,
        "services": summary.services,
        "updated_at": now_ms(),
        "template": template_meta
    });
    write_atomic(
        &dir.join("meta.json"),
        serde_json::to_vec_pretty(&meta)
            .unwrap_or_default()
            .as_slice(),
        0o600,
    )?;

    let result = (|| -> Result<Value> {
        let (ok, stdout, stderr) = run_compose(&dir, stack_id, &["config", "--quiet"], 60)?;
        if !ok {
            return Err(ContainerError::Validation(format!(
                "compose config validation failed: {}",
                truncate(stderr.trim(), 800)
            )));
        }
        let _ = (stdout, stderr);
        let (ok, stdout, stderr) = run_compose(&dir, stack_id, &["pull"], 900)?;
        if !ok {
            return Err(cmd_error("docker compose pull", &stdout, &stderr));
        }
        let (ok, stdout, stderr) =
            run_compose(&dir, stack_id, &["up", "-d", "--remove-orphans"], 900)?;
        if !ok {
            return Err(cmd_error("docker compose up", &stdout, &stderr));
        }
        let mut status = status_value(&dir, stack_id)?;
        if let Some(obj) = status.as_object_mut() {
            obj.insert("work_dir".into(), json!(dir.to_string_lossy()));
            obj.insert(
                "backup_path".into(),
                json!(if backup_created {
                    Some(backup_dir.to_string_lossy().to_string())
                } else {
                    None
                }),
            );
        }
        Ok(status)
    })();

    match result {
        Ok(v) => Ok(v),
        Err(err) => {
            let _ = restore_existing(&dir, &backup_dir, had_previous);
            if had_previous {
                // Best effort to bring the previous configuration back up.
                let _ = run_compose(&dir, stack_id, &["up", "-d", "--remove-orphans"], 300);
                let msg = match err {
                    ContainerError::Validation(m) => m,
                    other => format!("apply failed and previous version was restored: {other}"),
                };
                Err(ContainerError::ApplyFailedRolledBack(msg))
            } else {
                let _ = fs::remove_dir_all(&backup_dir);
                if dir.exists() {
                    let is_empty = fs::read_dir(&dir)
                        .map(|mut rd| rd.next().is_none())
                        .unwrap_or(false);
                    if is_empty {
                        let _ = fs::remove_dir(&dir);
                    }
                }
                Err(err)
            }
        }
    }
}

pub fn status(root: &str, stack_id: &str) -> Result<Value> {
    let dir = stack_dir(root, stack_id)?;
    status_value(&dir, stack_id)
}

pub fn list(root: &str) -> Result<Value> {
    let root_path = StdPath::new(root);
    if !root_path.exists() {
        return Ok(json!({ "items": [] }));
    }
    let meta = fs::symlink_metadata(root_path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(ContainerError::Invalid(
            "stacks root must be a real directory".into(),
        ));
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(root_path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if !valid_stack_id(&name) {
            continue;
        }
        let ft = entry.file_type()?;
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let dir = entry.path();
        if !dir.join("compose.yaml").exists() {
            continue;
        }
        let item = status_value(&dir, &name).unwrap_or_else(|e| {
            json!({
                "stack_id": name,
                "exists": true,
                "state": "unknown",
                "error": e.to_string()
            })
        });
        items.push(item);
    }
    Ok(json!({ "items": items }))
}

pub fn up(root: &str, stack_id: &str) -> Result<Value> {
    ensure_compose()?;
    let dir = stack_dir(root, stack_id)?;
    if !dir.join("compose.yaml").exists() {
        return Err(ContainerError::NotFound(format!(
            "stack {stack_id} is not deployed"
        )));
    }
    compose_ok(
        &dir,
        stack_id,
        &["up", "-d", "--remove-orphans"],
        "docker compose up",
        900,
    )?;
    status_value(&dir, stack_id)
}

pub fn restart(root: &str, stack_id: &str) -> Result<Value> {
    ensure_compose()?;
    let dir = stack_dir(root, stack_id)?;
    if !dir.join("compose.yaml").exists() {
        return Err(ContainerError::NotFound(format!(
            "stack {stack_id} is not deployed"
        )));
    }
    compose_ok(&dir, stack_id, &["restart"], "docker compose restart", 300)?;
    status_value(&dir, stack_id)
}

pub fn down(root: &str, stack_id: &str) -> Result<Value> {
    ensure_compose()?;
    let dir = stack_dir(root, stack_id)?;
    if !dir.join("compose.yaml").exists() {
        return Ok(json!({ "stack_id": stack_id, "state": "stopped", "note": "not deployed" }));
    }
    let _ = compose_ok(&dir, stack_id, &["down"], "docker compose down", 600)?;
    Ok(json!({ "stack_id": stack_id, "state": "stopped" }))
}

pub fn remove(root: &str, stack_id: &str, remove_volumes: bool) -> Result<Value> {
    let dir = stack_dir(root, stack_id)?;
    if !dir.exists() {
        return Ok(json!({
            "stack_id": stack_id,
            "removed": true,
            "volumes_removed": remove_volumes
        }));
    }
    if dir.join("compose.yaml").exists() {
        ensure_compose()?;
        if remove_volumes {
            let _ = compose_ok(
                &dir,
                stack_id,
                &["down", "-v", "--remove-orphans"],
                "docker compose down",
                600,
            )?;
        } else {
            let _ = compose_ok(&dir, stack_id, &["down"], "docker compose down", 600)?;
        }
    }
    if remove_volumes {
        fs::remove_dir_all(&dir)?;
    } else {
        for name in ["compose.yaml", ".env", "meta.json"] {
            let _ = fs::remove_file(dir.join(name));
        }
        let backups = dir.join("backups");
        if backups.exists() {
            let _ = fs::remove_dir_all(&backups);
        }
        let is_empty = fs::read_dir(&dir)
            .map(|mut rd| rd.next().is_none())
            .unwrap_or(false);
        if is_empty {
            let _ = fs::remove_dir(&dir);
        }
    }
    Ok(json!({
        "stack_id": stack_id,
        "removed": true,
        "volumes_removed": remove_volumes
    }))
}

pub fn logs(
    root: &str,
    stack_id: &str,
    service: Option<&str>,
    tail: usize,
    q: Option<&str>,
) -> Result<Value> {
    ensure_compose()?;
    let dir = stack_dir(root, stack_id)?;
    if !dir.join("compose.yaml").exists() {
        return Err(ContainerError::NotFound(format!(
            "stack {stack_id} is not deployed"
        )));
    }
    if let Some(svc) = service
        && (svc.is_empty()
            || svc.len() > 64
            || !svc
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
    {
        return Err(ContainerError::Invalid("invalid service name".into()));
    }
    let tail = tail.clamp(1, 2000);
    let tail_s = tail.to_string();
    let mut sub: Vec<&str> = vec!["logs", "--no-color", "--tail", &tail_s];
    if let Some(svc) = service.filter(|s| !s.is_empty()) {
        sub.push(svc);
    }
    let (ok, stdout, stderr) = run_compose(&dir, stack_id, &sub, 60)?;
    if !ok {
        return Err(cmd_error("docker compose logs", &stdout, &stderr));
    }
    let mut lines: Vec<String> = Vec::new();
    for part in [stdout, stderr] {
        for line in part.lines() {
            lines.push(line.to_string());
        }
    }
    let needle = q.map(|s| s.to_ascii_lowercase());
    let mut filtered: Vec<String> = lines
        .into_iter()
        .filter(|line| {
            needle
                .as_deref()
                .is_none_or(|n| line.to_ascii_lowercase().contains(n))
        })
        .collect();
    let truncated = filtered.len() > tail;
    if truncated {
        let start = filtered.len() - tail;
        filtered.drain(0..start);
    }
    Ok(json!({
        "stack_id": stack_id,
        "lines": filtered,
        "truncated": truncated
    }))
}

/// Validate a stack compose document without touching the host (used by tests/tools).
pub fn validate(compose_yaml: &str) -> Result<Value> {
    let summary =
        validate_compose(compose_yaml).map_err(|e| ContainerError::Validation(e.to_string()))?;
    let mut obj = Map::new();
    obj.insert("services".into(), json!(summary.services));
    Ok(Value::Object(obj))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_ids_and_env_without_touching_disk() {
        assert!(stack_dir("/tmp/rspanel-stack-test", "../escape").is_err());
        assert!(stack_dir("relative/root", "ok").is_err());
        let mut env = BTreeMap::new();
        env.insert("A".into(), "ok".into());
        assert!(validate_env(&env).is_ok());
        env.insert("A".into(), "bad\nvalue".into());
        assert!(validate_env(&env).is_err());
        env.insert("A".into(), "bad'value".into());
        assert!(validate_env(&env).is_err());
    }

    #[test]
    fn missing_stack_status_is_read_only_and_validates_compose() {
        let dir =
            std::env::temp_dir().join(format!("rspanel-stack-missing-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let status = status(dir.to_str().unwrap(), "doesnotexist").unwrap();
        assert_eq!(status["exists"], false);
        assert_eq!(status["state"], "missing");
        assert!(
            validate("services:\n  web:\n    image: nginx:1.25-alpine\n    privileged: true\n")
                .is_err()
        );
        assert!(validate("services:\n  web:\n    image: nginx:1.25-alpine\n").is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
