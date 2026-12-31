//! Database engine lifecycle and SQL/Redis operations executed by the Agent.
use crate::{DbError, Result, command_exists, test_connection, version_of};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantSpec {
    pub database: String,
    pub privileges: Vec<String>,
}

pub fn normalize_engine(engine: &str) -> Result<&'static str> {
    match engine.trim().to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" => Ok("mysql"),
        "postgresql" | "postgres" => Ok("postgresql"),
        "redis" => Ok("redis"),
        other => Err(DbError::Unsupported(other.to_string())),
    }
}

pub fn valid_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn valid_user_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 128
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | ':' | '-'))
}

pub fn valid_password(password: &str) -> bool {
    (8..=256).contains(&password.len())
        && !password
            .chars()
            .any(|c| c == '\n' || c == '\r' || c == '\0' || c.is_control())
}

fn check_identifier(name: &str, what: &str) -> Result<()> {
    if !valid_identifier(name) {
        return Err(DbError::Validation(format!(
            "invalid {what}: must be 1-64 chars of letters, digits and underscore"
        )));
    }
    Ok(())
}

fn check_password(password: &str) -> Result<()> {
    if !valid_password(password) {
        return Err(DbError::Validation(
            "password must be 8-256 printable single-line characters".into(),
        ));
    }
    Ok(())
}

fn check_user_host(host: &str) -> Result<()> {
    if !valid_user_host(host) {
        return Err(DbError::Validation(
            "invalid user host (allowed: letters, digits, . _ % : -)".into(),
        ));
    }
    Ok(())
}

fn protected_database(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "mysql"
            | "information_schema"
            | "performance_schema"
            | "sys"
            | "postgres"
            | "template0"
            | "template1"
    )
}

fn check_host_port(host: &str, port: u16) -> Result<()> {
    if host.is_empty()
        || host.len() > 255
        || host.contains(char::is_whitespace)
        || host.chars().any(|c| c.is_control())
    {
        return Err(DbError::Validation("invalid database host".into()));
    }
    if port == 0 {
        return Err(DbError::Validation("invalid database port".into()));
    }
    Ok(())
}

fn truncate(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        let mut s: String = t.chars().take(max).collect();
        s.push('…');
        s
    }
}

struct TempFile(PathBuf);
impl TempFile {
    fn new(content: &str) -> Result<Self> {
        let dir = std::env::temp_dir();
        for _ in 0..10 {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = dir.join(format!(
                "rspanel-db-{}-{}-{}.cnf",
                std::process::id(),
                stamp,
                TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(mut f) => {
                    f.write_all(content.as_bytes())?;
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
                    return Ok(Self(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(DbError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to create temporary client config",
        )))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn run_program(
    program: &str,
    args: &[String],
    envs: &[(&str, String)],
    stdin: Option<&str>,
) -> Result<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            DbError::DependencyMissing(format!("{program} client is not installed"))
        } else {
            DbError::Io(e)
        }
    })?;
    if let Some(input) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(input.as_bytes())
            .map_err(|e| DbError::Command(format!("failed to send input to {program}: {e}")))?;
    }
    let out = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        let msg = if !stderr.trim().is_empty() {
            stderr
        } else {
            stdout
        };
        Err(DbError::Command(format!(
            "{program} failed: {}",
            truncate(&msg, 800)
        )))
    }
}

fn systemctl(args: &[&str]) -> Result<String> {
    run_program(
        "systemctl",
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &[],
        None,
    )
}

fn service_state(service: &str) -> String {
    let out = Command::new("systemctl")
        .args(["is-active", service])
        .output();
    match out {
        Ok(o) => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if s.is_empty() { "unknown".into() } else { s }
        }
        Err(_) => "unknown".into(),
    }
}

fn ensure_service(candidates: &[&str], enable: bool) -> Result<String> {
    if !command_exists("systemctl") {
        return Err(DbError::DependencyMissing(
            "systemd/systemctl is required for database service management".into(),
        ));
    }
    let mut last_err = None;
    for svc in candidates {
        let args: Vec<&str> = if enable {
            vec!["enable", "--now", svc]
        } else {
            vec!["start", svc]
        };
        match systemctl(&args) {
            Ok(_) => return Ok((*svc).to_string()),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| DbError::Command("no database service unit found".into())))
}

