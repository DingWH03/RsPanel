//! RsPanel administration CLI.
use anyhow::{Context, Result, anyhow, bail};
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use base64::Engine;
use rand::RngCore;
use rspanel_agent_client::AgentClient;
use rspanel_core::config::load_server_config;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_storage::Store;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

fn random_b64(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn hash_password(password: &str) -> Result<String> {
    let mut salt_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|e| anyhow!(e.to_string()))?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow!(e.to_string()))
}

struct Args {
    config: PathBuf,
    command: Option<String>,
    options: std::collections::HashMap<String, String>,
}

fn parse_args() -> Args {
    let mut config = PathBuf::from("/etc/rspanel/server.toml");
    let mut command = None;
    let mut options = std::collections::HashMap::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--config" {
            if let Some(v) = it.next() {
                config = PathBuf::from(v);
            }
        } else if let Some(rest) = a.strip_prefix("--") {
            if let Some((k, v)) = rest.split_once('=') {
                options.insert(k.to_string(), v.to_string());
            } else if let Some(v) = it.next() {
                options.insert(rest.to_string(), v);
            } else {
                options.insert(rest.to_string(), "true".to_string());
            }
        } else if command.is_none() {
            command = Some(a);
        }
    }
    Args {
        config,
        command,
        options,
    }
}

fn rspanel_user_ids() -> Option<(u32, u32)> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in text.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 4 && parts[0] == "rspanel" {
            let uid = parts[2].parse().ok()?;
            let gid = parts[3].parse().ok()?;
            return Some((uid, gid));
        }
    }
    None
}

/// When `rspanel-ctl` runs as root it may create/modify SQLite files inside
/// `/var/lib/rspanel/server` that the non-privileged `rspanel-server` user must own.
fn fix_sqlite_ownership(config: &rspanel_core::config::ServerConfig) {
    if let Some(rest) = config.database.url.strip_prefix("sqlite://") {
        let path_part = rest.split('?').next().unwrap_or(rest);
        let Some((uid, gid)) = rspanel_user_ids() else {
            return;
        };
        for suffix in ["", "-wal", "-shm"] {
            let candidate = format!("{path_part}{suffix}");
            let _ = std::os::unix::fs::chown(candidate, Some(uid), Some(gid));
        }
    }
}

fn log_ctl(action: &str, detail: serde_json::Value) {
    use std::io::Write;
    let dir =
        std::env::var("RSPANEL_CTL_LOG_DIR").unwrap_or_else(|_| "/var/log/rspanel/ctl".into());
    let Ok(store) =
        rspanel_core::logging::LogStore::new(&dir, "ctl", 20 * 1024 * 1024, 30, 128 * 1024 * 1024)
    else {
        return;
    };
    let mut w = store.writer();
    let line = serde_json::json!({
        "ts": rspanel_core::ids::now_ms(),
        "level": "INFO",
        "target": "rspanel-ctl",
        "action": action,
        "detail": detail,
        "message": format!("rspanel-ctl {action}")
    });
    let _ = writeln!(w, "{}", line);
}

async fn audit_ctl(
    store: &Store,
    action: &str,
    resource_type: &str,
    resource_id: Option<&str>,
    result: &str,
    detail: serde_json::Value,
) {
    let row = rspanel_storage::AuditRow {
        id: rspanel_core::ids::new_id(),
        ts: rspanel_core::ids::now_ms(),
        host_id: None,
        actor_type: "system".into(),
        actor_id: None,
        actor_name: "root".into(),
        action: action.into(),
        resource_type: Some(resource_type.into()),
        resource_id: resource_id.map(str::to_string),
        result: result.into(),
        error_code: None,
        source_ip: None,
        request_id: None,
        job_id: None,
        detail: Some(detail),
    };
    let _ = store.insert_audit(&row).await;
}

