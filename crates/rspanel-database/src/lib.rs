//! Database engine capability detection, lifecycle and SQL/Redis operations.
pub mod ops;
use rspanel_proto::DatabaseCapabilityDto;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::process::Command;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("unsupported engine: {0}")]
    Unsupported(String),
    #[error("connection failed: {0}")]
    Connection(String),
    #[error("dependency missing: {0}")]
    DependencyMissing(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("command failed: {0}")]
    Command(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, DbError>;

pub(crate) fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}
pub(crate) fn version_of(bin: &str, arg: &str) -> Option<String> {
    if !command_exists(bin) {
        return None;
    }
    let out = Command::new(bin).arg(arg).output().ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
}

pub fn capabilities() -> Vec<DatabaseCapabilityDto> {
    let mysql_bin = if command_exists("mariadb") {
        Some("mariadb")
    } else if command_exists("mysql") {
        Some("mysql")
    } else {
        None
    };
    let mysql_server = if command_exists("mariadbd") || command_exists("mysqld") {
        Some("mariadb")
    } else {
        None
    };
    let mysql_installed = mysql_bin.is_some() || mysql_server.is_some();
    let mysql_version = mysql_bin
        .and_then(|b| version_of(b, "--version"))
        .or_else(|| mysql_server.and_then(|b| version_of(b, "--version")));
    let pg_client = if command_exists("psql") {
        Some("psql")
    } else {
        None
    };
    let pg_server = if command_exists("postgres") || command_exists("pg_ctlcluster") {
        Some("postgresql")
    } else {
        None
    };
    let pg_installed = pg_client.is_some() || pg_server.is_some();
    let pg_version = pg_client
        .and_then(|b| version_of(b, "--version"))
        .or_else(|| pg_server.and_then(|b| version_of(b, "--version")));
    let redis_installed = command_exists("redis-server") || command_exists("redis-cli");
    let redis_version = if command_exists("redis-server") {
        version_of("redis-server", "--version")
    } else {
        version_of("redis-cli", "--version")
    };
    vec![
        DatabaseCapabilityDto {
            engine: "mysql".into(),
            installed: mysql_installed,
            version: mysql_version,
            client: mysql_bin.map(String::from),
            service: Some("mariadb".into()),
        },
        DatabaseCapabilityDto {
            engine: "postgresql".into(),
            installed: pg_installed,
            version: pg_version,
            client: pg_client.map(String::from),
            service: Some("postgresql".into()),
        },
        DatabaseCapabilityDto {
            engine: "redis".into(),
            installed: redis_installed,
            version: redis_version,
            client: if command_exists("redis-cli") {
                Some("redis-cli".into())
            } else {
                None
            },
            service: Some("redis-server".into()),
        },
    ]
}

pub fn test_connection(host: &str, port: u16, timeout_ms: u64) -> Result<()> {
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(DbError::Connection("invalid host".into()));
    }
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| DbError::Connection(e.to_string()))?
        .collect();
    let timeout = Duration::from_millis(timeout_ms.clamp(100, 10_000));
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, timeout).is_ok() {
            return Ok(());
        }
    }
    Err(DbError::Connection(format!(
        "could not connect to {host}:{port}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caps_len() {
        let caps = capabilities();
        assert_eq!(caps.len(), 3);
        assert_eq!(caps[0].engine, "mysql");
    }
    #[test]
    fn test_connection_closed_port() {
        // port 1 on localhost should be refused quickly on Linux
        let err = test_connection("127.0.0.1", 1, 200).unwrap_err();
        assert!(matches!(err, DbError::Connection(_)));
    }
}