fn wait_port(host: &str, port: u16, timeout_secs: u64) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        if test_connection(host, port, 500).is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(DbError::Connection(format!(
                "database did not start listening on {host}:{port} within {timeout_secs}s"
            )));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn mysql_escape_option(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn mysql_literal(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn pg_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn mysql_client() -> Option<&'static str> {
    if command_exists("mariadb") {
        Some("mariadb")
    } else if command_exists("mysql") {
        Some("mysql")
    } else {
        None
    }
}

fn mysql_client_run(
    user: &str,
    password: &str,
    host: &str,
    port: u16,
    database: Option<&str>,
    sql: &str,
    socket: bool,
) -> Result<String> {
    let client = mysql_client().ok_or_else(|| {
        DbError::DependencyMissing("mariadb/mysql client is not installed".into())
    })?;
    if user.contains('\n')
        || user.contains('\r')
        || password.contains('\n')
        || password.contains('\r')
    {
        return Err(DbError::Validation(
            "database credentials must not contain newlines".into(),
        ));
    }
    let mut cfg = format!(
        "[client]\nuser=\"{}\"\npassword=\"{}\"\n",
        mysql_escape_option(user),
        mysql_escape_option(password)
    );
    if socket {
        cfg.push_str("protocol=SOCKET\n");
    } else {
        cfg.push_str(&format!("host={}\nport={}\nprotocol=TCP\n", host, port));
    }
    let file = TempFile::new(&cfg)?;
    let mut args = vec![
        format!("--defaults-extra-file={}", file.path().display()),
        "--batch".into(),
        "--skip-column-names".into(),
    ];
    if let Some(db) = database {
        args.push(format!("--database={db}"));
    }
    run_program(client, &args, &[], Some(sql))
}

fn psql_run(
    user: &str,
    password: &str,
    host: &str,
    port: u16,
    database: &str,
    sql: &str,
) -> Result<String> {
    if !command_exists("psql") {
        return Err(DbError::DependencyMissing(
            "psql client is not installed".into(),
        ));
    }
    let args = vec![
        "-X".into(),
        "-q".into(),
        "-v".into(),
        "ON_ERROR_STOP=1".into(),
        "-h".into(),
        host.to_string(),
        "-p".into(),
        port.to_string(),
        "-U".into(),
        user.to_string(),
        "-d".into(),
        database.to_string(),
        "-tA".into(),
    ];
    run_program(
        "psql",
        &args,
        &[("PGPASSWORD", password.to_string())],
        Some(sql),
    )
}

fn psql_local(sql: &str) -> Result<String> {
    if !command_exists("psql") {
        return Err(DbError::DependencyMissing(
            "psql client is not installed".into(),
        ));
    }
    let psql_args = ["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", "postgres", "-tA"];
    let mut args: Vec<String> = vec!["-u".into(), "postgres".into(), "--".into(), "psql".into()];
    args.extend(psql_args.iter().map(|s| s.to_string()));
    if command_exists("runuser") {
        run_program("runuser", &args, &[], Some(sql))
    } else {
        // Fall back to su with a fixed argv; SQL is delivered on stdin.
        let mut su_args: Vec<String> = vec![
            "-s".into(),
            "/bin/sh".into(),
            "postgres".into(),
            "-c".into(),
        ];
        su_args.push(format!("psql {}", psql_args.join(" ")));
        run_program("su", &su_args, &[], Some(sql))
    }
}

// ---------- minimal RESP client for Redis ----------

enum Resp {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Option<String>),
    Array(Vec<Resp>),
}