async fn open_store(args: &Args) -> Result<(rspanel_core::config::ServerConfig, Store)> {
    let config = load_server_config(&args.config).context("load server config")?;
    let store = Store::connect(&config.database.url, config.database.max_connections)
        .await
        .context("connect database")?;
    store.migrate().await.context("run database migrations")?;
    fix_sqlite_ownership(&config);
    Ok((config, store))
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args = parse_args();
    match args.command.as_deref() {
        Some("version") | Some("--version") => {
            println!("rspanel-ctl {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("export-openapi") => {
            let output = args
                .options
                .get("output")
                .cloned()
                .unwrap_or_else(|| "docs/api/openapi.json".into());
            let path = PathBuf::from(&output);
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            let doc = rspanel_proto::openapi_document();
            std::fs::write(&path, serde_json::to_vec_pretty(&doc)?)
                .with_context(|| format!("write {}", path.display()))?;
            println!("OpenAPI written to {}", path.display());
            Ok(())
        }
        Some("setup-token") => {
            let (config, store) = open_store(&args).await?;
            if store.count_users().await? > 0 {
                bail!("RsPanel is already initialized; use reset-admin to recover an account");
            }
            let token = random_b64(32);
            let now = now_ms();
            let ttl_ms = config
                .security
                .setup_token_ttl_hours
                .saturating_mul(3_600_000) as i64;
            let expires_at = now + ttl_ms;
            store
                .set_state("setup_token_hash", &sha256_hex(&token))
                .await?;
            store
                .set_state("setup_token_expires_at", &expires_at.to_string())
                .await?;
            store.delete_state("setup_token_used_at").await?;
            fix_sqlite_ownership(&config);
            let token_path = Path::new(&config.secrets.master_key_file)
                .parent()
                .unwrap_or(Path::new("."))
                .join("setup-token.json");
            if let Some(parent) = token_path.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            let doc =
                serde_json::json!({"token": token, "expires_at": expires_at, "created_at": now});
            std::fs::write(&token_path, serde_json::to_vec_pretty(&doc)?)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ =
                    std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600));
            }
            println!(
                "Setup token (valid until {}):",
                chrono::DateTime::from_timestamp_millis(expires_at)
                    .map(|d| d.to_rfc3339())
                    .unwrap_or_default()
            );
            println!("{token}");
            println!(
                "A copy was written to {} (mode 0600).",
                token_path.display()
            );
            audit_ctl(
                &store,
                "ctl.setup_token",
                "bootstrap",
                None,
                "success",
                serde_json::json!({"expires_at": expires_at}),
            )
            .await;
            fix_sqlite_ownership(&config);
            log_ctl("setup-token", serde_json::json!({"expires_at": expires_at}));
            Ok(())
        }
        Some("reset-admin") => {
            let (config, store) = open_store(&args).await?;
            let username = args
                .options
                .get("username")
                .cloned()
                .unwrap_or_else(|| "admin".into());
            let user = store
                .get_user_by_username(&username.to_lowercase())
                .await?
                .ok_or_else(|| anyhow!("user not found: {username}"))?;
            let password = format!("Rp!{}", random_b64(12));
            let hash = hash_password(&password)?;
            store.update_password(&user.id, &hash).await?;
            store.revoke_user_sessions(&user.id).await?;
            fix_sqlite_ownership(&config);
            audit_ctl(
                &store,
                "ctl.reset_admin",
                "user",
                Some(&user.id),
                "success",
                serde_json::json!({"username": user.username}),
            )
            .await;
            fix_sqlite_ownership(&config);
            log_ctl(
                "reset-admin",
                serde_json::json!({"username": user.username}),
            );
            println!("Password for {} has been reset:", user.username);
            println!("{password}");
            Ok(())
        }
        Some("doctor") => {
            let config = load_server_config(&args.config).context("load server config")?;
            let mut ok = true;
            println!("config: {} (ok)", args.config.display());
            let key_path = Path::new(&config.secrets.master_key_file);
            match std::fs::metadata(key_path) {
                Ok(m) if m.len() == 32 => {
                    println!("master key: {} (ok, mode {:o})", key_path.display(), {
                        use std::os::unix::fs::PermissionsExt;
                        m.permissions().mode() & 0o777
                    })
                }
                Ok(m) => {
                    println!(
                        "master key: {} INVALID size {}",
                        key_path.display(),
                        m.len()
                    );
                    ok = false;
                }
                Err(e) => {
                    println!("master key: {} MISSING ({e})", key_path.display());
                    ok = false;
                }
            }
            match Store::connect(&config.database.url, 1).await {
                Ok(store) => {
                    let ping = store.ping().await;
                    fix_sqlite_ownership(&config);
                    match ping {
                        Ok(()) => println!("database: {} (ok)", config.database.url),
                        Err(e) => {
                            println!("database: {} ERROR {e}", config.database.url);
                            ok = false;
                        }
                    }
                }
                Err(e) => {
                    println!("database: {} ERROR {e}", config.database.url);
                    ok = false;
                }
            }
            let client = AgentClient::new(&config.agent.socket, "local", 1500);
            match client.health().await {
                Ok(h) => println!(
                    "agent: {} ({} {}, protocol {})",
                    config.agent.socket, h.host_id, h.agent_version, h.protocol_version
                ),
                Err(e) => {
                    println!("agent: {} UNAVAILABLE ({e})", config.agent.socket);
                    ok = false;
                }
            }
            if !ok {
                bail!("doctor found problems");
            }
            println!("all checks passed");
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown command: {other}");
            eprintln!(
                "Usage: rspanel-ctl [--config PATH] <setup-token|reset-admin --username NAME|export-openapi --output PATH|doctor|version>"
            );
            std::process::exit(2);
        }
        None => {
            eprintln!(
                "Usage: rspanel-ctl [--config PATH] <setup-token|reset-admin --username NAME|export-openapi --output PATH|doctor|version>"
            );
            std::process::exit(2);
        }
    }
}

#[allow(dead_code)]
fn _unused_id() -> String {
    new_id()
}
