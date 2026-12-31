//! Docker engine adapter (containers / images / compose status).
pub mod stack;
use rspanel_proto::container_contract::{
    valid_container_ref, valid_image_ref, valid_log_size, valid_mirror_url, valid_registry,
    valid_resource_name,
};
use rspanel_proto::{ContainerStatusDto, ContainerSummary, ImageSummary};
use serde_json::Value;
use std::io::Write as _;
use std::process::{Command, Stdio};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ContainerError {
    #[error("dependency missing: {0}")]
    DependencyMissing(String),
    #[error("invalid argument: {0}")]
    Invalid(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("apply failed and rolled back: {0}")]
    ApplyFailedRolledBack(String),
    #[error("docker command failed: {0}")]
    Command(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, ContainerError>;

pub(crate) fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}
fn run(args: &[&str]) -> Result<String> {
    let out = Command::new("docker").args(args).output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(ContainerError::Command(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }
}

pub fn status(host_id: &str) -> ContainerStatusDto {
    let installed = command_exists("docker");
    if !installed {
        return ContainerStatusDto {
            host_id: host_id.into(),
            installed: false,
            running: false,
            version: None,
            compose_available: false,
            message: Some("docker CLI is not installed".into()),
        };
    }
    let version = run(&["--version"]).ok().map(|s| s.trim().to_string());
    let running = run(&["info", "--format", "{{.ServerVersion}}"]).is_ok();
    let compose = run(&["compose", "version"]).is_ok();
    ContainerStatusDto {
        host_id: host_id.into(),
        installed: true,
        running,
        version,
        compose_available: compose,
        message: if running {
            None
        } else {
            Some("docker daemon is not reachable".into())
        },
    }
}

pub fn list_containers() -> Result<Vec<ContainerSummary>> {
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    let out = run(&["ps", "-a", "--format", "{{json .}}"])?;
    let mut items = Vec::new();
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let id = s("ID");
        let name = s("Names");
        if id.is_empty() && name.is_empty() {
            continue;
        }
        items.push(ContainerSummary {
            id,
            name,
            image: s("Image"),
            state: s("State"),
            status: s("Status"),
            ports: s("Ports"),
        });
    }
    Ok(items)
}

pub fn list_images() -> Result<Vec<ImageSummary>> {
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    let out = run(&["images", "--format", "{{json .}}"])?;
    let mut items = Vec::new();
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        items.push(ImageSummary {
            id: s("ID").chars().take(12).collect(),
            repository: s("Repository"),
            tag: s("Tag"),
            size: s("Size"),
            created: s("CreatedSince"),
        });
    }
    Ok(items)
}

pub fn container_action(id: &str, action: &str) -> Result<String> {
    if !valid_container_ref(id) {
        return Err(ContainerError::Invalid("invalid container id/name".into()));
    }
    let (verb, extra): (&str, Vec<&str>) = match action {
        "start" => ("start", vec![]),
        "stop" => ("stop", vec![]),
        "restart" => ("restart", vec![]),
        "pause" => ("pause", vec![]),
        "unpause" => ("unpause", vec![]),
        "kill" => ("kill", vec!["SIGTERM"]),
        "remove" => ("rm", vec![]),
        _ => {
            return Err(ContainerError::Invalid(
                "unsupported container action".into(),
            ));
        }
    };
    let mut args = vec![verb];
    args.extend(extra);
    args.push(id);
    run_checked(&args)
}

pub fn pull_image(image: &str) -> Result<String> {
    if !valid_image_ref(image) {
        return Err(ContainerError::Invalid("invalid image reference".into()));
    }
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    run_checked(&["pull", image])
}

fn run_with_stdin(args: &[&str], input: &str) -> Result<String> {
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    let mut child = Command::new("docker")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(classify_docker_error(msg))
    }
}

fn classify_docker_error(msg: String) -> ContainerError {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("no such container")
        || lower.contains("no such image")
        || lower.contains("no such network")
        || lower.contains("no such volume")
        || lower.contains("no such object")
        || lower.contains("not found")
    {
        ContainerError::NotFound(msg)
    } else if lower.contains("conflict")
        || lower.contains("in use")
        || lower.contains("being used")
        || lower.contains("has dependent")
        || lower.contains("cannot be removed")
    {
        ContainerError::Conflict(msg)
    } else {
        ContainerError::Command(if msg.is_empty() {
            "docker command failed".into()
        } else {
            msg
        })
    }
}