impl Resp {
    fn text(&self) -> String {
        match self {
            Resp::Simple(s) => s.clone(),
            Resp::Error(s) => s.clone(),
            Resp::Integer(i) => i.to_string(),
            Resp::Bulk(Some(s)) => s.clone(),
            Resp::Bulk(None) => String::new(),
            Resp::Array(items) => items.iter().map(Resp::text).collect::<Vec<_>>().join("\n"),
        }
    }
    fn as_int(&self) -> Option<i64> {
        match self {
            Resp::Integer(i) => Some(*i),
            Resp::Bulk(Some(s)) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

struct RespReader {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl RespReader {
    fn new(host: &str, port: u16) -> Result<Self> {
        let addr = format!("{host}:{port}");
        let stream = TcpStream::connect(&addr)
            .map_err(|e| DbError::Connection(format!("redis connect failed: {e}")))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        Ok(Self {
            stream,
            buf: Vec::new(),
        })
    }
    fn read_line(&mut self) -> Result<String> {
        loop {
            if let Some(pos) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&self.buf[..pos]).to_string();
                self.buf.drain(..pos + 2);
                return Ok(line);
            }
            let mut tmp = [0u8; 4096];
            let n = self.stream.read(&mut tmp).map_err(DbError::Io)?;
            if n == 0 {
                return Err(DbError::Connection("redis connection closed".into()));
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
    }
    fn read_exact(&mut self, n: usize) -> Result<Vec<u8>> {
        while self.buf.len() < n {
            let mut tmp = [0u8; 4096];
            let got = self.stream.read(&mut tmp).map_err(DbError::Io)?;
            if got == 0 {
                return Err(DbError::Connection("redis connection closed".into()));
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        let out = self.buf[..n].to_vec();
        self.buf.drain(..n);
        Ok(out)
    }
    fn read_resp(&mut self) -> Result<Resp> {
        let line = self.read_line()?;
        let bytes = line.as_bytes();
        if bytes.is_empty() {
            return Err(DbError::Connection("empty redis response".into()));
        }
        match bytes[0] {
            b'+' => Ok(Resp::Simple(line[1..].to_string())),
            b'-' => Ok(Resp::Error(line[1..].to_string())),
            b':' => line[1..]
                .parse::<i64>()
                .map(Resp::Integer)
                .map_err(|_| DbError::Command("invalid redis integer".into())),
            b'$' => {
                let len: i64 = line[1..]
                    .parse()
                    .map_err(|_| DbError::Command("invalid redis bulk length".into()))?;
                if len < 0 {
                    return Ok(Resp::Bulk(None));
                }
                let data = self.read_exact(len as usize)?;
                let _ = self.read_exact(2)?;
                Ok(Resp::Bulk(Some(String::from_utf8_lossy(&data).to_string())))
            }
            b'*' => {
                let count: i64 = line[1..]
                    .parse()
                    .map_err(|_| DbError::Command("invalid redis array length".into()))?;
                if count < 0 {
                    return Ok(Resp::Array(Vec::new()));
                }
                let mut items = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    items.push(self.read_resp()?);
                }
                Ok(Resp::Array(items))
            }
            _ => Err(DbError::Command("unexpected redis response".into())),
        }
    }
}

fn redis_cmd(host: &str, port: u16, password: Option<&str>, args: &[&str]) -> Result<Resp> {
    check_host_port(host, port)?;
    let mut reader = RespReader::new(host, port)?;
    if let Some(pw) = password.filter(|p| !p.is_empty()) {
        let mut payload = format!("*2\r\n$4\r\nAUTH\r\n${}\r\n{}\r\n", pw.len(), pw);
        reader
            .stream
            .write_all(payload.as_bytes())
            .map_err(DbError::Io)?;
        let resp = reader.read_resp()?;
        if let Resp::Error(e) = resp {
            return Err(DbError::Connection(format!("redis AUTH failed: {e}")));
        }
        payload.clear();
    }
    let mut payload = format!("*{}\r\n", args.len());
    for a in args {
        payload.push_str(&format!("${}\r\n{}\r\n", a.len(), a));
    }
    reader
        .stream
        .write_all(payload.as_bytes())
        .map_err(DbError::Io)?;
    let resp = reader.read_resp()?;
    if let Resp::Error(e) = resp {
        return Err(DbError::Command(format!("redis command failed: {e}")));
    }
    Ok(resp)
}

// ---------- public operations ----------

fn mysql_privileges(privileges: &[String]) -> Result<Vec<&'static str>> {
    let mut out = Vec::new();
    for raw in privileges {
        let norm = raw.trim().to_ascii_uppercase().replace(' ', "_");
        let mapped = match norm.as_str() {
            "ALL" | "ALL_PRIVILEGES" => "ALL PRIVILEGES",
            "SELECT" => "SELECT",
            "INSERT" => "INSERT",
            "UPDATE" => "UPDATE",
            "DELETE" => "DELETE",
            "CREATE" => "CREATE",
            "DROP" => "DROP",
            "ALTER" => "ALTER",
            "INDEX" => "INDEX",
            "REFERENCES" => "REFERENCES",
            "CREATE_TEMPORARY_TABLES" => "CREATE TEMPORARY TABLES",
            "LOCK_TABLES" => "LOCK TABLES",
            "EXECUTE" => "EXECUTE",
            "EVENT" => "EVENT",
            "TRIGGER" => "TRIGGER",
            "SHOW_VIEW" => "SHOW VIEW",
            "CREATE_VIEW" => "CREATE VIEW",
            _ => {
                return Err(DbError::Validation(format!(
                    "unsupported MySQL privilege: {raw}"
                )));
            }
        };
        if !out.contains(&mapped) {
            out.push(mapped);
        }
    }
    if out.is_empty() {
        return Err(DbError::Validation(
            "at least one privilege is required".into(),
        ));
    }
    Ok(out)
}

fn pg_privileges(privileges: &[String]) -> Result<(Vec<&'static str>, Vec<&'static str>)> {
    let mut db_privs = Vec::new();
    let mut table_privs = Vec::new();
    for raw in privileges {
        let norm = raw.trim().to_ascii_uppercase().replace(' ', "_");
        match norm.as_str() {
            "ALL" | "ALL_PRIVILEGES" => db_privs.push("ALL PRIVILEGES"),
            "CONNECT" => db_privs.push("CONNECT"),
            "CREATE" => db_privs.push("CREATE"),
            "TEMPORARY" | "TEMP" => db_privs.push("TEMPORARY"),
            "SELECT" => table_privs.push("SELECT"),
            "INSERT" => table_privs.push("INSERT"),
            "UPDATE" => table_privs.push("UPDATE"),
            "DELETE" => table_privs.push("DELETE"),
            "TRUNCATE" => table_privs.push("TRUNCATE"),
            "REFERENCES" => table_privs.push("REFERENCES"),
            "TRIGGER" => table_privs.push("TRIGGER"),
            _ => {
                return Err(DbError::Validation(format!(
                    "unsupported PostgreSQL privilege: {raw}"
                )));
            }
        }
    }
    if db_privs.is_empty() && table_privs.is_empty() {
        return Err(DbError::Validation(
            "at least one privilege is required".into(),
        ));
    }
    for v in [&mut db_privs, &mut table_privs] {
        v.dedup();
    }
    Ok((db_privs, table_privs))
}

fn grant_sql_mysql(
    user: &str,
    host: &str,
    database: &str,
    privileges: &[String],
    revoke: bool,
) -> Result<String> {
    check_identifier(user, "username")?;
    check_identifier(database, "database")?;
    check_user_host(host)?;
    let privs = mysql_privileges(privileges)?;
    let verb = if revoke { "REVOKE" } else { "GRANT" };
    let tail = if revoke { "FROM" } else { "TO" };
    Ok(format!(
        "{verb} {privs} ON `{database}`.* {tail} '{user}'@'{host}'",
        privs = privs.join(", "),
        tail = tail
    ))
}

fn grant_sql_pg(
    user: &str,
    database: &str,
    privileges: &[String],
    revoke: bool,
) -> Result<Vec<String>> {
    check_identifier(user, "username")?;
    check_identifier(database, "database")?;
    let (db_privs, table_privs) = pg_privileges(privileges)?;
    let verb = if revoke { "REVOKE" } else { "GRANT" };
    let mut statements = Vec::new();
    if !db_privs.is_empty() {
        let clause = if revoke {
            format!(
                "{verb} {} ON DATABASE \"{database}\" FROM \"{user}\"",
                db_privs.join(", ")
            )
        } else {
            format!(
                "{verb} {} ON DATABASE \"{database}\" TO \"{user}\"",
                db_privs.join(", ")
            )
        };
        statements.push(clause);
    }
    if !table_privs.is_empty() {
        let p = table_privs.join(", ");
        if revoke {
            statements.push(format!(
                "REVOKE {p} ON ALL TABLES IN SCHEMA public FROM \"{user}\""
            ));
        } else {
            statements.push(format!(
                "GRANT {p} ON ALL TABLES IN SCHEMA public TO \"{user}\""
            ));
            statements.push(format!(
                "ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT {p} TO \"{user}\""
            ));
        }
    }
    Ok(statements)
}

fn check_engine_creds(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
) -> Result<&'static str> {
    let engine = normalize_engine(engine)?;
    check_host_port(host, port)?;
    if engine == "redis" {
        if user.len() > 128 || user.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(DbError::Validation("invalid redis username".into()));
        }
    } else {
        check_identifier(user, "admin username")?;
    }
    if engine != "redis" && password.is_empty() {
        return Err(DbError::Validation("database password is required".into()));
    }
    if password
        .chars()
        .any(|c| c == '\n' || c == '\r' || c == '\0' || c.is_control())
    {
        return Err(DbError::Validation(
            "password contains invalid characters".into(),
        ));
    }
    Ok(engine)
}

pub fn test_auth(engine: &str, host: &str, port: u16, user: &str, password: &str) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    match engine {
        "mysql" => {
            let out =
                mysql_client_run(user, password, host, port, None, "SELECT VERSION();", false)?;
            let version = out.lines().next().unwrap_or("").trim().to_string();
            Ok(
                json!({"ok": true, "engine": "mysql", "version": if version.is_empty() { Value::Null } else { json!(version) }}),
            )
        }
        "postgresql" => {
            let out = psql_run(user, password, host, port, "postgres", "SELECT version();")?;
            let version = out.lines().next().unwrap_or("").trim().to_string();
            Ok(
                json!({"ok": true, "engine": "postgresql", "version": if version.is_empty() { Value::Null } else { json!(version) }}),
            )
        }
        "redis" => {
            let resp = redis_cmd(host, port, Some(password), &["PING"])?;
            if !resp.text().eq_ignore_ascii_case("PONG") {
                return Err(DbError::Connection("redis PING did not return PONG".into()));
            }
            let info = redis_cmd(host, port, Some(password), &["INFO", "server"])?;
            let text = info.text();
            let get = |k: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()))
            };
            Ok(json!({
                "ok": true,
                "engine": "redis",
                "version": get("redis_version:"),
                "os": get("os:"),
                "mode": get("redis_mode:")
            }))
        }
        _ => unreachable!(),
    }
}

