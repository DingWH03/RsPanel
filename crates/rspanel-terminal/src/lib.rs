//! PTY terminal sessions for the privileged agent.
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TerminalError {
    #[error("pty error: {0}")]
    Pty(String),
    #[error("invalid argument: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

const SHELL_WHITELIST: &[&str] = &[
    "/bin/bash",
    "/usr/bin/bash",
    "/bin/sh",
    "/usr/bin/sh",
    "/bin/dash",
    "/usr/bin/dash",
    "/bin/zsh",
    "/usr/bin/zsh",
    "/bin/fish",
    "/usr/bin/fish",
];

pub fn shell_whitelisted(path: &str, default_shell: Option<&str>) -> bool {
    if !path.starts_with('/') || path.len() > 256 || path.chars().any(|c| c.is_control()) {
        return false;
    }
    if SHELL_WHITELIST.contains(&path) {
        return true;
    }
    default_shell
        .filter(|d| !d.is_empty())
        .is_some_and(|d| d == path)
}

pub fn resolve_shell(
    requested: Option<&str>,
    default_shell: Option<&str>,
) -> Result<String, TerminalError> {
    let configured = default_shell.map(str::trim).filter(|s| !s.is_empty());
    let chosen = match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(req) => {
            if !shell_whitelisted(req, configured) {
                return Err(TerminalError::Invalid(format!(
                    "shell is not in the allowed whitelist: {req}"
                )));
            }
            req.to_string()
        }
        None => {
            if let Some(d) = configured {
                if !shell_whitelisted(d, Some(d)) {
                    return Err(TerminalError::Invalid(
                        "configured default_shell is not an absolute allowed shell".into(),
                    ));
                }
                d.to_string()
            } else if let Ok(env_shell) = std::env::var("SHELL")
                && SHELL_WHITELIST.contains(&env_shell.as_str())
                && Path::new(&env_shell).is_file()
            {
                env_shell
            } else {
                "/bin/sh".into()
            }
        }
    };
    let p = Path::new(&chosen);
    if !p.is_file() {
        return Err(TerminalError::NotFound(format!(
            "shell not found: {chosen}"
        )));
    }
    Ok(chosen)
}

pub fn resolve_cwd(cwd: Option<&str>) -> Result<String, TerminalError> {
    let default = if Path::new("/root").is_dir() {
        "/root".to_string()
    } else {
        "/".to_string()
    };
    let Some(raw) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default);
    };
    if raw.len() > 4096 || raw.contains('\0') || raw.chars().any(|c| c.is_control()) {
        return Err(TerminalError::Invalid("invalid cwd".into()));
    }
    if !raw.starts_with('/') {
        return Err(TerminalError::Invalid(
            "cwd must be an absolute path".into(),
        ));
    }
    let mut out = PathBuf::from("/");
    for comp in Path::new(raw).components() {
        match comp {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(TerminalError::Invalid("cwd escapes root".into()));
                }
            }
            Component::Normal(p) => out.push(p),
            Component::Prefix(_) => {
                return Err(TerminalError::Invalid("invalid cwd component".into()));
            }
        }
    }
    let s = out.to_string_lossy().to_string();
    if s == "/proc"
        || s.starts_with("/proc/")
        || s == "/sys"
        || s.starts_with("/sys/")
        || s == "/dev"
        || s.starts_with("/dev/")
    {
        return Err(TerminalError::Invalid(
            "cwd cannot be inside /proc, /sys or /dev".into(),
        ));
    }
    if !out.is_dir() {
        return Err(TerminalError::NotFound(format!(
            "cwd does not exist or is not a directory: {s}"
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&out)?;
        if meta.uid() != 0 {
            return Err(TerminalError::Invalid(
                "cwd must be owned by root for the root terminal".into(),
            ));
        }
        if meta.mode() & 0o022 != 0 {
            return Err(TerminalError::Invalid(
                "cwd must not be group/world writable".into(),
            ));
        }
    }
    Ok(s)
}

pub fn timeout_reason(
    created_at_ms: i64,
    last_activity_ms: i64,
    now_ms: i64,
    idle_ms: i64,
    max_ms: i64,
) -> Option<&'static str> {
    if max_ms > 0 && now_ms.saturating_sub(created_at_ms) >= max_ms {
        return Some("max_duration");
    }
    if idle_ms > 0 && now_ms.saturating_sub(last_activity_ms) >= idle_ms {
        return Some("idle_timeout");
    }
    None
}

pub struct Terminal {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    reader: Option<Box<dyn Read + Send>>,
    child: Box<dyn Child + Send + Sync>,
}

impl Terminal {
    pub fn spawn(
        shell: Option<&str>,
        cwd: Option<&str>,
        cols: u16,
        rows: u16,
    ) -> Result<Self, TerminalError> {
        Self::spawn_with_config(shell, None, cwd, cols, rows)
    }