fn run_checked(args: &[&str]) -> Result<String> {
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    match run(args) {
        Ok(s) => Ok(s),
        Err(ContainerError::Command(msg)) => Err(classify_docker_error(msg)),
        Err(e) => Err(e),
    }
}

pub fn container_stats(id: &str) -> Result<Value> {
    if !valid_container_ref(id) {
        return Err(ContainerError::Invalid("invalid container id/name".into()));
    }
    let out = run_checked(&["stats", "--no-stream", "--format", "{{json .}}", id])?;
    let line = out.lines().next().unwrap_or("").trim();
    let value: Value = serde_json::from_str(line)
        .map_err(|_| ContainerError::Command("unable to parse docker stats output".into()))?;
    let get = |k: &str| value.get(k).cloned().unwrap_or(Value::Null);
    Ok(serde_json::json!({
        "id": get("Container"),
        "name": get("Name"),
        "cpu_percent": get("CPUPerc"),
        "memory_usage": get("MemUsage"),
        "memory_percent": get("MemPerc"),
        "network_io": get("NetIO"),
        "block_io": get("BlockIO"),
        "pids": get("PIDs")
    }))
}

pub fn container_detail(id: &str) -> Result<Value> {
    if !valid_container_ref(id) {
        return Err(ContainerError::Invalid("invalid container id/name".into()));
    }
    let out = run_checked(&["inspect", "--format", "{{json .}}", id])?;
    let raw: Value = serde_json::from_str(out.lines().next().unwrap_or(""))
        .map_err(|_| ContainerError::Command("unable to parse docker inspect output".into()))?;
    let state = raw
        .get("State")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let config = raw
        .get("Config")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let mounts: Vec<Value> = raw
        .get("Mounts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|m| {
                    serde_json::json!({
                        "type": m.get("Type"),
                        "name": m.get("Name"),
                        "destination": m.get("Destination"),
                        "rw": m.get("RW")
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(serde_json::json!({
        "id": raw.get("Id").and_then(Value::as_str).map(|s| s.chars().take(12).collect::<String>()),
        "name": raw.get("Name").and_then(Value::as_str).map(|s| s.trim_start_matches('/').to_string()),
        "image": config.get("Image"),
        "created": raw.get("Created"),
        "platform": raw.get("Platform"),
        "state": {
            "status": state.get("Status"),
            "running": state.get("Running"),
            "paused": state.get("Paused"),
            "restarting": state.get("Restarting"),
            "oom_killed": state.get("OOMKilled"),
            "pid": state.get("Pid"),
            "exit_code": state.get("ExitCode"),
            "started_at": state.get("StartedAt"),
            "finished_at": state.get("FinishedAt")
        },
        "restart_count": raw.get("RestartCount"),
        "labels": config.get("Labels"),
        "mounts": mounts
    }))
}

pub fn remove_container(id: &str, force: bool) -> Result<String> {
    if !valid_container_ref(id) {
        return Err(ContainerError::Invalid("invalid container id/name".into()));
    }
    if force {
        run_checked(&["rm", "-f", id])
    } else {
        run_checked(&["rm", id])
    }
}

pub fn remove_image(image: &str, force: bool) -> Result<String> {
    if !valid_image_ref(image) {
        return Err(ContainerError::Invalid("invalid image reference".into()));
    }
    if force {
        run_checked(&["rmi", "-f", image])
    } else {
        run_checked(&["rmi", image])
    }
}

pub fn prune_images() -> Result<Value> {
    let out = run_checked(&["image", "prune", "-f"])?;
    Ok(serde_json::json!({ "output": out.trim() }))
}

pub fn valid_prune_kind(kind: &str) -> bool {
    rspanel_proto::system_contract::valid_prune_kind(kind)
}

/// Controlled Docker prune by category; never removes tagged images or volumes
/// referenced by containers (Docker prune semantics).
pub fn prune_docker(kind: &str) -> Result<Value> {
    let args: Vec<&str> = match kind {
        "containers" => vec!["container", "prune", "-f"],
        "images" => vec!["image", "prune", "-f"],
        "volumes" => vec!["volume", "prune", "-f"],
        "networks" => vec!["network", "prune", "-f"],
        _ => {
            return Err(ContainerError::Invalid(
                "prune kind must be containers, images, volumes or networks".into(),
            ));
        }
    };
    let out = run_checked(&args)?;
    Ok(serde_json::json!({
        "kind": kind,
        "output": out.trim().chars().take(4000).collect::<String>(),
        "ok": true
    }))
}

pub fn list_networks() -> Result<Vec<Value>> {
    let out = run_checked(&["network", "ls", "--format", "{{json .}}"])?;
    let mut items = Vec::new();
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let name = s("Name");
        items.push(serde_json::json!({
            "id": s("ID"),
            "name": name,
            "driver": s("Driver"),
            "scope": s("Scope"),
            "builtin": matches!(name.as_str(), "bridge" | "host" | "none")
        }));
    }
    Ok(items)
}

pub fn create_network(name: &str, driver: Option<&str>) -> Result<Value> {
    if !valid_resource_name(name) {
        return Err(ContainerError::Invalid("invalid network name".into()));
    }
    let driver = driver.unwrap_or("bridge");
    if !matches!(driver, "bridge" | "overlay" | "macvlan" | "ipvlan") {
        return Err(ContainerError::Invalid("unsupported network driver".into()));
    }
    let out = run_checked(&["network", "create", "--driver", driver, name])?;
    Ok(serde_json::json!({
        "name": name,
        "driver": driver,
        "id": out.trim(),
        "created": true
    }))
}

pub fn remove_network(id_or_name: &str) -> Result<Value> {
    if !valid_resource_name(id_or_name) {
        return Err(ContainerError::Invalid("invalid network name/id".into()));
    }
    let resolved = run_checked(&["network", "inspect", "--format", "{{.Name}}", id_or_name])?;
    let resolved = resolved.trim();
    if matches!(resolved, "bridge" | "host" | "none") {
        return Err(ContainerError::Conflict(
            "builtin network cannot be removed".into(),
        ));
    }
    run_checked(&["network", "rm", id_or_name])?;
    Ok(serde_json::json!({"name": id_or_name, "removed": true}))
}

pub fn list_volumes() -> Result<Vec<Value>> {
    let out = run_checked(&["volume", "ls", "--format", "{{json .}}"])?;
    let mut items = Vec::new();
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        items.push(serde_json::json!({
            "name": s("Name"),
            "driver": s("Driver"),
            "scope": s("Scope")
        }));
    }
    Ok(items)
}

pub fn create_volume(name: &str) -> Result<Value> {
    if !valid_resource_name(name) {
        return Err(ContainerError::Invalid("invalid volume name".into()));
    }
    let out = run_checked(&["volume", "create", name])?;
    Ok(serde_json::json!({"name": name, "output": out.trim(), "created": true}))
}

pub fn remove_volume(name: &str) -> Result<Value> {
    if !valid_resource_name(name) {
        return Err(ContainerError::Invalid("invalid volume name".into()));
    }
    run_checked(&["volume", "rm", name])?;
    Ok(serde_json::json!({"name": name, "removed": true}))
}

const DAEMON_CONFIG_PATH: &str = "/etc/docker/daemon.json";

fn merge_daemon_config(current: Value, patch: &Value) -> Result<Value> {
    let Some(patch_obj) = patch.as_object() else {
        return Err(ContainerError::Validation("patch must be an object".into()));
    };
    let allowed = [
        "registry_mirrors",
        "log_max_size",
        "log_max_file",
        "live_restore",
    ];
    for key in patch_obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ContainerError::Validation(format!(
                "unsupported daemon config option: {key}"
            )));
        }
    }
    let mut cfg = match current {
        Value::Null => serde_json::Map::new(),
        Value::Object(map) => map,
        _ => {
            return Err(ContainerError::Validation(
                "existing daemon.json must contain a JSON object".into(),
            ));
        }
    };
    if let Some(mirrors) = patch.get("registry_mirrors") {
        let arr = mirrors.as_array().ok_or_else(|| {
            ContainerError::Validation("registry_mirrors must be an array".into())
        })?;
        if arr.len() > 10 {
            return Err(ContainerError::Validation(
                "too many registry mirrors".into(),
            ));
        }
        let mut out = Vec::new();
        for m in arr {
            let s = m
                .as_str()
                .ok_or_else(|| ContainerError::Validation("mirror must be a string".into()))?
                .trim();
            if !valid_mirror_url(s) {
                return Err(ContainerError::Validation(format!(
                    "registry mirror must be an https:// URL: {s}"
                )));
            }
            out.push(Value::String(s.to_string()));
        }
        cfg.insert("registry-mirrors".into(), Value::Array(out));
    }
    let size = patch.get("log_max_size").and_then(Value::as_str);
    let count = patch.get("log_max_file").and_then(Value::as_u64);
    if size.is_some() || count.is_some() {
        if let Some(s) = size
            && !valid_log_size(s)
        {
            return Err(ContainerError::Validation(
                "log_max_size must be digits with optional k/m/g suffix".into(),
            ));
        }
        if let Some(c) = count
            && !(1..=100).contains(&c)
        {
            return Err(ContainerError::Validation(
                "log_max_file must be 1..100".into(),
            ));
        }
        let driver = cfg
            .get("log-driver")
            .and_then(Value::as_str)
            .unwrap_or("json-file");
        if driver != "json-file" {
            return Err(ContainerError::Validation(
                "log options only supported for json-file driver".into(),
            ));
        }
        cfg.insert("log-driver".into(), Value::String("json-file".into()));
        let opts = cfg
            .entry("log-opts".to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let Some(opts_obj) = opts.as_object_mut() else {
            return Err(ContainerError::Validation(
                "existing log-opts must be an object".into(),
            ));
        };
        if let Some(s) = size {
            opts_obj.insert("max-size".into(), Value::String(s.trim().to_string()));
        }
        if let Some(c) = count {
            opts_obj.insert("max-file".into(), Value::String(c.to_string()));
        }
    }
    if let Some(restore) = patch.get("live_restore") {
        let b = restore
            .as_bool()
            .ok_or_else(|| ContainerError::Validation("live_restore must be boolean".into()))?;
        cfg.insert("live-restore".into(), Value::Bool(b));
    }
    Ok(Value::Object(cfg))
}