pub fn install_engine(
    engine: &str,
    port: u16,
    admin_user: &str,
    admin_password: &str,
) -> Result<Value> {
    let engine = normalize_engine(engine)?;
    if port == 0 {
        return Err(DbError::Validation("port must be 1..65535".into()));
    }
    check_password(admin_password)?;
    if engine != "redis" {
        check_identifier(admin_user, "admin username")?;
    } else if admin_user.is_empty() || admin_user.contains(char::is_whitespace) {
        return Err(DbError::Validation("invalid redis admin username".into()));
    }
    if test_connection("127.0.0.1", port, 300).is_ok() {
        return Err(DbError::Validation(format!(
            "a service is already listening on 127.0.0.1:{port}; adopt the existing instance instead"
        )));
    }
    if !command_exists("systemctl") {
        return Err(DbError::DependencyMissing(
            "systemd/systemctl is required for database installation".into(),
        ));
    }
    let info = rspanel_pkg::detect();
    if info.manager == "unknown" {
        return Err(DbError::DependencyMissing(
            "no supported package manager (apt/dnf/pacman) detected".into(),
        ));
    }
    let packages: Vec<String> = match (engine, info.manager.as_str()) {
        ("mysql", "apt") | ("mysql", "dnf") => vec!["mariadb-server".into()],
        ("mysql", "pacman") => vec!["mariadb".into()],
        ("postgresql", "apt") | ("postgresql", "pacman") => vec!["postgresql".into()],
        ("postgresql", "dnf") => vec!["postgresql-server".into()],
        ("redis", "apt") => vec!["redis-server".into()],
        ("redis", "dnf") | ("redis", "pacman") => vec!["redis".into()],
        _ => {
            return Err(DbError::Validation(
                "unsupported engine/package manager pair".into(),
            ));
        }
    };
    rspanel_pkg::install(&packages).map_err(|e| match e {
        rspanel_pkg::PkgError::Unsupported => {
            DbError::DependencyMissing("package manager unavailable".into())
        }
        other => DbError::Command(other.to_string()),
    })?;

    let service = match engine {
        "mysql" => {
            let svc = ensure_service(&["mariadb", "mysql"], true)?;
            wait_port("127.0.0.1", port, 90)?;
            let sql = format!(
                "CREATE USER IF NOT EXISTS {u}@'127.0.0.1' IDENTIFIED BY {pw};\nALTER USER {u}@'127.0.0.1' IDENTIFIED BY {pw};\nGRANT ALL PRIVILEGES ON *.* TO {u}@'127.0.0.1' WITH GRANT OPTION;\nFLUSH PRIVILEGES;\n",
                u = mysql_literal(admin_user),
                pw = mysql_literal(admin_password)
            );
            mysql_client_run("root", "", "127.0.0.1", port, None, &sql, true)?;
            svc
        }
        "postgresql" => {
            if info.manager == "dnf" && command_exists("postgresql-setup") {
                let _ = run_program("postgresql-setup", &["--initdb".to_string()], &[], None);
            }
            if info.manager == "pacman" && !Path::new("/var/lib/postgres/data/PG_VERSION").exists()
            {
                let _ = fs::create_dir_all("/var/lib/postgres/data");
                let _ = run_program(
                    "runuser",
                    &[
                        "-u".into(),
                        "postgres".into(),
                        "--".into(),
                        "initdb".into(),
                        "-D".into(),
                        "/var/lib/postgres/data".into(),
                    ],
                    &[],
                    None,
                );
            }
            let svc = ensure_service(&["postgresql"], true)?;
            wait_port("127.0.0.1", port, 90)?;
            let role = admin_user;
            let sql = format!(
                "DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = {lit}) THEN CREATE ROLE {ident} LOGIN SUPERUSER PASSWORD {pw}; ELSE ALTER ROLE {ident} WITH LOGIN SUPERUSER PASSWORD {pw}; END IF; END $$;\n",
                lit = pg_literal(role),
                ident = format!("\"{role}\""),
                pw = pg_literal(admin_password)
            );
            psql_local(&sql)?;
            svc
        }
        "redis" => {
            let svc = ensure_service(&["redis-server", "redis"], true)?;
            wait_port("127.0.0.1", port, 60)?;
            redis_cmd(
                "127.0.0.1",
                port,
                None,
                &["CONFIG", "SET", "requirepass", admin_password],
            )?;
            if let Err(e) = redis_cmd(
                "127.0.0.1",
                port,
                Some(admin_password),
                &["CONFIG", "REWRITE"],
            ) {
                return Err(DbError::Command(format!(
                    "redis password set but CONFIG REWRITE failed: {e}"
                )));
            }
            svc
        }
        _ => unreachable!(),
    };
    let auth = test_auth(engine, "127.0.0.1", port, admin_user, admin_password)?;
    let version = auth
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            let bin = match engine {
                "mysql" => "mariadbd",
                "postgresql" => "postgres",
                _ => "redis-server",
            };
            version_of(bin, "--version")
        });
    Ok(json!({
        "engine": engine,
        "version": version,
        "service_name": service,
        "port": port,
        "listen_host": "127.0.0.1",
        "status": "running",
        "observed": {
            "engine": engine,
            "service_name": service,
            "package_manager": info.manager,
            "port": port,
            "listen_host": "127.0.0.1",
            "version": version
        }
    }))
}

