//! Docker engine adapter (containers / images / compose status).
pub mod stack;
use rspanel_proto::{ContainerStatusDto, ContainerSummary, ImageSummary};
use serde_json::Value;
use std::process::Command;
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
    if id.is_empty()
        || id.len() > 128
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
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
    run(&args)
}

pub fn pull_image(image: &str) -> Result<String> {
    if image.is_empty()
        || image.len() > 512
        || !image
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | ':' | '.' | '_' | '-' | '@'))
    {
        return Err(ContainerError::Invalid("invalid image reference".into()));
    }
    run(&["pull", image])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_action_and_id() {
        assert!(container_action("bad id;rm", "start").is_err());
        assert!(container_action("abc", "explode").is_err());
        assert!(pull_image("bad image name").is_err());
    }
}