    pub fn spawn_with_config(
        shell: Option<&str>,
        default_shell: Option<&str>,
        cwd: Option<&str>,
        cols: u16,
        rows: u16,
    ) -> Result<Self, TerminalError> {
        let shell_path = resolve_shell(shell, default_shell)?;
        let cwd_path = resolve_cwd(cwd)?;
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.clamp(2, 500),
                cols: cols.clamp(10, 500),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let mut cmd = CommandBuilder::new(&shell_path);
        cmd.cwd(&cwd_path);
        cmd.env_clear();
        cmd.env("TERM", "xterm-256color");
        cmd.env(
            "LANG",
            std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into()),
        );
        cmd.env("HOME", "/root");
        cmd.env("USER", "root");
        cmd.env("LOGNAME", "root");
        cmd.env("SHELL", &shell_path);
        cmd.env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        );
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        drop(pair.slave);
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let killer = child.clone_killer();
        Ok(Self {
            master: pair.master,
            writer,
            killer,
            reader: Some(reader),
            child,
        })
    }

    pub fn spawn_docker_exec(
        container_id: &str,
        shell: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Self, TerminalError> {
        if !rspanel_proto::container_contract::valid_container_ref(container_id) {
            return Err(TerminalError::Invalid("invalid container id/name".into()));
        }
        let shell = match shell.trim() {
            "" | "sh" | "/bin/sh" => "sh",
            "bash" | "/bin/bash" => "bash",
            other => {
                return Err(TerminalError::Invalid(format!(
                    "unsupported container shell: {other}"
                )));
            }
        };
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.clamp(2, 500),
                cols: cols.clamp(10, 500),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let mut cmd = CommandBuilder::new("docker");
        cmd.args(["exec", "-it", container_id, shell]);
        cmd.env_clear();
        cmd.env("TERM", "xterm-256color");
        cmd.env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        );
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| TerminalError::Pty(format!("failed to start docker exec: {e}")))?;
        drop(pair.slave);
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let killer = child.clone_killer();
        Ok(Self {
            master: pair.master,
            writer,
            killer,
            reader: Some(reader),
            child,
        })
    }

    pub fn take_reader(&mut self) -> Option<Box<dyn Read + Send>> {
        self.reader.take()
    }

    pub fn write(&mut self, data: &[u8]) -> Result<(), TerminalError> {
        self.writer.write_all(data)?;
        self.writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), TerminalError> {
        self.master
            .resize(PtySize {
                rows: rows.clamp(2, 500),
                cols: cols.clamp(10, 500),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| TerminalError::Pty(e.to_string()))
    }

    pub fn kill(&mut self) {
        let _ = self.killer.kill();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = self.child.try_wait();
        let _ = self.child.wait();
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spawn_and_kill_shell() {
        let mut t = Terminal::spawn(Some("/bin/sh"), Some("/"), 80, 24).unwrap();
        t.write(b"echo rspanel-ok\n").unwrap();
        t.resize(100, 30).unwrap();
        let _ = t.take_reader();
        t.kill();
    }

    #[test]
    fn validates_docker_exec_arguments() {
        assert!(Terminal::spawn_docker_exec("bad id;rm", "sh", 80, 24).is_err());
        assert!(Terminal::spawn_docker_exec("-evil", "sh", 80, 24).is_err());
        assert!(Terminal::spawn_docker_exec("abc", "/bin/zsh", 80, 24).is_err());
    }

    #[test]
    fn validates_shell_and_cwd_whitelists() {
        let default = resolve_shell(None, None).unwrap();
        assert!(SHELL_WHITELIST.contains(&default.as_str()));
        assert!(Path::new(&default).is_file());
        assert_eq!(resolve_shell(Some("/bin/sh"), None).unwrap(), "/bin/sh");
        assert!(resolve_shell(Some("/tmp/evil"), None).is_err());
        assert!(resolve_shell(Some("bash"), None).is_err());
        assert_eq!(
            resolve_shell(Some("/opt/custom-shell"), Some("/opt/custom-shell")).is_ok(),
            Path::new("/opt/custom-shell").is_file()
        );
        assert_eq!(resolve_cwd(Some("/")).unwrap(), "/");
        assert!(resolve_cwd(Some("relative")).is_err());
        assert!(resolve_cwd(Some("/proc/self/fd")).is_err());
        assert!(resolve_cwd(Some("/tmp/../etc")).unwrap().starts_with('/'));
        // /tmp is commonly world-writable and must be rejected for root shells.
        use std::os::unix::fs::MetadataExt;
        let tmp_writable = std::fs::metadata("/tmp").unwrap().mode() & 0o022 != 0;
        if tmp_writable {
            assert!(resolve_cwd(Some("/tmp")).is_err());
        }
        assert_eq!(timeout_reason(0, 0, 5_000, 10_000, 60_000), None);
        assert_eq!(
            timeout_reason(0, 0, 10_000, 10_000, 60_000),
            Some("idle_timeout")
        );
        assert_eq!(
            timeout_reason(0, 9_000, 60_000, 10_000, 60_000),
            Some("max_duration")
        );
    }
}
