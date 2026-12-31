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
    subcommand: Option<String>,
    options: std::collections::HashMap<String, String>,
}

fn parse_args() -> Args {
    let mut config = PathBuf::from("/etc/rspanel/server.toml");
    let mut command = None;
    let mut subcommand = None;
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
            } else if matches!(rest, "yes" | "y" | "force" | "restore-config") {
                options.insert(rest.to_string(), "true".to_string());
            } else if let Some(v) = it.next() {
                options.insert(rest.to_string(), v);
            } else {
                options.insert(rest.to_string(), "true".to_string());
            }
        } else if command.is_none() {
            command = Some(a);
        } else if command.as_deref() == Some("plugin") && subcommand.is_none() {
            subcommand = Some(a);
        }
    }
    Args {
        config,
        command,
        subcommand,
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

fn restore_backup_archive(
    file: &Path,
    config_path: &Path,
    restore_config: bool,
    force: bool,
) -> Result<()> {
    use flate2::read::GzDecoder;
    use std::io::Read;
    let config = load_server_config(config_path).context("load server config")?;
    let Some(db_url) = config.database.url.strip_prefix("sqlite://") else {
        bail!("restore-backup currently supports the SQLite metadata backend only");
    };
    let db_path = PathBuf::from(db_url.split('?').next().unwrap_or(db_url));
    if !force {
        let active = std::process::Command::new("systemctl")
            .args(["is-active", "--quiet", "rspanel-server"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if active {
            bail!("rspanel-server is running; stop it first or pass --force");
        }
    }
    let bytes = std::fs::read(file).with_context(|| format!("read archive {}", file.display()))?;
    let decoder = GzDecoder::new(std::io::Cursor::new(bytes));
    let mut archive = tar::Archive::new(decoder);
    let mut manifest: Option<Vec<u8>> = None;
    let mut db: Option<Vec<u8>> = None;
    let mut cfg: Option<Vec<u8>> = None;
    for entry in archive.entries().context("read backup archive")? {
        let mut entry = entry.context("read backup entry")?;
        let path = entry
            .path()
            .context("archive path")?
            .to_string_lossy()
            .to_string();
        let limit = match path.as_str() {
            "manifest.json" => 1024 * 1024u64,
            "server/rspanel.db" => 1024 * 1024 * 1024u64,
            "config/server.toml" => 512 * 1024u64,
            other => bail!("unexpected file in backup archive: {other}"),
        };
        let mut buf = Vec::new();
        entry.by_ref().take(limit + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > limit {
            bail!("backup entry exceeds size limit: {path}");
        }
        match path.as_str() {
            "manifest.json" => manifest = Some(buf),
            "server/rspanel.db" => db = Some(buf),
            "config/server.toml" => cfg = Some(buf),
            _ => {}
        }
    }
    let manifest = manifest.ok_or_else(|| anyhow!("backup manifest.json missing"))?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest)?;
    if manifest.get("format").and_then(|v| v.as_str()) != Some("rspanel-panel-backup") {
        bail!("unsupported backup format");
    }
    if manifest.get("format_version").and_then(|v| v.as_u64()) != Some(1) {
        bail!("unsupported backup format_version");
    }
    let db = db.ok_or_else(|| anyhow!("backup server/rspanel.db missing"))?;
    if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    if db_path.exists() {
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
        let backup_path = db_path.with_extension(format!(
            "{}.bak-{stamp}",
            db_path.extension().and_then(|e| e.to_str()).unwrap_or("db")
        ));
        std::fs::copy(&db_path, &backup_path)
            .with_context(|| format!("backup current database to {}", backup_path.display()))?;
        println!("Previous database saved to {}", backup_path.display());
    }
    let tmp_db = db_path.with_extension("restore.tmp");
    std::fs::write(&tmp_db, &db)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_db, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp_db, &db_path)?;
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", db_path.display()));
    }
    fix_sqlite_ownership(&config);
    if restore_config {
        let cfg = cfg.ok_or_else(|| anyhow!("backup config/server.toml missing"))?;
        let tmp_cfg = config_path.with_extension("restore.tmp");
        std::fs::write(&tmp_cfg, cfg)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp_cfg, std::fs::Permissions::from_mode(0o640));
        }
        std::fs::rename(&tmp_cfg, config_path)?;
        println!("Restored config to {}", config_path.display());
    }
    println!("Restored database to {}", db_path.display());
    println!("Restart rspanel-server (and optionally rspanel-agent) to use the restored data.");
    Ok(())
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
        Some("restore-backup") => {
            let file = args
                .options
                .get("file")
                .ok_or_else(|| anyhow!("restore-backup requires --file <archive.tar.gz>"))?;
            let restore_config = args.options.contains_key("restore-config");
            let force = args.options.contains_key("force");
            let yes = args.options.contains_key("yes") || args.options.contains_key("y");
            if !yes {
                bail!("restore-backup is destructive; pass --yes to confirm");
            }
            restore_backup_archive(Path::new(file), &args.config, restore_config, force)?;
            log_ctl(
                "restore-backup",
                serde_json::json!({"file": file, "restore_config": restore_config}),
            );
            Ok(())
        }
        Some("plugin") => match args.subcommand.as_deref() {
            Some("pack") => {
                let dir = PathBuf::from(
                    args.options
                        .get("dir")
                        .ok_or_else(|| anyhow!("plugin pack requires --dir <directory>"))?,
                );
                let out =
                    PathBuf::from(args.options.get("out").ok_or_else(|| {
                        anyhow!("plugin pack requires --out <file.rspanel-plugin>")
                    })?);
                let key = args
                    .options
                    .get("key")
                    .map(PathBuf::from)
                    .map(|p| {
                        let bytes = std::fs::read(&p)
                            .with_context(|| format!("read signing key {}", p.display()))?;
                        rspanel_plugin::package::parse_signing_key_bytes(&bytes)
                            .map_err(|e| anyhow!(e.to_string()))
                    })
                    .transpose()?;
                let size =
                    rspanel_plugin::package::pack_directory_to_file(&dir, &out, key.as_ref())
                        .map_err(|e| anyhow!(e.to_string()))?;
                println!("packed {} ({} bytes)", out.display(), size);
                Ok(())
            }
            Some("verify") => {
                let package = PathBuf::from(
                    args.options
                        .get("package")
                        .ok_or_else(|| anyhow!("plugin verify requires --package <file>"))?,
                );
                let bytes = std::fs::read(&package)
                    .with_context(|| format!("read package {}", package.display()))?;
                let mut keys = Vec::new();
                if let Some(list) = args.options.get("trusted-key") {
                    for item in list.split(',').filter(|s| !s.trim().is_empty()) {
                        let p = PathBuf::from(item.trim());
                        keys.push(
                            rspanel_plugin::package::load_verifying_key_file(&p)
                                .map_err(|e| anyhow!(e.to_string()))?,
                        );
                    }
                }
                let pkg = rspanel_plugin::package::unpack_package(
                    &bytes,
                    &keys,
                    &rspanel_plugin::package::PackageLimits::default(),
                )
                .map_err(|e| anyhow!(e.to_string()))?;
                println!("id: {}", pkg.manifest.id);
                println!("name: {}", pkg.manifest.name);
                println!("version: {}", pkg.manifest.version);
                println!("abi: {}", pkg.manifest.abi);
                println!("package_hash: {}", pkg.package_hash);
                println!("signature_status: {:?}", pkg.signature_status);
                println!("permissions: {}", pkg.manifest.permissions.join(", "));
                println!("files: {}", pkg.files.len());
                Ok(())
            }
            Some("keygen") => {
                use rand::RngCore;
                let dir = PathBuf::from(
                    args.options
                        .get("out-dir")
                        .ok_or_else(|| anyhow!("plugin keygen requires --out-dir <directory>"))?,
                );
                let name = args
                    .options
                    .get("name")
                    .cloned()
                    .unwrap_or_else(|| "plugin-signing".into());
                std::fs::create_dir_all(&dir)?;
                let mut seed = [0u8; 32];
                rand::thread_rng().fill_bytes(&mut seed);
                let signing = rspanel_plugin::package::signing_key_from_seed(seed);
                let priv_path = dir.join(format!("{name}.key"));
                let pub_path = dir.join(format!("{name}.pub"));
                std::fs::write(&priv_path, format!("{}\n", hex::encode(seed)))?;
                std::fs::write(
                    &pub_path,
                    format!("{}\n", hex::encode(signing.verifying_key().to_bytes())),
                )?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        &priv_path,
                        std::fs::Permissions::from_mode(0o600),
                    );
                    let _ =
                        std::fs::set_permissions(&pub_path, std::fs::Permissions::from_mode(0o644));
                }
                println!("private key: {} (0600)", priv_path.display());
                println!("public key: {} (0644)", pub_path.display());
                Ok(())
            }
            other => {
                eprintln!("unknown plugin subcommand: {}", other.unwrap_or("(none)"));
                eprintln!(
                    "Usage: rspanel-ctl plugin <pack --dir DIR --out FILE [--key KEY]|verify --package FILE [--trusted-key PUB]|keygen --out-dir DIR [--name NAME]>"
                );
                std::process::exit(2);
            }
        },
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
                "Usage: rspanel-ctl [--config PATH] <setup-token|reset-admin --username NAME|restore-backup --file PATH --yes [--restore-config] [--force]|export-openapi --output PATH|doctor|version>"
            );
            std::process::exit(2);
        }
        None => {
            eprintln!(
                "Usage: rspanel-ctl [--config PATH] <setup-token|reset-admin --username NAME|restore-backup --file PATH --yes [--restore-config] [--force]|export-openapi --output PATH|doctor|version>"
            );
            std::process::exit(2);
        }
    }
}

#[allow(dead_code)]
fn _unused_id() -> String {
    new_id()
}