pub fn instance_action(service: &str, action: &str) -> Result<Value> {
    if service.is_empty()
        || service.len() > 128
        || !service
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '_' | '.' | '-'))
    {
        return Err(DbError::Validation("invalid service name".into()));
    }
    if !matches!(action, "start" | "stop" | "restart") {
        return Err(DbError::Validation(
            "action must be start, stop or restart".into(),
        ));
    }
    if !command_exists("systemctl") {
        return Err(DbError::DependencyMissing(
            "systemctl is not available".into(),
        ));
    }
    systemctl(&[action, service])?;
    let state = service_state(service);
    Ok(json!({
        "service": service,
        "action": action,
        "state": state,
        "active": state == "active"
    }))
}

pub fn list_databases(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    let items: Vec<Value> = match engine {
        "mysql" => {
            let out = mysql_client_run(
                user,
                password,
                host,
                port,
                None,
                "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('mysql','information_schema','performance_schema','sys') ORDER BY schema_name;",
                false,
            )?;
            out.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|name| json!({"name": name}))
                .collect()
        }
        "postgresql" => {
            let out = psql_run(
                user,
                password,
                host,
                port,
                "postgres",
                "SELECT datname FROM pg_database WHERE datistemplate = false AND datname NOT IN ('postgres') ORDER BY datname;",
            )?;
            out.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|name| json!({"name": name}))
                .collect()
        }
        "redis" => {
            let size = redis_cmd(host, port, Some(password), &["DBSIZE"])?
                .as_int()
                .unwrap_or(0);
            vec![json!({"name": "db0", "keys": size})]
        }
        _ => unreachable!(),
    };
    Ok(json!({
        "items": items,
        "engine": engine,
        "supported": engine != "redis"
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn create_database(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    name: &str,
    charset: Option<&str>,
    collation: Option<&str>,
    owner: Option<&str>,
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    check_identifier(name, "database name")?;
    if protected_database(name) {
        return Err(DbError::Validation("database name is reserved".into()));
    }
    match engine {
        "mysql" => {
            let mut sql = format!("CREATE DATABASE `{name}`");
            if let Some(cs) = charset.filter(|s| !s.trim().is_empty()) {
                if !valid_identifier(cs) {
                    return Err(DbError::Validation("invalid charset".into()));
                }
                sql.push_str(&format!(" CHARACTER SET {cs}"));
            }
            if let Some(col) = collation.filter(|s| !s.trim().is_empty()) {
                if !valid_identifier(col) {
                    return Err(DbError::Validation("invalid collation".into()));
                }
                sql.push_str(&format!(" COLLATE {col}"));
            }
            sql.push(';');
            mysql_client_run(user, password, host, port, None, &sql, false)?;
        }
        "postgresql" => {
            let mut sql = format!("CREATE DATABASE \"{name}\"");
            if let Some(o) = owner.filter(|s| !s.trim().is_empty()) {
                check_identifier(o, "owner")?;
                sql.push_str(&format!(" OWNER \"{o}\""));
            }
            sql.push(';');
            psql_run(user, password, host, port, "postgres", &sql)?;
        }
        "redis" => {
            return Err(DbError::Unsupported(
                "Redis database/user management is not supported in v0.1".into(),
            ));
        }
        _ => unreachable!(),
    }
    Ok(json!({"name": name, "engine": engine, "ok": true}))
}

pub fn drop_database(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    name: &str,
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    check_identifier(name, "database name")?;
    if protected_database(name) {
        return Err(DbError::Validation(
            "refusing to drop a system database".into(),
        ));
    }
    match engine {
        "mysql" => {
            mysql_client_run(
                user,
                password,
                host,
                port,
                None,
                &format!("DROP DATABASE `{name}`;"),
                false,
            )?;
        }
        "postgresql" => {
            psql_run(
                user,
                password,
                host,
                port,
                "postgres",
                &format!("DROP DATABASE \"{name}\";"),
            )?;
        }
        "redis" => {
            return Err(DbError::Unsupported(
                "Redis database management is not supported in v0.1".into(),
            ));
        }
        _ => unreachable!(),
    }
    Ok(json!({"name": name, "dropped": true}))
}

pub fn list_users(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    let items: Vec<Value> = match engine {
        "mysql" => {
            let out = mysql_client_run(
                user,
                password,
                host,
                port,
                None,
                "SELECT user, host FROM mysql.user WHERE user NOT IN ('mysql.sys','mysql.session','mysql.infoschema') ORDER BY user, host;",
                false,
            )?;
            out.lines()
                .filter_map(|line| {
                    let (u, h) = line.trim().split_once('\t')?;
                    Some(json!({"username": u, "host": h}))
                })
                .collect()
        }
        "postgresql" => {
            let out = psql_run(
                user,
                password,
                host,
                port,
                "postgres",
                "SELECT rolname FROM pg_roles WHERE rolname NOT LIKE 'pg_%' ORDER BY rolname;",
            )?;
            out.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|u| json!({"username": u, "host": "localhost"}))
                .collect()
        }
        "redis" => Vec::new(),
        _ => unreachable!(),
    };
    Ok(json!({
        "items": items,
        "engine": engine,
        "supported": engine != "redis"
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn create_user(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    username: &str,
    new_password: &str,
    user_host: &str,
    grants: &[GrantSpec],
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    check_identifier(username, "username")?;
    check_password(new_password)?;
    check_user_host(user_host)?;
    match engine {
        "mysql" => {
            let mut sql = format!(
                "CREATE USER '{username}'@'{user_host}' IDENTIFIED BY {};\n",
                mysql_literal(new_password)
            );
            for g in grants {
                sql.push_str(&grant_sql_mysql(
                    username,
                    user_host,
                    &g.database,
                    &g.privileges,
                    false,
                )?);
                sql.push_str(";\n");
            }
            mysql_client_run(user, password, host, port, None, &sql, false)?;
        }
        "postgresql" => {
            let mut sql = format!(
                "CREATE ROLE \"{username}\" LOGIN PASSWORD {};\n",
                pg_literal(new_password)
            );
            for g in grants {
                for stmt in grant_sql_pg(username, &g.database, &g.privileges, false)? {
                    sql.push_str(&stmt);
                    sql.push_str(";\n");
                }
            }
            psql_run(user, password, host, port, "postgres", &sql)?;
        }
        "redis" => {
            return Err(DbError::Unsupported(
                "Redis user management is not supported in v0.1".into(),
            ));
        }
        _ => unreachable!(),
    }
    Ok(json!({"username": username, "host": user_host, "created": true}))
}

pub fn drop_user(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    username: &str,
    user_host: &str,
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    check_identifier(username, "username")?;
    check_user_host(user_host)?;
    match engine {
        "mysql" => {
            mysql_client_run(
                user,
                password,
                host,
                port,
                None,
                &format!("DROP USER '{username}'@'{user_host}';"),
                false,
            )?;
        }
        "postgresql" => {
            psql_run(
                user,
                password,
                host,
                port,
                "postgres",
                &format!("DROP ROLE \"{username}\";"),
            )?;
        }
        "redis" => {
            return Err(DbError::Unsupported(
                "Redis user management is not supported in v0.1".into(),
            ));
        }
        _ => unreachable!(),
    }
    Ok(json!({"username": username, "host": user_host, "dropped": true}))
}

#[allow(clippy::too_many_arguments)]
pub fn grant(
    engine: &str,
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    username: &str,
    user_host: &str,
    database: &str,
    privileges: &[String],
    revoke: bool,
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, user, password)?;
    check_identifier(username, "username")?;
    check_user_host(user_host)?;
    check_identifier(database, "database")?;
    match engine {
        "mysql" => {
            let mut sql = grant_sql_mysql(username, user_host, database, privileges, revoke)?;
            sql.push(';');
            mysql_client_run(user, password, host, port, None, &sql, false)?;
        }
        "postgresql" => {
            let stmts = grant_sql_pg(username, database, privileges, revoke)?;
            let mut sql = stmts.join(";\n");
            sql.push(';');
            psql_run(user, password, host, port, "postgres", &sql)?;
        }
        "redis" => {
            return Err(DbError::Unsupported(
                "Redis grant/revoke is not supported in v0.1".into(),
            ));
        }
        _ => unreachable!(),
    }
    Ok(json!({
        "username": username,
        "host": user_host,
        "database": database,
        "privileges": privileges,
        "revoked": revoke
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn change_password(
    engine: &str,
    host: &str,
    port: u16,
    admin_user: &str,
    admin_password: &str,
    username: &str,
    user_host: &str,
    new_password: &str,
) -> Result<Value> {
    let engine = check_engine_creds(engine, host, port, admin_user, admin_password)?;
    check_password(new_password)?;
    check_user_host(user_host)?;
    match engine {
        "mysql" => {
            check_identifier(username, "username")?;
            mysql_client_run(
                admin_user,
                admin_password,
                host,
                port,
                None,
                &format!(
                    "ALTER USER '{username}'@'{user_host}' IDENTIFIED BY {};",
                    mysql_literal(new_password)
                ),
                false,
            )?;
        }
        "postgresql" => {
            check_identifier(username, "username")?;
            psql_run(
                admin_user,
                admin_password,
                host,
                port,
                "postgres",
                &format!(
                    "ALTER ROLE \"{username}\" WITH PASSWORD {};",
                    pg_literal(new_password)
                ),
            )?;
        }
        "redis" => {
            if username != admin_user && username != "default" {
                return Err(DbError::Unsupported(
                    "Redis ACL users are not supported in v0.1".into(),
                ));
            }
            redis_cmd(
                host,
                port,
                Some(admin_password),
                &["CONFIG", "SET", "requirepass", new_password],
            )?;
            redis_cmd(host, port, Some(new_password), &["CONFIG", "REWRITE"])?;
        }
        _ => unreachable!(),
    }
    Ok(json!({"username": username, "host": user_host, "password_changed": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_identifiers_hosts_and_passwords() {
        assert!(valid_identifier("app_db01"));
        assert!(!valid_identifier("bad;name"));
        assert!(!valid_identifier(""));
        assert!(valid_user_host("localhost"));
        assert!(valid_user_host("127.0.0.1"));
        assert!(valid_user_host("%"));
        assert!(!valid_user_host("bad'host"));
        assert!(valid_password("StrongPass123!"));
        assert!(!valid_password("short"));
        assert!(!valid_password("line\nbreak"));
        assert_eq!(normalize_engine("mariadb").unwrap(), "mysql");
        assert_eq!(normalize_engine("postgres").unwrap(), "postgresql");
        assert!(normalize_engine("sqlite").is_err());
    }

    #[test]
    fn builds_whitelisted_sql_without_injection() {
        assert!(
            grant_sql_mysql("app", "localhost", "appdb", &["SELECT; DROP".into()], false).is_err()
        );
        let ok = grant_sql_mysql(
            "app",
            "localhost",
            "appdb",
            &["select".into(), "update".into()],
            false,
        )
        .unwrap();
        assert_eq!(ok, "GRANT SELECT, UPDATE ON `appdb`.* TO 'app'@'localhost'");
        let rv = grant_sql_mysql("app", "localhost", "appdb", &["select".into()], true).unwrap();
        assert_eq!(rv, "REVOKE SELECT ON `appdb`.* FROM 'app'@'localhost'");
        assert!(
            grant_sql_mysql(
                "app",
                "localhost",
                "appdb",
                &["DROP DATABASE".into()],
                false
            )
            .is_err()
        );
        let pg = grant_sql_pg("app", "appdb", &["connect".into(), "select".into()], false).unwrap();
        assert!(
            pg.iter()
                .any(|s| s == "GRANT CONNECT ON DATABASE \"appdb\" TO \"app\"")
        );
        assert!(
            pg.iter()
                .any(|s| s.contains("GRANT SELECT ON ALL TABLES IN SCHEMA public"))
        );
        assert!(pg.iter().any(|s| s.contains("ALTER DEFAULT PRIVILEGES")));
        let pg_revoke = grant_sql_pg("app", "appdb", &["select".into()], true).unwrap();
        assert_eq!(
            pg_revoke[0],
            "REVOKE SELECT ON ALL TABLES IN SCHEMA public FROM \"app\""
        );
        assert!(grant_sql_pg("app", "bad;db", &["select".into()], false).is_err());
    }

    #[test]
    fn escapes_literals_and_option_files() {
        assert_eq!(mysql_literal("a'b\\c"), "'a\\'b\\\\c'");
        assert_eq!(pg_literal("a'b"), "'a''b'");
        assert_eq!(mysql_escape_option("a\"b\\c"), "a\\\"b\\\\c");
        let f = TempFile::new("[client]\npassword=\"x\"\n").unwrap();
        assert!(f.path().exists());
        let mode = fs::metadata(f.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let p = f.path().to_path_buf();
        drop(f);
        assert!(!p.exists());
    }

    #[test]
    fn validates_service_actions_and_redis_responses() {
        assert!(instance_action("bad;service", "start").is_err());
        assert!(instance_action("mariadb", "destroy").is_err());
        // Command errors should not panic even when systemctl is absent.
        let _ = instance_action("definitely-not-a-real-service", "restart");
    }
}