fn public_daemon_config(config: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["log-driver", "log-opts", "registry-mirrors", "live-restore"] {
        if let Some(v) = config.get(key) {
            out.insert(key.to_string(), v.clone());
        }
    }
    Value::Object(out)
}

pub fn get_daemon_config() -> Result<Value> {
    let path = std::path::Path::new(DAEMON_CONFIG_PATH);
    let present = path.exists();
    let config: Value = if present {
        let raw = std::fs::read_to_string(path)?;
        serde_json::from_str(&raw)
            .map_err(|e| ContainerError::Validation(format!("invalid {}: {e}", path.display())))?
    } else {
        serde_json::json!({})
    };
    Ok(serde_json::json!({
        "present": present,
        "config": public_daemon_config(&config),
        "docker_installed": command_exists("docker")
    }))
}

pub fn apply_daemon_config(patch: &Value) -> Result<Value> {
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    let path = std::path::Path::new(DAEMON_CONFIG_PATH);
    let existed = path.exists();
    let current: Value = if existed {
        let raw = std::fs::read_to_string(path)?;
        serde_json::from_str(&raw)
            .map_err(|e| ContainerError::Validation(format!("invalid existing daemon.json: {e}")))?
    } else {
        serde_json::json!({})
    };
    let merged = merge_daemon_config(current, patch)?;
    let rendered = serde_json::to_vec_pretty(&merged)
        .map_err(|e| ContainerError::Validation(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let old_bytes = std::fs::read(path).ok();
    let backup_dir = std::path::Path::new("/var/lib/rspanel/agent/containers/backups");
    let mut backup_path = None;
    if let Some(bytes) = &old_bytes {
        std::fs::create_dir_all(backup_dir)?;
        let _ = std::fs::set_permissions(
            backup_dir,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let bp = backup_dir.join(format!("daemon-json-{now}.json"));
        std::fs::write(&bp, bytes)?;
        let _ = std::fs::set_permissions(&bp, std::os::unix::fs::PermissionsExt::from_mode(0o600));
        backup_path = Some(bp.to_string_lossy().to_string());
    }
    let mode = std::fs::metadata(path)
        .map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777)
        .unwrap_or(0o600);
    let tmp = path.with_file_name(format!(".daemon.json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, &rendered)?;
    let _ = std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(mode));
    std::fs::rename(&tmp, path)?;
    let restart = Command::new("systemctl")
        .args(["restart", "docker"])
        .output();
    let ok = restart.as_ref().is_ok_and(|o| o.status.success());
    if !ok {
        match old_bytes {
            Some(bytes) => {
                let _ = std::fs::write(path, bytes);
            }
            None => {
                let _ = std::fs::remove_file(path);
            }
        }
        let _ = Command::new("systemctl")
            .args(["restart", "docker"])
            .output();
        let detail = restart
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
            .unwrap_or_else(|| "systemctl restart docker failed".into());
        return Err(ContainerError::ApplyFailedRolledBack(format!(
            "docker restart failed, configuration restored: {detail}"
        )));
    }
    Ok(serde_json::json!({
        "config": public_daemon_config(&merged),
        "backup_created": backup_path.is_some(),
        "restarted": true
    }))
}

pub fn registry_login(registry: &str, username: &str, password: &str) -> Result<Value> {
    if !valid_registry(registry) {
        return Err(ContainerError::Invalid("invalid registry host".into()));
    }
    if username.is_empty()
        || username.len() > 256
        || username
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ContainerError::Invalid("invalid registry username".into()));
    }
    if password.is_empty()
        || password.len() > 512
        || password
            .chars()
            .any(|c| c == '\n' || c == '\r' || c == '\0' || c.is_control())
    {
        return Err(ContainerError::Invalid("invalid registry password".into()));
    }
    if !command_exists("docker") {
        return Err(ContainerError::DependencyMissing("docker".into()));
    }
    let out = run_with_stdin(
        &[
            "login",
            "--username",
            username,
            "--password-stdin",
            registry,
        ],
        password,
    )?;
    Ok(serde_json::json!({
        "registry": registry,
        "username": username,
        "ok": true,
        "message": out.trim()
    }))
}

pub fn registry_logout(registry: &str) -> Result<Value> {
    if !valid_registry(registry) {
        return Err(ContainerError::Invalid("invalid registry host".into()));
    }
    let out = run_checked(&["logout", registry])?;
    Ok(serde_json::json!({
        "registry": registry,
        "ok": true,
        "message": out.trim()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_action_and_id() {
        assert!(container_action("bad id;rm", "start").is_err());
        assert!(container_action("abc", "explode").is_err());
        assert!(pull_image("bad image name").is_err());
        assert!(pull_image("-evil").is_err());
        assert!(matches!(
            classify_docker_error("Error response from daemon: No such container: x".into()),
            ContainerError::NotFound(_)
        ));
        assert!(matches!(
            classify_docker_error("Error response from daemon: volume is in use".into()),
            ContainerError::Conflict(_)
        ));
        assert!(matches!(
            classify_docker_error("something else".into()),
            ContainerError::Command(_)
        ));
        assert!(valid_prune_kind("containers"));
        assert!(valid_prune_kind("volumes"));
        assert!(!valid_prune_kind("images_all"));
        assert!(prune_docker("bad").is_err());
        assert!(!valid_container_ref("-rm"));
        assert!(valid_resource_name("ok_name-1.2"));
        assert!(!valid_resource_name("../bad"));
        assert!(valid_registry("registry.example.com:5000"));
        assert!(!valid_registry("https://registry.example.com"));
    }

    #[test]
    fn validates_daemon_config_merge() {
        let merged = merge_daemon_config(
            serde_json::json!({"existing": true}),
            &serde_json::json!({
                "registry_mirrors": ["https://mirror.example.com"],
                "log_max_size": "20m",
                "log_max_file": 5,
                "live_restore": true
            }),
        )
        .unwrap();
        assert_eq!(merged["existing"], true);
        assert_eq!(merged["registry-mirrors"][0], "https://mirror.example.com");
        assert_eq!(merged["log-driver"], "json-file");
        assert_eq!(merged["log-opts"]["max-size"], "20m");
        assert_eq!(merged["log-opts"]["max-file"], "5");
        assert_eq!(merged["live-restore"], true);
        assert!(
            merge_daemon_config(serde_json::json!({}), &serde_json::json!({"evil": 1})).is_err()
        );
        assert!(
            merge_daemon_config(
                serde_json::json!({}),
                &serde_json::json!({"registry_mirrors":["http://x"]})
            )
            .is_err()
        );
        assert!(
            merge_daemon_config(
                serde_json::json!({}),
                &serde_json::json!({"log_max_file":500})
            )
            .is_err()
        );
        assert!(
            merge_daemon_config(
                serde_json::json!({"log-driver":"syslog"}),
                &serde_json::json!({"log_max_size":"10m"})
            )
            .is_err()
        );
    }
}
