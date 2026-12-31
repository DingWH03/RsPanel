//! Metadata storage for RsPanel. Uses sqlx Any drivers so SQLite (default),
//! PostgreSQL and MySQL can be selected through `[database].url`.
use rspanel_core::ids::now_ms;
use rspanel_core::permissions as perms;
use serde::{Deserialize, Serialize};
use sqlx::any::{AnyPoolOptions, install_default_drivers};
use sqlx::{AnyPool, Row};
use std::path::Path;
use std::sync::OnceLock;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported database backend: {0}")]
    Unsupported(String),
    #[error("invalid data: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, StorageError>;

fn init_drivers() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(install_default_drivers);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbKind {
    Sqlite,
    Postgres,
    MySql,
}

impl DbKind {
    fn from_url(url: &str) -> Result<Self> {
        if url.starts_with("sqlite:") {
            Ok(Self::Sqlite)
        } else if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            Ok(Self::Postgres)
        } else if url.starts_with("mysql://") {
            Ok(Self::MySql)
        } else {
            Err(StorageError::Unsupported(
                url.split(':').next().unwrap_or("").to_string(),
            ))
        }
    }
}

#[derive(Clone)]
pub struct Store {
    pool: AnyPool,
    kind: DbKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub password_hash: String,
    pub status: String,
    pub totp_enabled: bool,
    pub last_login_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub built_in: bool,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleBindingRow {
    pub role_id: String,
    pub role_name: String,
    pub scope_type: String,
    pub scope_id: String,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRow {
    pub id: String,
    pub user_id: String,
    pub csrf_hash: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
    pub idle_expires_at: i64,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiTokenRow {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub host_scope: serde_json::Value,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostRow {
    pub id: String,
    pub name: String,
    pub status: String,
    pub transport: String,
    pub os_info: Option<serde_json::Value>,
    pub agent_version: Option<String>,
    pub last_seen_at: Option<i64>,
    pub host_group_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretRow {
    pub id: String,
    pub kind: String,
    pub ciphertext: String,
    pub nonce: String,
    pub key_version: i64,
    pub aad: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessEventRow {
    pub id: String,
    pub ts: i64,
    pub host_id: String,
    pub kind: String,
    pub username: Option<String>,
    pub source_ip: Option<String>,
    pub source_port: Option<i64>,
    pub target: Option<String>,
    pub result: String,
    pub session_ref: Option<String>,
    pub request_id: Option<String>,
    pub detail: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricRollupRow {
    pub metric: String,
    pub dimension: String,
    pub bucket_ms: i64,
    pub ts: i64,
    pub count: i64,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub last: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSourceRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub url: String,
    pub git_ref: Option<String>,
    pub trust_mode: String,
    pub pinned_fingerprint: Option<String>,
    pub pending_fingerprint: Option<String>,
    pub auth_secret_id: Option<String>,
    pub enabled: bool,
    pub auto_sync: bool,
    pub sync_interval_hours: i64,
    pub last_sync_at: Option<i64>,
    pub last_commit: Option<String>,
    pub last_index_sha256: Option<String>,
    pub last_error: Option<String>,
    pub created_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSourceSnapshotRow {
    pub id: String,
    pub source_id: String,
    pub commit_sha: String,
    pub index_sha256: String,
    pub store_meta: serde_json::Value,
    pub signature_status: String,
    pub trusted_fingerprint: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub fetched_at: i64,
    pub activated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppCatalogCacheRow {
    pub snapshot_id: String,
    pub source_id: String,
    pub app_id: String,
    pub version: String,
    pub name: String,
    pub summary: Option<String>,
    pub categories: Vec<String>,
    pub icon_path: Option<String>,
    pub manifest: serde_json::Value,
    pub manifest_sha256: String,
    pub compose_sha256: String,
    pub min_rspanel_version: String,
    pub deprecated: bool,
    pub signature_status: String,
    pub synced_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseInstanceRow {
    pub id: String,
    pub host_id: String,
    pub engine: String,
    pub version: Option<String>,
    pub name: String,
    pub listen_host: String,
    pub port: u16,
    pub service_name: Option<String>,
    pub managed: String,
    pub status: String,
    pub admin_user: Option<String>,
    pub admin_secret_id: Option<String>,
    pub config: Option<serde_json::Value>,
    pub observed: Option<serde_json::Value>,
    pub last_checked_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub row_version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseAccountRow {
    pub id: String,
    pub instance_id: String,
    pub username: String,
    pub kind: String,
    pub database_name: Option<String>,
    pub privileges: Option<serde_json::Value>,
    pub secret_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStackRow {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub compose_project: String,
    pub app_template_id: Option<String>,
    pub app_template_version: Option<String>,
    pub source: String,
    pub status: String,
    pub compose_hash: Option<String>,
    pub health_status: Option<String>,
    pub last_error: Option<String>,
    pub observed: Option<serde_json::Value>,
    pub created_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub source_id: Option<String>,
    pub source_snapshot_id: Option<String>,
    pub template_manifest_sha256: Option<String>,
    pub template_compose_sha256: Option<String>,
    pub source_commit: Option<String>,
    pub compose_yaml: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStackVariableRow {
    pub stack_id: String,
    pub var_key: String,
    pub value: Option<serde_json::Value>,
    pub secret_id: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRow {
    pub id: String,
    pub host_id: String,
    pub kind: String,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub status: String,
    pub progress: Option<i64>,
    pub message: Option<String>,
    pub result_json: Option<serde_json::Value>,
    pub error_json: Option<serde_json::Value>,
    pub created_by: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    #[serde(default)]
    pub params: serde_json::Value,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub fencing_token: Option<String>,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub cancel_requested_at: Option<i64>,
    #[serde(default)]
    pub lease_expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobLogRow {
    pub seq: i64,
    pub ts: i64,
    pub stream: String,
    pub line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditRow {
    pub id: String,
    pub ts: i64,
    pub host_id: Option<String>,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub actor_name: String,
    pub action: String,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub result: String,
    pub error_code: Option<String>,
    pub source_ip: Option<String>,
    pub request_id: Option<String>,
    pub job_id: Option<String>,
    pub detail: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteRow {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub kind: String,
    pub domains: Vec<String>,
    pub listen_port: u16,
    pub root_path: Option<String>,
    pub upstream: Option<String>,
    pub ssl_enabled: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CertificateExpiryRow {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub not_after: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteStateRow {
    pub site_id: String,
    pub certificate_id: Option<String>,
    pub options: serde_json::Value,
    pub desired_config_hash: Option<String>,
    pub observed_config_hash: Option<String>,
    pub drift: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteVersionRow {
    pub id: String,
    pub site_id: String,
    pub version: i64,
    pub config_hash: String,
    pub spec: serde_json::Value,
    pub action: String,
    pub created_by: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CertificateRow {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub domains: Vec<String>,
    pub source: String,
    pub issuer: Option<String>,
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
    pub key_secret_id: Option<String>,
    pub acme_config: Option<serde_json::Value>,
    pub auto_renew: bool,
    pub status: String,
    pub observed: Option<serde_json::Value>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRuleRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub host_selector: serde_json::Value,
    pub target: serde_json::Value,
    pub severity: String,
    pub channel_ids: Vec<String>,
    pub cooldown_secs: i64,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertChannelRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub config: serde_json::Value,
    pub config_secret_id: Option<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertEventRow {
    pub id: String,
    pub rule_id: Option<String>,
    pub host_id: Option<String>,
    pub fingerprint: String,
    pub severity: String,
    pub status: String,
    pub title: String,
    pub summary: String,
    pub detail: Option<serde_json::Value>,
    pub started_at: i64,
    pub resolved_at: Option<i64>,
    pub last_notified_at: Option<i64>,
    pub notify_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertDeliveryRow {
    pub id: String,
    pub event_id: String,
    pub channel_id: String,
    pub status: String,
    pub attempt: i64,
    pub response_code: Option<i64>,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginRow {
    pub id: String,
    pub name: String,
    pub version: String,
    pub manifest_json: String,
    pub package_hash: String,
    pub status: String,
    pub signature_status: String,
    pub last_error: Option<String>,
    pub source: String,
    pub permissions: Vec<String>,
    pub installed_at: i64,
    pub enabled_at: Option<i64>,
    pub updated_at: i64,
}

fn parse_bool_i64(v: i64) -> bool {
    v != 0
}
fn json_opt(raw: Option<String>) -> Option<serde_json::Value> {
    raw.and_then(|s| serde_json::from_str(&s).ok())
}

impl Store {
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self> {
        init_drivers();
        let kind = DbKind::from_url(url)?;
        if kind == DbKind::Sqlite {
            // `sqlite:///abs/path` -> `/abs/path`
            if let Some(rest) = url.strip_prefix("sqlite://") {
                let path_part = rest.split('?').next().unwrap_or(rest);
                let path = Path::new(path_part);
                if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)?;
                }
                if !path.exists() {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(false)
                        .open(path)?;
                }
            }
        }
        let pool = AnyPoolOptions::new()
            .max_connections(max_connections.max(1))
            .connect(url)
            .await?;
        Ok(Self { pool, kind })
    }

    pub fn kind(&self) -> DbKind {
        self.kind
    }

    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Write a consistent snapshot of a SQLite metadata database to `path`.
    pub async fn vacuum_into(&self, path: &str) -> Result<()> {
        if self.kind != DbKind::Sqlite {
            return Err(StorageError::Unsupported(format!(
                "panel backup export is only supported for sqlite (current: {:?})",
                self.kind
            )));
        }
        let escaped = path.replace('\'', "''");
        let sql = format!("VACUUM INTO '{escaped}'");
        sqlx::query(&sql).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn migrate(&self) -> Result<()> {
        let migrations: [(i64, &str); 6] = match self.kind {
            DbKind::Sqlite => [
                (1, include_str!("../migrations/sqlite/0001_init.sql")),
                (
                    2,
                    include_str!("../migrations/sqlite/0002_access_events.sql"),
                ),
                (3, include_str!("../migrations/sqlite/0003_sites_certs.sql")),
                (4, include_str!("../migrations/sqlite/0004_app_store.sql")),
                (5, include_str!("../migrations/sqlite/0005_app_stacks.sql")),
                (
                    6,
                    include_str!("../migrations/sqlite/0006_database_accounts.sql"),
                ),
            ],
            DbKind::Postgres => [
                (1, include_str!("../migrations/postgres/0001_init.sql")),
                (
                    2,
                    include_str!("../migrations/postgres/0002_access_events.sql"),
                ),
                (
                    3,
                    include_str!("../migrations/postgres/0003_sites_certs.sql"),
                ),
                (4, include_str!("../migrations/postgres/0004_app_store.sql")),
                (
                    5,
                    include_str!("../migrations/postgres/0005_app_stacks.sql"),
                ),
                (
                    6,
                    include_str!("../migrations/postgres/0006_database_accounts.sql"),
                ),
            ],
            DbKind::MySql => [
                (1, include_str!("../migrations/mysql/0001_init.sql")),
                (
                    2,
                    include_str!("../migrations/mysql/0002_access_events.sql"),
                ),
                (3, include_str!("../migrations/mysql/0003_sites_certs.sql")),
                (4, include_str!("../migrations/mysql/0004_app_store.sql")),
                (5, include_str!("../migrations/mysql/0005_app_stacks.sql")),
                (
                    6,
                    include_str!("../migrations/mysql/0006_database_accounts.sql"),
                ),
            ],
        };
        // Migration version table (A1): each migration is executed exactly once.
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (version BIGINT PRIMARY KEY, applied_at BIGINT NOT NULL)",
        )
        .execute(&self.pool)
        .await?;
        let applied_rows = sqlx::query("SELECT version FROM schema_migrations")
            .fetch_all(&self.pool)
            .await?;
        let mut applied: std::collections::HashSet<i64> = applied_rows
            .iter()
            .filter_map(|r| r.try_get::<i64, _>("version").ok())
            .collect();
        if applied.is_empty() {
            // Databases created before versioned migrations already have 0001-0004 applied
            // because the previous migrator re-ran all statements on every startup.
            let legacy = sqlx::query("SELECT COUNT(*) AS c FROM users")
                .fetch_one(&self.pool)
                .await
                .is_ok();
            if legacy {
                let now = now_ms();
                for v in 1..=4 {
                    sqlx::query(
                        "INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)",
                    )
                    .bind(v)
                    .bind(now)
                    .execute(&self.pool)
                    .await?;
                    applied.insert(v);
                }
            }
        }
        for (version, sql) in migrations {
            if applied.contains(&version) {
                continue;
            }
            // Execute statement by statement for maximum driver compatibility.
            for stmt in sql.split(';') {
                let trimmed = stmt.trim();
                if trimmed.is_empty() {
                    continue;
                }
                sqlx::query(trimmed)
                    .execute(&self.pool)
                    .await
                    .map_err(|e| {
                        StorageError::Invalid(format!(
                            "migration {version} failed: {e}: {}",
                            trimmed.chars().take(80).collect::<String>()
                        ))
                    })?;
            }
            sqlx::query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                .bind(version)
                .bind(now_ms())
                .execute(&self.pool)
                .await?;
        }
        self.seed().await
    }

    pub async fn seed(&self) -> Result<()> {
        let now = now_ms();
        for (id, name, desc, perms_list) in [
            (
                "role-super-admin",
                "super_admin",
                "Full access including users, plugins and settings",
                vec!["*".to_string()],
            ),
            (
                "role-operator",
                "operator",
                "Daily operations",
                perms::builtin_roles()[1]
                    .1
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            ),
            (
                "role-viewer",
                "viewer",
                "Read-only access",
                perms::builtin_roles()[2]
                    .1
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            ),
        ] {
            let perms_json = serde_json::to_string(&perms_list).unwrap_or_else(|_| "[]".into());
            sqlx::query("INSERT INTO roles (id, name, description, built_in, permissions_json, created_at, updated_at, version) VALUES (?, ?, ?, 1, ?, ?, ?, 1)")
                .bind(id).bind(name).bind(desc).bind(&perms_json)
                .bind(now).bind(now)
                .execute(&self.pool).await.ok();
            // Keep built-in roles in sync with the current permission contract.
            sqlx::query("UPDATE roles SET permissions_json = ?, updated_at = ? WHERE id = ? AND built_in = 1")
                .bind(&perms_json).bind(now).bind(id)
                .execute(&self.pool).await.ok();
        }
        // Seed local host row (idempotent).
        sqlx::query("INSERT INTO hosts (id, name, status, transport, created_at, updated_at, version) VALUES ('local', 'local', 'offline', 'unix', ?, ?, 1)")
            .bind(now).bind(now).execute(&self.pool).await.ok();
        Ok(())
    }

    // ---- bootstrap state ----
    pub async fn get_state(&self, key: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT value FROM bootstrap_state WHERE state_key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => Ok(Some(r.try_get::<String, _>("value")?)),
            None => Ok(None),
        }
    }
    pub async fn set_state(&self, key: &str, value: &str) -> Result<()> {
        let now = now_ms();
        // Portable delete+insert (avoids dialect-specific upsert).
        sqlx::query("DELETE FROM bootstrap_state WHERE state_key = ?")
            .bind(key)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO bootstrap_state (state_key, value, updated_at) VALUES (?, ?, ?)")
            .bind(key)
            .bind(value)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn delete_state(&self, key: &str) -> Result<()> {
        sqlx::query("DELETE FROM bootstrap_state WHERE state_key = ?")
            .bind(key)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---- users / roles ----
    pub async fn count_users(&self) -> Result<i64> {
        let row = sqlx::query("SELECT COUNT(*) AS c FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<i64, _>("c")?)
    }
    fn map_user(row: &sqlx::any::AnyRow) -> Result<UserRow> {
        Ok(UserRow {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
            email: row.try_get("email")?,
            password_hash: row.try_get("password_hash")?,
            status: row.try_get("status")?,
            totp_enabled: parse_bool_i64(row.try_get::<i64, _>("totp_enabled")?),
            last_login_at: row.try_get("last_login_at")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
    pub async fn create_user(
        &self,
        id: &str,
        username: &str,
        display_name: &str,
        email: Option<&str>,
        password_hash: &str,
        status: &str,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO users (id, username, display_name, email, password_hash, status, totp_enabled, created_at, updated_at, version) VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, 1)")
            .bind(id).bind(username).bind(display_name).bind(email).bind(password_hash).bind(status).bind(now).bind(now)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn get_user_by_username(&self, username: &str) -> Result<Option<UserRow>> {
        let row = sqlx::query("SELECT * FROM users WHERE username = ?")
            .bind(username)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_user).transpose()
    }
    pub async fn get_user_by_id(&self, id: &str) -> Result<Option<UserRow>> {
        let row = sqlx::query("SELECT * FROM users WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_user).transpose()
    }
    pub async fn list_users(&self) -> Result<Vec<UserRow>> {
        let rows = sqlx::query("SELECT * FROM users ORDER BY created_at ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_user).collect()
    }
    pub async fn update_last_login(&self, id: &str) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE users SET last_login_at = ?, updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_password(&self, id: &str, password_hash: &str) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE users SET password_hash = ?, updated_at = ?, version = version + 1 WHERE id = ?").bind(password_hash).bind(now).bind(id).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn update_user(
        &self,
        id: &str,
        display_name: &str,
        email: Option<&str>,
        status: &str,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE users SET display_name = ?, email = ?, status = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(display_name).bind(email).bind(status).bind(now).bind(id).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn delete_user(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM user_roles WHERE user_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM users WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_roles(&self) -> Result<Vec<RoleRow>> {
        let rows = sqlx::query("SELECT * FROM roles ORDER BY built_in DESC, name ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(RoleRow {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    description: r.try_get("description")?,
                    built_in: parse_bool_i64(r.try_get::<i64, _>("built_in")?),
                    permissions: serde_json::from_str(&r.try_get::<String, _>("permissions_json")?)
                        .unwrap_or_default(),
                })
            })
            .collect()
    }
    pub async fn create_role(
        &self,
        id: &str,
        name: &str,
        description: &str,
        permissions: &[String],
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO roles (id, name, description, built_in, permissions_json, created_at, updated_at, version) VALUES (?, ?, ?, 0, ?, ?, ?, 1)")
            .bind(id).bind(name).bind(description).bind(serde_json::to_string(permissions).unwrap_or_else(|_| "[]".into())).bind(now).bind(now)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn assign_role(&self, user_id: &str, role_id: &str) -> Result<()> {
        let now = now_ms();
        sqlx::query(
            "DELETE FROM user_roles WHERE user_id = ? AND role_id = ? AND scope_type = 'global'",
        )
        .bind(user_id)
        .bind(role_id)
        .execute(&self.pool)
        .await?;
        sqlx::query("INSERT INTO user_roles (user_id, role_id, scope_type, scope_id, created_at) VALUES (?, ?, 'global', '', ?)")
            .bind(user_id).bind(role_id).bind(now).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn clear_user_roles(&self, user_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM user_roles WHERE user_id = ?")
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn role_bindings(&self, user_id: &str) -> Result<Vec<RoleBindingRow>> {
        let rows = sqlx::query("SELECT r.id AS role_id, r.name AS role_name, ur.scope_type, ur.scope_id, r.permissions_json FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = ?")
            .bind(user_id).fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(RoleBindingRow {
                    role_id: r.try_get("role_id")?,
                    role_name: r.try_get("role_name")?,
                    scope_type: r.try_get("scope_type")?,
                    scope_id: r.try_get("scope_id")?,
                    permissions: serde_json::from_str(&r.try_get::<String, _>("permissions_json")?)
                        .unwrap_or_default(),
                })
            })
            .collect()
    }
    pub async fn user_permissions(&self, user_id: &str) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for b in self.role_bindings(user_id).await? {
            for p in b.permissions {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        Ok(out)
    }

    // ---- sessions ----
    #[allow(clippy::too_many_arguments)]
    pub async fn create_session(
        &self,
        id: &str,
        user_id: &str,
        token_hash: &str,
        csrf_hash: &str,
        expires_at: i64,
        idle_expires_at: i64,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO sessions (id, user_id, token_hash, csrf_hash, created_at, last_seen_at, expires_at, idle_expires_at, ip, user_agent) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id).bind(user_id).bind(token_hash).bind(csrf_hash).bind(now).bind(now).bind(expires_at).bind(idle_expires_at).bind(ip).bind(user_agent)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn get_session_by_token_hash(&self, token_hash: &str) -> Result<Option<SessionRow>> {
        let row = sqlx::query("SELECT * FROM sessions WHERE token_hash = ? AND revoked_at IS NULL")
            .bind(token_hash)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SessionRow {
                id: r.try_get("id")?,
                user_id: r.try_get("user_id")?,
                csrf_hash: r.try_get("csrf_hash")?,
                created_at: r.try_get("created_at")?,
                last_seen_at: r.try_get("last_seen_at")?,
                expires_at: r.try_get("expires_at")?,
                idle_expires_at: r.try_get("idle_expires_at")?,
                ip: r.try_get("ip")?,
                user_agent: r.try_get("user_agent")?,
            })),
        }
    }
    pub async fn touch_session(&self, id: &str, idle_expires_at: i64) -> Result<()> {
        let now = now_ms();
        sqlx::query("UPDATE sessions SET last_seen_at = ?, idle_expires_at = ? WHERE id = ?")
            .bind(now)
            .bind(idle_expires_at)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_session_csrf(&self, id: &str, csrf_hash: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET csrf_hash = ? WHERE id = ?")
            .bind(csrf_hash)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_session(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_user_sessions(&self, user_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE user_id = ?")
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_sessions(&self, user_id: &str) -> Result<Vec<SessionRow>> {
        let rows = sqlx::query("SELECT * FROM sessions WHERE user_id = ? AND revoked_at IS NULL ORDER BY created_at DESC")
            .bind(user_id).fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(SessionRow {
                    id: r.try_get("id")?,
                    user_id: r.try_get("user_id")?,
                    csrf_hash: r.try_get("csrf_hash")?,
                    created_at: r.try_get("created_at")?,
                    last_seen_at: r.try_get("last_seen_at")?,
                    expires_at: r.try_get("expires_at")?,
                    idle_expires_at: r.try_get("idle_expires_at")?,
                    ip: r.try_get("ip")?,
                    user_agent: r.try_get("user_agent")?,
                })
            })
            .collect()
    }

    pub async fn revoke_other_sessions(&self, user_id: &str, keep_id: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND id <> ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(user_id)
            .bind(keep_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_session_for_user(&self, id: &str, user_id: &str) -> Result<bool> {
        let res = sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn update_profile(
        &self,
        user_id: &str,
        display_name: &str,
        email: Option<&str>,
    ) -> Result<()> {
        sqlx::query("UPDATE users SET display_name = ?, email = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(display_name)
            .bind(email)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_login_failure_state(&self, user_id: &str) -> Result<(i64, Option<i64>)> {
        let row = sqlx::query("SELECT failed_login_count, locked_until FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => Ok((
                r.try_get::<i64, _>("failed_login_count").unwrap_or(0),
                r.try_get::<Option<i64>, _>("locked_until").ok().flatten(),
            )),
            None => Ok((0, None)),
        }
    }
    pub async fn record_login_failure(
        &self,
        user_id: &str,
        threshold: i64,
        lock_ms: i64,
    ) -> Result<(i64, Option<i64>)> {
        let (count, _) = self.get_login_failure_state(user_id).await?;
        let next = count + 1;
        let locked_until = if next >= threshold {
            Some(now_ms() + lock_ms)
        } else {
            None
        };
        sqlx::query("UPDATE users SET failed_login_count = ?, locked_until = ?, updated_at = ? WHERE id = ?")
            .bind(next)
            .bind(locked_until)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok((next, locked_until))
    }
    pub async fn reset_login_failures(&self, user_id: &str) -> Result<()> {
        sqlx::query("UPDATE users SET failed_login_count = 0, locked_until = NULL, updated_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---- API tokens ----
    fn map_api_token(r: &sqlx::any::AnyRow) -> Result<ApiTokenRow> {
        Ok(ApiTokenRow {
            id: r.try_get("id")?,
            user_id: r.try_get("user_id")?,
            name: r.try_get("name")?,
            scopes: serde_json::from_str(&r.try_get::<String, _>("scopes_json")?)
                .unwrap_or_default(),
            host_scope: serde_json::from_str(&r.try_get::<String, _>("host_scope_json")?)
                .unwrap_or(serde_json::json!({"type":"all"})),
            created_at: r.try_get("created_at")?,
            last_used_at: r.try_get("last_used_at")?,
            expires_at: r.try_get("expires_at")?,
            revoked_at: r.try_get("revoked_at")?,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn create_api_token(
        &self,
        id: &str,
        user_id: &str,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        host_scope: &serde_json::Value,
        expires_at: Option<i64>,
    ) -> Result<()> {
        sqlx::query("INSERT INTO api_tokens (id, user_id, name, token_hash, scopes_json, host_scope_json, created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id)
            .bind(user_id)
            .bind(name)
            .bind(token_hash)
            .bind(serde_json::to_string(scopes).unwrap_or_else(|_| "[]".into()))
            .bind(serde_json::to_string(host_scope).unwrap_or_else(|_| "{\"type\":\"all\"}".into()))
            .bind(now_ms())
            .bind(expires_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_api_tokens(&self, user_id: &str) -> Result<Vec<ApiTokenRow>> {
        let rows =
            sqlx::query("SELECT * FROM api_tokens WHERE user_id = ? ORDER BY created_at DESC")
                .bind(user_id)
                .fetch_all(&self.pool)
                .await?;
        rows.iter().map(Self::map_api_token).collect()
    }
    pub async fn get_api_token_by_hash(
        &self,
        id: &str,
        token_hash: &str,
    ) -> Result<Option<ApiTokenRow>> {
        let row = sqlx::query(
            "SELECT * FROM api_tokens WHERE id = ? AND token_hash = ? AND revoked_at IS NULL",
        )
        .bind(id)
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(Self::map_api_token).transpose()
    }
    pub async fn touch_api_token(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn revoke_api_token(&self, id: &str, user_id: &str) -> Result<bool> {
        let res = sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    // ---- encrypted secrets / TOTP ----
    #[allow(clippy::too_many_arguments)]
    pub async fn create_secret(
        &self,
        id: &str,
        name: &str,
        kind: &str,
        ciphertext: &str,
        nonce: &str,
        key_version: i64,
        aad: &str,
        created_by: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("INSERT INTO secrets (id, name, kind, ciphertext, nonce, key_version, aad, created_at, updated_at, created_by) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id)
            .bind(name)
            .bind(kind)
            .bind(ciphertext)
            .bind(nonce)
            .bind(key_version)
            .bind(aad)
            .bind(now)
            .bind(now)
            .bind(created_by)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn get_secret(&self, id: &str) -> Result<Option<SecretRow>> {
        let row = sqlx::query(
            "SELECT id, kind, ciphertext, nonce, key_version, aad FROM secrets WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SecretRow {
                id: r.try_get("id")?,
                kind: r.try_get("kind")?,
                ciphertext: r.try_get("ciphertext")?,
                nonce: r.try_get("nonce")?,
                key_version: r.try_get("key_version")?,
                aad: r.try_get("aad")?,
            })),
        }
    }
    pub async fn delete_secret(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM secrets WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn set_totp_pending(&self, user_id: &str, secret_id: &str) -> Result<()> {
        sqlx::query("UPDATE users SET totp_secret_secret_id = ?, totp_enabled = 0, recovery_codes_hash = NULL, totp_last_used_step = NULL, updated_at = ? WHERE id = ?")
            .bind(secret_id)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn enable_user_totp(&self, user_id: &str, recovery_hashes_json: &str) -> Result<()> {
        sqlx::query("UPDATE users SET totp_enabled = 1, recovery_codes_hash = ?, updated_at = ? WHERE id = ?")
            .bind(recovery_hashes_json)
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn disable_user_totp(&self, user_id: &str) -> Result<()> {
        sqlx::query("UPDATE users SET totp_enabled = 0, totp_secret_secret_id = NULL, recovery_codes_hash = NULL, totp_last_used_step = NULL, updated_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn get_totp_state(
        &self,
        user_id: &str,
    ) -> Result<(bool, Option<String>, Option<String>, Option<i64>)> {
        let row = sqlx::query("SELECT totp_enabled, totp_secret_secret_id, recovery_codes_hash, totp_last_used_step FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok((false, None, None, None)),
            Some(r) => Ok((
                r.try_get::<i64, _>("totp_enabled").unwrap_or(0) != 0,
                r.try_get("totp_secret_secret_id")?,
                r.try_get("recovery_codes_hash")?,
                r.try_get("totp_last_used_step")?,
            )),
        }
    }
    pub async fn set_totp_last_step(&self, user_id: &str, step: i64) -> Result<()> {
        sqlx::query("UPDATE users SET totp_last_used_step = ? WHERE id = ?")
            .bind(step)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn use_recovery_code(&self, user_id: &str, hash: &str) -> Result<bool> {
        let row = sqlx::query("SELECT recovery_codes_hash FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let raw: Option<String> = row.try_get("recovery_codes_hash")?;
        let Some(raw) = raw else {
            return Ok(false);
        };
        let mut hashes: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        let Some(pos) = hashes.iter().position(|h| h == hash) else {
            return Ok(false);
        };
        hashes.remove(pos);
        sqlx::query("UPDATE users SET recovery_codes_hash = ?, updated_at = ? WHERE id = ?")
            .bind(serde_json::to_string(&hashes).unwrap_or_else(|_| "[]".into()))
            .bind(now_ms())
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        Ok(true)
    }

    // ---- audit ----
    pub async fn insert_audit(&self, row: &AuditRow) -> Result<()> {
        sqlx::query("INSERT INTO audit_logs (id, ts, host_id, actor_type, actor_id, actor_name, action, resource_type, resource_id, result, error_code, source_ip, request_id, job_id, detail_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&row.id).bind(row.ts).bind(&row.host_id).bind(&row.actor_type).bind(&row.actor_id).bind(&row.actor_name)
            .bind(&row.action).bind(&row.resource_type).bind(&row.resource_id).bind(&row.result).bind(&row.error_code)
            .bind(&row.source_ip).bind(&row.request_id).bind(&row.job_id)
            .bind(row.detail.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()))
            .execute(&self.pool).await?;
        Ok(())
    }
    fn map_audit(r: &sqlx::any::AnyRow) -> Result<AuditRow> {
        Ok(AuditRow {
            id: r.try_get("id")?,
            ts: r.try_get("ts")?,
            host_id: r.try_get("host_id")?,
            actor_type: r.try_get("actor_type")?,
            actor_id: r.try_get("actor_id")?,
            actor_name: r.try_get("actor_name")?,
            action: r.try_get("action")?,
            resource_type: r.try_get("resource_type")?,
            resource_id: r.try_get("resource_id")?,
            result: r.try_get("result")?,
            error_code: r.try_get("error_code")?,
            source_ip: r.try_get("source_ip")?,
            request_id: r.try_get("request_id")?,
            job_id: r.try_get("job_id")?,
            detail: json_opt(r.try_get("detail_json")?),
        })
    }

    pub async fn list_audit(
        &self,
        limit: i64,
        host_id: Option<&str>,
        action: Option<&str>,
    ) -> Result<Vec<AuditRow>> {
        self.list_audit_filtered(limit, host_id, action, None, None, None, None)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn list_audit_filtered(
        &self,
        limit: i64,
        host_id: Option<&str>,
        action: Option<&str>,
        actor: Option<&str>,
        result: Option<&str>,
        from_ts: Option<i64>,
        to_ts: Option<i64>,
    ) -> Result<Vec<AuditRow>> {
        let mut sql = String::from("SELECT * FROM audit_logs WHERE 1 = 1");
        if host_id.is_some() {
            sql.push_str(" AND host_id = ?");
        }
        if action.is_some() {
            sql.push_str(" AND action = ?");
        }
        if actor.is_some() {
            sql.push_str(" AND actor_name = ?");
        }
        if result.is_some() {
            sql.push_str(" AND result = ?");
        }
        if from_ts.is_some() {
            sql.push_str(" AND ts >= ?");
        }
        if to_ts.is_some() {
            sql.push_str(" AND ts <= ?");
        }
        sql.push_str(" ORDER BY ts DESC LIMIT ?");
        let mut q = sqlx::query(&sql);
        if let Some(v) = host_id {
            q = q.bind(v);
        }
        if let Some(v) = action {
            q = q.bind(v);
        }
        if let Some(v) = actor {
            q = q.bind(v);
        }
        if let Some(v) = result {
            q = q.bind(v);
        }
        if let Some(v) = from_ts {
            q = q.bind(v);
        }
        if let Some(v) = to_ts {
            q = q.bind(v);
        }
        q = q.bind(limit);
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter().map(Self::map_audit).collect()
    }

    // ---- access / monitoring events (panel login, SSH connections) ----
    pub async fn insert_access_event(&self, row: &AccessEventRow) -> Result<bool> {
        let exists = sqlx::query("SELECT id FROM access_events WHERE id = ?")
            .bind(&row.id)
            .fetch_optional(&self.pool)
            .await?;
        if exists.is_some() {
            return Ok(false);
        }
        sqlx::query("INSERT INTO access_events (id, ts, host_id, kind, username, source_ip, source_port, target, result, session_ref, request_id, detail_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&row.id)
            .bind(row.ts)
            .bind(&row.host_id)
            .bind(&row.kind)
            .bind(&row.username)
            .bind(&row.source_ip)
            .bind(row.source_port)
            .bind(&row.target)
            .bind(&row.result)
            .bind(&row.session_ref)
            .bind(&row.request_id)
            .bind(row.detail.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()))
            .execute(&self.pool)
            .await?;
        Ok(true)
    }

    pub async fn insert_access_events(&self, rows: &[AccessEventRow]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut tx = self.pool.begin().await?;
        let mut inserted = 0usize;
        for row in rows {
            let exists = sqlx::query("SELECT id FROM access_events WHERE id = ?")
                .bind(&row.id)
                .fetch_optional(&mut *tx)
                .await?;
            if exists.is_some() {
                continue;
            }
            sqlx::query("INSERT INTO access_events (id, ts, host_id, kind, username, source_ip, source_port, target, result, session_ref, request_id, detail_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .bind(&row.id)
                .bind(row.ts)
                .bind(&row.host_id)
                .bind(&row.kind)
                .bind(&row.username)
                .bind(&row.source_ip)
                .bind(row.source_port)
                .bind(&row.target)
                .bind(&row.result)
                .bind(&row.session_ref)
                .bind(&row.request_id)
                .bind(row.detail.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default()))
                .execute(&mut *tx)
                .await?;
            inserted += 1;
        }
        tx.commit().await?;
        Ok(inserted)
    }

    pub async fn list_access_events(
        &self,
        limit: i64,
        host_id: Option<&str>,
        kind: Option<&str>,
        username: Option<&str>,
    ) -> Result<Vec<AccessEventRow>> {
        let mut sql = String::from("SELECT * FROM access_events WHERE 1 = 1");
        if host_id.is_some() {
            sql.push_str(" AND host_id = ?");
        }
        if kind.is_some() {
            sql.push_str(" AND kind = ?");
        }
        if username.is_some() {
            sql.push_str(" AND username = ?");
        }
        sql.push_str(" ORDER BY ts DESC LIMIT ?");
        let mut q = sqlx::query(&sql);
        if let Some(h) = host_id {
            q = q.bind(h);
        }
        if let Some(k) = kind {
            q = q.bind(k);
        }
        if let Some(u) = username {
            q = q.bind(u);
        }
        q = q.bind(limit);
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(AccessEventRow {
                    id: r.try_get("id")?,
                    ts: r.try_get("ts")?,
                    host_id: r.try_get("host_id")?,
                    kind: r.try_get("kind")?,
                    username: r.try_get("username")?,
                    source_ip: r.try_get("source_ip")?,
                    source_port: r.try_get("source_port")?,
                    target: r.try_get("target")?,
                    result: r.try_get("result")?,
                    session_ref: r.try_get("session_ref")?,
                    request_id: r.try_get("request_id")?,
                    detail: json_opt(r.try_get("detail_json")?),
                })
            })
            .collect()
    }

    pub async fn prune_audit_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM audit_logs WHERE ts < ?")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
    pub async fn prune_job_logs_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM job_logs WHERE ts < ?")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
    pub async fn prune_jobs_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM jobs WHERE created_at < ? AND status IN ('succeeded', 'failed', 'cancelled')")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }
    pub async fn list_access_events_range(
        &self,
        host_id: &str,
        from_ts: i64,
        limit: i64,
    ) -> Result<Vec<AccessEventRow>> {
        let rows = sqlx::query(
            "SELECT * FROM access_events WHERE host_id = ? AND ts >= ? ORDER BY ts DESC LIMIT ?",
        )
        .bind(host_id)
        .bind(from_ts)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(AccessEventRow {
                    id: r.try_get("id")?,
                    ts: r.try_get("ts")?,
                    host_id: r.try_get("host_id")?,
                    kind: r.try_get("kind")?,
                    username: r.try_get("username")?,
                    source_ip: r.try_get("source_ip")?,
                    source_port: r.try_get("source_port")?,
                    target: r.try_get("target")?,
                    result: r.try_get("result")?,
                    session_ref: r.try_get("session_ref")?,
                    request_id: r.try_get("request_id")?,
                    detail: json_opt(r.try_get("detail_json")?),
                })
            })
            .collect()
    }

    pub async fn prune_access_events_before(&self, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM access_events WHERE ts < ?")
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    // ---- metric rollups ----
    pub async fn record_metric_rollup(
        &self,
        host_id: &str,
        metric: &str,
        dimension: &str,
        bucket_ms: i64,
        ts: i64,
        value: f64,
    ) -> Result<()> {
        let row = sqlx::query("SELECT count, avg, min, max FROM metric_rollups WHERE host_id = ? AND metric = ? AND dimension = ? AND bucket_ms = ? AND ts = ?")
            .bind(host_id)
            .bind(metric)
            .bind(dimension)
            .bind(bucket_ms)
            .bind(ts)
            .fetch_optional(&self.pool)
            .await?;
        if let Some(r) = row {
            let old_count: i64 = r.try_get("count")?;
            let old_avg: f64 = r.try_get("avg")?;
            let old_min: f64 = r.try_get("min")?;
            let old_max: f64 = r.try_get("max")?;
            let count = old_count + 1;
            let avg = (old_avg * old_count as f64 + value) / count as f64;
            let min = old_min.min(value);
            let max = old_max.max(value);
            sqlx::query("UPDATE metric_rollups SET count = ?, avg = ?, min = ?, max = ?, last = ? WHERE host_id = ? AND metric = ? AND dimension = ? AND bucket_ms = ? AND ts = ?")
                .bind(count)
                .bind(avg)
                .bind(min)
                .bind(max)
                .bind(value)
                .bind(host_id)
                .bind(metric)
                .bind(dimension)
                .bind(bucket_ms)
                .bind(ts)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("INSERT INTO metric_rollups (host_id, metric, dimension, bucket_ms, ts, count, avg, min, max, last) VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?, ?)")
                .bind(host_id)
                .bind(metric)
                .bind(dimension)
                .bind(bucket_ms)
                .bind(ts)
                .bind(value)
                .bind(value)
                .bind(value)
                .bind(value)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn query_metric_rollups(
        &self,
        host_id: &str,
        metric: &str,
        bucket_ms: i64,
        from_ts: i64,
        to_ts: i64,
        limit: i64,
    ) -> Result<Vec<MetricRollupRow>> {
        let rows = sqlx::query("SELECT metric, dimension, bucket_ms, ts, count, avg, min, max, last FROM metric_rollups WHERE host_id = ? AND metric = ? AND bucket_ms = ? AND ts >= ? AND ts <= ? ORDER BY ts ASC LIMIT ?")
            .bind(host_id)
            .bind(metric)
            .bind(bucket_ms)
            .bind(from_ts)
            .bind(to_ts)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(MetricRollupRow {
                    metric: r.try_get("metric")?,
                    dimension: r.try_get("dimension")?,
                    bucket_ms: r.try_get("bucket_ms")?,
                    ts: r.try_get("ts")?,
                    count: r.try_get("count")?,
                    avg: r.try_get("avg")?,
                    min: r.try_get("min")?,
                    max: r.try_get("max")?,
                    last: r.try_get("last")?,
                })
            })
            .collect()
    }

    pub async fn prune_metric_rollups_before(&self, bucket_ms: i64, before_ts: i64) -> Result<u64> {
        let res = sqlx::query("DELETE FROM metric_rollups WHERE bucket_ms = ? AND ts < ?")
            .bind(bucket_ms)
            .bind(before_ts)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    // ---- jobs ----
    fn map_job(r: &sqlx::any::AnyRow) -> Result<JobRow> {
        Ok(JobRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            kind: r.try_get("kind")?,
            target_type: r.try_get("target_type")?,
            target_id: r.try_get("target_id")?,
            status: r.try_get("status")?,
            progress: r.try_get("progress")?,
            message: r.try_get("message")?,
            result_json: json_opt(r.try_get("result_json")?),
            error_json: json_opt(r.try_get("error_json")?),
            created_by: r.try_get("created_by")?,
            created_at: r.try_get("created_at")?,
            started_at: r.try_get("started_at")?,
            finished_at: r.try_get("finished_at")?,
            params: json_opt(r.try_get("params_json")?).unwrap_or(serde_json::Value::Null),
            operation_id: r.try_get("operation_id")?,
            fencing_token: r.try_get("fencing_token")?,
            attempt: r.try_get::<i64, _>("attempt").unwrap_or(1),
            cancel_requested_at: r.try_get("cancel_requested_at")?,
            lease_expires_at: r.try_get("lease_expires_at")?,
        })
    }

    pub async fn create_job(&self, job: &JobRow) -> Result<()> {
        sqlx::query("INSERT INTO jobs (id, host_id, kind, target_type, target_id, status, attempt, operation_id, fencing_token, progress, message, params_json, created_by, created_at, lease_expires_at, cancel_requested_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&job.id)
            .bind(&job.host_id)
            .bind(&job.kind)
            .bind(&job.target_type)
            .bind(&job.target_id)
            .bind(&job.status)
            .bind(job.attempt.max(1))
            .bind(&job.operation_id)
            .bind(&job.fencing_token)
            .bind(job.progress)
            .bind(&job.message)
            .bind(serde_json::to_string(&job.params).unwrap_or_else(|_| "{}".into()))
            .bind(&job.created_by)
            .bind(job.created_at)
            .bind(job.lease_expires_at)
            .bind(job.cancel_requested_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_job(
        &self,
        id: &str,
        status: &str,
        progress: Option<i64>,
        message: Option<&str>,
        result: Option<&serde_json::Value>,
        error: Option<&serde_json::Value>,
    ) -> Result<()> {
        let now = now_ms();
        let finished = if matches!(status, "succeeded" | "failed" | "cancelled") {
            Some(now)
        } else {
            None
        };
        let started = if status == "running" { Some(now) } else { None };
        sqlx::query("UPDATE jobs SET status = ?, progress = COALESCE(?, progress), message = COALESCE(?, message), result_json = COALESCE(?, result_json), error_json = COALESCE(?, error_json), started_at = COALESCE(started_at, ?), finished_at = COALESCE(?, finished_at) WHERE id = ?")
            .bind(status).bind(progress).bind(message)
            .bind(result.map(|v| serde_json::to_string(v).unwrap_or_default()))
            .bind(error.map(|v| serde_json::to_string(v).unwrap_or_default()))
            .bind(started).bind(finished).bind(id)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn get_job(&self, id: &str) -> Result<Option<JobRow>> {
        let row = sqlx::query("SELECT * FROM jobs WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_job).transpose()
    }
    pub async fn list_jobs(&self, limit: i64, host_id: Option<&str>) -> Result<Vec<JobRow>> {
        let rows = if let Some(h) = host_id {
            sqlx::query("SELECT * FROM jobs WHERE host_id = ? ORDER BY created_at DESC LIMIT ?")
                .bind(h)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM jobs ORDER BY created_at DESC LIMIT ?")
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_job).collect()
    }

    /// Atomically claim the oldest queued job for execution.
    pub async fn claim_next_job(&self, lease_ms: i64) -> Result<Option<JobRow>> {
        for _ in 0..4 {
            let row = sqlx::query(
                "SELECT * FROM jobs WHERE status = 'queued' ORDER BY created_at ASC LIMIT 1",
            )
            .fetch_optional(&self.pool)
            .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            let job = Self::map_job(&row)?;
            let now = now_ms();
            let res = sqlx::query("UPDATE jobs SET status = 'running', started_at = COALESCE(started_at, ?), lease_expires_at = ?, attempt = attempt + 1, message = COALESCE(message, 'running') WHERE id = ? AND status = 'queued'")
                .bind(now)
                .bind(now + lease_ms.max(1000))
                .bind(&job.id)
                .execute(&self.pool)
                .await?;
            if res.rows_affected() == 1 {
                return self.get_job(&job.id).await;
            }
        }
        Ok(None)
    }

    /// Request cancellation: queued jobs become cancelled immediately; running ones
    /// become cancelling and are finalized by the scheduler after the current step.
    pub async fn request_job_cancel(&self, id: &str) -> Result<Option<JobRow>> {
        let Some(job) = self.get_job(id).await? else {
            return Ok(None);
        };
        if matches!(job.status.as_str(), "succeeded" | "failed" | "cancelled") {
            return Ok(Some(job));
        }
        let now = now_ms();
        if job.status == "queued" {
            sqlx::query("UPDATE jobs SET status = 'cancelled', cancel_requested_at = ?, finished_at = ?, message = 'cancelled before start' WHERE id = ? AND status = 'queued'")
                .bind(now)
                .bind(now)
                .bind(id)
                .execute(&self.pool)
                .await?;
        } else if job.status == "running" || job.status == "cancelling" {
            sqlx::query("UPDATE jobs SET status = 'cancelling', cancel_requested_at = ? WHERE id = ? AND status IN ('running', 'cancelling')")
                .bind(now)
                .bind(id)
                .execute(&self.pool)
                .await?;
        } else {
            // reconciling: remember cancellation; reconciliation finalizes it.
            sqlx::query(
                "UPDATE jobs SET cancel_requested_at = ? WHERE id = ? AND status = 'reconciling'",
            )
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        }
        self.get_job(id).await
    }

    /// On server startup, transition unfinished running/cancelling jobs to reconciling.
    pub async fn mark_jobs_reconciling(&self) -> Result<u64> {
        let res = sqlx::query("UPDATE jobs SET status = 'reconciling', lease_expires_at = NULL, message = 'reconciling after server restart' WHERE status IN ('running', 'cancelling')")
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn list_reconciling_jobs(&self, limit: i64) -> Result<Vec<JobRow>> {
        let rows = sqlx::query(
            "SELECT * FROM jobs WHERE status = 'reconciling' ORDER BY created_at ASC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_job).collect()
    }

    pub async fn append_job_log(&self, job_id: &str, stream: &str, line: &str) -> Result<i64> {
        let row = sqlx::query("SELECT COALESCE(MAX(seq), 0) AS m FROM job_logs WHERE job_id = ?")
            .bind(job_id)
            .fetch_one(&self.pool)
            .await?;
        let seq = row.try_get::<i64, _>("m")? + 1;
        sqlx::query("INSERT INTO job_logs (job_id, seq, ts, stream, line) VALUES (?, ?, ?, ?, ?)")
            .bind(job_id)
            .bind(seq)
            .bind(now_ms())
            .bind(stream)
            .bind(line)
            .execute(&self.pool)
            .await?;
        Ok(seq)
    }
    pub async fn list_job_logs(
        &self,
        job_id: &str,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<JobLogRow>> {
        let rows = sqlx::query(
            "SELECT * FROM job_logs WHERE job_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?",
        )
        .bind(job_id)
        .bind(after_seq)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(JobLogRow {
                    seq: r.try_get("seq")?,
                    ts: r.try_get("ts")?,
                    stream: r.try_get("stream")?,
                    line: r.try_get("line")?,
                })
            })
            .collect()
    }

    // ---- settings ----
    pub async fn get_setting(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let row = sqlx::query("SELECT value_json FROM settings WHERE setting_key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row
            .and_then(|r| r.try_get::<String, _>("value_json").ok())
            .and_then(|s| serde_json::from_str(&s).ok()))
    }
    pub async fn set_setting(
        &self,
        key: &str,
        value: &serde_json::Value,
        updated_by: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        sqlx::query("DELETE FROM settings WHERE setting_key = ?")
            .bind(key)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO settings (setting_key, value_json, updated_at, updated_by) VALUES (?, ?, ?, ?)")
            .bind(key).bind(serde_json::to_string(value).unwrap_or_default()).bind(now).bind(updated_by)
            .execute(&self.pool).await?;
        Ok(())
    }

    // ---- hosts ----
    pub async fn list_hosts(&self) -> Result<Vec<HostRow>> {
        let rows = sqlx::query("SELECT * FROM hosts ORDER BY id ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(HostRow {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    status: r.try_get("status")?,
                    transport: r.try_get("transport")?,
                    os_info: json_opt(r.try_get("os_info_json")?),
                    agent_version: r.try_get("agent_version")?,
                    last_seen_at: r.try_get("last_seen_at")?,
                    host_group_id: r.try_get("host_group_id")?,
                })
            })
            .collect()
    }
    pub async fn get_host(&self, id: &str) -> Result<Option<HostRow>> {
        Ok(self.list_hosts().await?.into_iter().find(|h| h.id == id))
    }
    pub async fn update_host_status(
        &self,
        id: &str,
        status: &str,
        os_info: Option<&serde_json::Value>,
        agent_version: Option<&str>,
        last_seen_at: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE hosts SET status = ?, os_info_json = ?, agent_version = ?, last_seen_at = ?, updated_at = ? WHERE id = ?")
            .bind(status).bind(os_info.map(|v| serde_json::to_string(v).unwrap_or_default()))
            .bind(agent_version).bind(last_seen_at).bind(now_ms()).bind(id)
            .execute(&self.pool).await?;
        Ok(())
    }

    // ---- sites ----
    pub async fn list_sites(&self, host_id: Option<&str>) -> Result<Vec<SiteRow>> {
        let rows = if let Some(h) = host_id {
            sqlx::query("SELECT * FROM sites WHERE host_id = ? ORDER BY created_at DESC")
                .bind(h)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM sites ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter()
            .map(|r| {
                Ok(SiteRow {
                    id: r.try_get("id")?,
                    host_id: r.try_get("host_id")?,
                    name: r.try_get("name")?,
                    kind: r.try_get("kind")?,
                    domains: serde_json::from_str(&r.try_get::<String, _>("domains_json")?)
                        .unwrap_or_default(),
                    listen_port: r.try_get::<i64, _>("listen_port")? as u16,
                    root_path: r.try_get("root_path")?,
                    upstream: r.try_get("upstream")?,
                    ssl_enabled: parse_bool_i64(r.try_get::<i64, _>("ssl_enabled")?),
                    status: r.try_get("status")?,
                    last_error: r.try_get("last_error")?,
                    created_at: r.try_get("created_at")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
    pub async fn insert_site(&self, s: &SiteRow) -> Result<()> {
        sqlx::query("INSERT INTO sites (id, host_id, name, kind, domains_json, listen_port, root_path, upstream, ssl_enabled, status, last_error, created_at, updated_at, version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)")
            .bind(&s.id).bind(&s.host_id).bind(&s.name).bind(&s.kind).bind(serde_json::to_string(&s.domains).unwrap_or_default())
            .bind(s.listen_port as i64).bind(&s.root_path).bind(&s.upstream).bind(if s.ssl_enabled {1i64} else {0i64})
            .bind(&s.status).bind(&s.last_error).bind(s.created_at).bind(s.updated_at)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn delete_site(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM site_states WHERE site_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM site_versions WHERE site_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM sites WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_site(&self, id: &str) -> Result<Option<SiteRow>> {
        let rows = self.list_sites(None).await?;
        Ok(rows.into_iter().find(|s| s.id == id))
    }

    pub async fn update_site(&self, s: &SiteRow) -> Result<bool> {
        let res = sqlx::query("UPDATE sites SET name = ?, kind = ?, domains_json = ?, listen_port = ?, root_path = ?, upstream = ?, ssl_enabled = ?, status = ?, last_error = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(&s.name)
            .bind(&s.kind)
            .bind(serde_json::to_string(&s.domains).unwrap_or_default())
            .bind(s.listen_port as i64)
            .bind(&s.root_path)
            .bind(&s.upstream)
            .bind(if s.ssl_enabled { 1i64 } else { 0i64 })
            .bind(&s.status)
            .bind(&s.last_error)
            .bind(s.updated_at)
            .bind(&s.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn set_site_status(
        &self,
        id: &str,
        status: &str,
        last_error: Option<&str>,
    ) -> Result<()> {
        sqlx::query("UPDATE sites SET status = ?, last_error = ?, updated_at = ? WHERE id = ?")
            .bind(status)
            .bind(last_error)
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_site_state(&self, site_id: &str) -> Result<Option<SiteStateRow>> {
        let row = sqlx::query("SELECT * FROM site_states WHERE site_id = ?")
            .bind(site_id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SiteStateRow {
                site_id: r.try_get("site_id")?,
                certificate_id: r.try_get("certificate_id")?,
                options: r
                    .try_get::<Option<String>, _>("options_json")?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_else(|| serde_json::json!({})),
                desired_config_hash: r.try_get("desired_config_hash")?,
                observed_config_hash: r.try_get("observed_config_hash")?,
                drift: parse_bool_i64(r.try_get::<i64, _>("drift")?),
                updated_at: r.try_get("updated_at")?,
            })),
        }
    }

    pub async fn upsert_site_state(&self, state: &SiteStateRow) -> Result<()> {
        sqlx::query("DELETE FROM site_states WHERE site_id = ?")
            .bind(&state.site_id)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO site_states (site_id, certificate_id, options_json, desired_config_hash, observed_config_hash, drift, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
            .bind(&state.site_id)
            .bind(&state.certificate_id)
            .bind(state.options.to_string())
            .bind(&state.desired_config_hash)
            .bind(&state.observed_config_hash)
            .bind(if state.drift { 1i64 } else { 0i64 })
            .bind(state.updated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn insert_site_version(&self, v: &SiteVersionRow) -> Result<()> {
        sqlx::query("INSERT INTO site_versions (id, site_id, version, config_hash, spec_json, action, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&v.id)
            .bind(&v.site_id)
            .bind(v.version)
            .bind(&v.config_hash)
            .bind(v.spec.to_string())
            .bind(&v.action)
            .bind(&v.created_by)
            .bind(v.created_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_site_versions(
        &self,
        site_id: &str,
        limit: i64,
    ) -> Result<Vec<SiteVersionRow>> {
        let rows = sqlx::query(
            "SELECT * FROM site_versions WHERE site_id = ? ORDER BY version DESC LIMIT ?",
        )
        .bind(site_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(SiteVersionRow {
                    id: r.try_get("id")?,
                    site_id: r.try_get("site_id")?,
                    version: r.try_get("version")?,
                    config_hash: r.try_get("config_hash")?,
                    spec: serde_json::from_str(&r.try_get::<String, _>("spec_json")?)
                        .unwrap_or_default(),
                    action: r.try_get("action")?,
                    created_by: r.try_get("created_by")?,
                    created_at: r.try_get("created_at")?,
                })
            })
            .collect()
    }

    pub async fn get_site_version(
        &self,
        site_id: &str,
        version: i64,
    ) -> Result<Option<SiteVersionRow>> {
        let row = sqlx::query("SELECT * FROM site_versions WHERE site_id = ? AND version = ?")
            .bind(site_id)
            .bind(version)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(SiteVersionRow {
                id: r.try_get("id")?,
                site_id: r.try_get("site_id")?,
                version: r.try_get("version")?,
                config_hash: r.try_get("config_hash")?,
                spec: serde_json::from_str(&r.try_get::<String, _>("spec_json")?)
                    .unwrap_or_default(),
                action: r.try_get("action")?,
                created_by: r.try_get("created_by")?,
                created_at: r.try_get("created_at")?,
            })),
        }
    }

    fn map_certificate(r: &sqlx::any::AnyRow) -> Result<CertificateRow> {
        Ok(CertificateRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            name: r.try_get("name")?,
            domains: serde_json::from_str(&r.try_get::<String, _>("domains_json")?)
                .unwrap_or_default(),
            source: r.try_get("source")?,
            issuer: r.try_get("issuer")?,
            not_before: r.try_get("not_before")?,
            not_after: r.try_get("not_after")?,
            key_secret_id: r.try_get("key_secret_id")?,
            acme_config: r
                .try_get::<Option<String>, _>("acme_config_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            auto_renew: parse_bool_i64(r.try_get::<i64, _>("auto_renew")?),
            status: r.try_get("status")?,
            observed: r
                .try_get::<Option<String>, _>("observed_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }

    pub async fn list_certificates(&self, host_id: Option<&str>) -> Result<Vec<CertificateRow>> {
        let rows = if let Some(h) = host_id {
            sqlx::query("SELECT * FROM certificates WHERE host_id = ? ORDER BY created_at DESC")
                .bind(h)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM certificates ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_certificate).collect()
    }

    pub async fn get_certificate(&self, id: &str) -> Result<Option<CertificateRow>> {
        let row = sqlx::query("SELECT * FROM certificates WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_certificate).transpose()
    }

    pub async fn insert_certificate(&self, c: &CertificateRow) -> Result<()> {
        sqlx::query("INSERT INTO certificates (id, host_id, name, domains_json, source, issuer, not_before, not_after, key_secret_id, acme_config_json, auto_renew, status, observed_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&c.id)
            .bind(&c.host_id)
            .bind(&c.name)
            .bind(serde_json::to_string(&c.domains).unwrap_or_default())
            .bind(&c.source)
            .bind(&c.issuer)
            .bind(c.not_before)
            .bind(c.not_after)
            .bind(&c.key_secret_id)
            .bind(c.acme_config.as_ref().map(|v| v.to_string()))
            .bind(if c.auto_renew { 1i64 } else { 0i64 })
            .bind(&c.status)
            .bind(c.observed.as_ref().map(|v| v.to_string()))
            .bind(c.created_at)
            .bind(c.updated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_certificate(&self, c: &CertificateRow) -> Result<bool> {
        let res = sqlx::query("UPDATE certificates SET name = ?, domains_json = ?, issuer = ?, not_before = ?, not_after = ?, auto_renew = ?, status = ?, observed_json = ?, updated_at = ? WHERE id = ?")
            .bind(&c.name)
            .bind(serde_json::to_string(&c.domains).unwrap_or_default())
            .bind(&c.issuer)
            .bind(c.not_before)
            .bind(c.not_after)
            .bind(if c.auto_renew { 1i64 } else { 0i64 })
            .bind(&c.status)
            .bind(c.observed.as_ref().map(|v| v.to_string()))
            .bind(c.updated_at)
            .bind(&c.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn delete_certificate(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM certificates WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    // ---- alerts ----
    pub async fn list_alert_rules(&self) -> Result<Vec<AlertRuleRow>> {
        let rows = sqlx::query("SELECT * FROM alert_rules ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(AlertRuleRow {
                    id: r.try_get("id")?,
                    name: r.try_get("name")?,
                    kind: r.try_get("kind")?,
                    host_selector: serde_json::from_str(
                        &r.try_get::<String, _>("host_selector_json")?,
                    )
                    .unwrap_or_default(),
                    target: serde_json::from_str(&r.try_get::<String, _>("target_json")?)
                        .unwrap_or_default(),
                    severity: r.try_get("severity")?,
                    channel_ids: serde_json::from_str(&r.try_get::<String, _>("channel_ids_json")?)
                        .unwrap_or_default(),
                    cooldown_secs: r.try_get("cooldown_secs")?,
                    enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
                    created_at: r.try_get("created_at")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
    pub async fn insert_alert_rule(&self, rule: &AlertRuleRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_rules (id, name, kind, host_selector_json, target_json, severity, channel_ids_json, cooldown_secs, enabled, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&rule.id).bind(&rule.name).bind(&rule.kind).bind(serde_json::to_string(&rule.host_selector).unwrap_or_default())
            .bind(serde_json::to_string(&rule.target).unwrap_or_default()).bind(&rule.severity)
            .bind(serde_json::to_string(&rule.channel_ids).unwrap_or_default()).bind(rule.cooldown_secs)
            .bind(if rule.enabled {1i64} else {0i64}).bind(rule.created_at).bind(rule.updated_at)
            .execute(&self.pool).await?;
        Ok(())
    }
    fn map_alert_rule(r: &sqlx::any::AnyRow) -> Result<AlertRuleRow> {
        Ok(AlertRuleRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            kind: r.try_get("kind")?,
            host_selector: serde_json::from_str(&r.try_get::<String, _>("host_selector_json")?)
                .unwrap_or_default(),
            target: serde_json::from_str(&r.try_get::<String, _>("target_json")?)
                .unwrap_or_default(),
            severity: r.try_get("severity")?,
            channel_ids: serde_json::from_str(&r.try_get::<String, _>("channel_ids_json")?)
                .unwrap_or_default(),
            cooldown_secs: r.try_get("cooldown_secs")?,
            enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }
    pub async fn get_alert_rule(&self, id: &str) -> Result<Option<AlertRuleRow>> {
        let row = sqlx::query("SELECT * FROM alert_rules WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_rule).transpose()
    }
    pub async fn update_alert_rule(&self, rule: &AlertRuleRow) -> Result<bool> {
        let res = sqlx::query("UPDATE alert_rules SET name = ?, kind = ?, host_selector_json = ?, target_json = ?, severity = ?, channel_ids_json = ?, cooldown_secs = ?, enabled = ?, updated_at = ? WHERE id = ?")
            .bind(&rule.name)
            .bind(&rule.kind)
            .bind(serde_json::to_string(&rule.host_selector).unwrap_or_default())
            .bind(serde_json::to_string(&rule.target).unwrap_or_default())
            .bind(&rule.severity)
            .bind(serde_json::to_string(&rule.channel_ids).unwrap_or_default())
            .bind(rule.cooldown_secs)
            .bind(if rule.enabled { 1i64 } else { 0i64 })
            .bind(rule.updated_at)
            .bind(&rule.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_alert_rule(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM alert_rules WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    fn map_alert_channel(r: &sqlx::any::AnyRow) -> Result<AlertChannelRow> {
        Ok(AlertChannelRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            kind: r.try_get("kind")?,
            config: serde_json::from_str(&r.try_get::<String, _>("config_json")?)
                .unwrap_or_default(),
            config_secret_id: r.try_get("config_secret_id")?,
            enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }
    pub async fn list_alert_channels(&self) -> Result<Vec<AlertChannelRow>> {
        let rows = sqlx::query("SELECT * FROM alert_channels ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_alert_channel).collect()
    }
    pub async fn insert_alert_channel(&self, c: &AlertChannelRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_channels (id, name, kind, config_json, config_secret_id, enabled, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&c.id).bind(&c.name).bind(&c.kind).bind(serde_json::to_string(&c.config).unwrap_or_default())
            .bind(&c.config_secret_id)
            .bind(if c.enabled {1i64} else {0i64}).bind(c.created_at).bind(c.updated_at)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn update_alert_channel(&self, c: &AlertChannelRow) -> Result<bool> {
        let res = sqlx::query("UPDATE alert_channels SET name = ?, kind = ?, config_json = ?, config_secret_id = ?, enabled = ?, updated_at = ? WHERE id = ?")
            .bind(&c.name)
            .bind(&c.kind)
            .bind(serde_json::to_string(&c.config).unwrap_or_default())
            .bind(&c.config_secret_id)
            .bind(if c.enabled { 1i64 } else { 0i64 })
            .bind(c.updated_at)
            .bind(&c.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_alert_channel(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM alert_channels WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    fn map_alert_event(r: &sqlx::any::AnyRow) -> Result<AlertEventRow> {
        Ok(AlertEventRow {
            id: r.try_get("id")?,
            rule_id: r.try_get("rule_id")?,
            host_id: r.try_get("host_id")?,
            fingerprint: r.try_get("fingerprint")?,
            severity: r.try_get("severity")?,
            status: r.try_get("status")?,
            title: r.try_get("title")?,
            summary: r.try_get("summary")?,
            detail: json_opt(r.try_get("detail_json")?),
            started_at: r.try_get("started_at")?,
            resolved_at: r.try_get("resolved_at")?,
            last_notified_at: r.try_get("last_notified_at")?,
            notify_count: r.try_get("notify_count")?,
        })
    }
    pub async fn list_alert_events(&self) -> Result<Vec<AlertEventRow>> {
        let rows = sqlx::query("SELECT * FROM alert_events ORDER BY started_at DESC LIMIT 200")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_alert_event).collect()
    }
    pub async fn list_active_alert_events(&self) -> Result<Vec<AlertEventRow>> {
        let rows = sqlx::query(
            "SELECT * FROM alert_events WHERE status IN ('active', 'acknowledged') ORDER BY started_at ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_alert_event).collect()
    }
    pub async fn list_alert_events_filtered(
        &self,
        status: Option<&str>,
        severity: Option<&str>,
        host_id: Option<&str>,
        from_ts: Option<i64>,
        to_ts: Option<i64>,
        limit: i64,
    ) -> Result<Vec<AlertEventRow>> {
        let mut sql = String::from("SELECT * FROM alert_events WHERE 1 = 1");
        if status.is_some() {
            sql.push_str(" AND status = ?");
        }
        if severity.is_some() {
            sql.push_str(" AND severity = ?");
        }
        if host_id.is_some() {
            sql.push_str(" AND host_id = ?");
        }
        if from_ts.is_some() {
            sql.push_str(" AND started_at >= ?");
        }
        if to_ts.is_some() {
            sql.push_str(" AND started_at <= ?");
        }
        sql.push_str(" ORDER BY started_at DESC LIMIT ?");
        let mut q = sqlx::query(&sql);
        if let Some(v) = status {
            q = q.bind(v);
        }
        if let Some(v) = severity {
            q = q.bind(v);
        }
        if let Some(v) = host_id {
            q = q.bind(v);
        }
        if let Some(v) = from_ts {
            q = q.bind(v);
        }
        if let Some(v) = to_ts {
            q = q.bind(v);
        }
        q = q.bind(limit);
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter().map(Self::map_alert_event).collect()
    }
    pub async fn get_alert_event(&self, id: &str) -> Result<Option<AlertEventRow>> {
        let row = sqlx::query("SELECT * FROM alert_events WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_event).transpose()
    }
    pub async fn get_active_alert_event(&self, fingerprint: &str) -> Result<Option<AlertEventRow>> {
        let row = sqlx::query("SELECT * FROM alert_events WHERE fingerprint = ? AND status IN ('active', 'acknowledged') ORDER BY started_at DESC LIMIT 1")
            .bind(fingerprint)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_event).transpose()
    }
    pub async fn ack_alert_event(&self, id: &str) -> Result<bool> {
        let res = sqlx::query(
            "UPDATE alert_events SET status = 'acknowledged' WHERE id = ? AND status = 'active'",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn insert_alert_event(&self, e: &AlertEventRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_events (id, rule_id, host_id, fingerprint, severity, status, title, summary, detail_json, started_at, resolved_at, last_notified_at, notify_count) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&e.id)
            .bind(&e.rule_id)
            .bind(&e.host_id)
            .bind(&e.fingerprint)
            .bind(&e.severity)
            .bind(&e.status)
            .bind(&e.title)
            .bind(&e.summary)
            .bind(e.detail.as_ref().map(|v| v.to_string()))
            .bind(e.started_at)
            .bind(e.resolved_at)
            .bind(e.last_notified_at)
            .bind(e.notify_count)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_alert_event_notified(
        &self,
        id: &str,
        last_notified_at: i64,
        notify_count: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE alert_events SET last_notified_at = ?, notify_count = ? WHERE id = ?")
            .bind(last_notified_at)
            .bind(notify_count)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn resolve_alert_event(&self, id: &str, resolved_at: i64) -> Result<()> {
        sqlx::query("UPDATE alert_events SET status = 'resolved', resolved_at = ? WHERE id = ? AND status IN ('active', 'acknowledged')")
            .bind(resolved_at)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn get_alert_channel(&self, id: &str) -> Result<Option<AlertChannelRow>> {
        let row = sqlx::query("SELECT * FROM alert_channels WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_alert_channel).transpose()
    }
    pub async fn insert_alert_delivery(&self, d: &AlertDeliveryRow) -> Result<()> {
        sqlx::query("INSERT INTO alert_deliveries (id, event_id, channel_id, status, attempt, response_code, error_message, created_at, finished_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&d.id)
            .bind(&d.event_id)
            .bind(&d.channel_id)
            .bind(&d.status)
            .bind(d.attempt)
            .bind(d.response_code)
            .bind(&d.error_message)
            .bind(d.created_at)
            .bind(d.finished_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_alert_deliveries(&self, event_id: &str) -> Result<Vec<AlertDeliveryRow>> {
        let rows = sqlx::query(
            "SELECT * FROM alert_deliveries WHERE event_id = ? ORDER BY created_at ASC",
        )
        .bind(event_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(AlertDeliveryRow {
                    id: r.try_get("id")?,
                    event_id: r.try_get("event_id")?,
                    channel_id: r.try_get("channel_id")?,
                    status: r.try_get("status")?,
                    attempt: r.try_get("attempt")?,
                    response_code: r.try_get("response_code")?,
                    error_message: r.try_get("error_message")?,
                    created_at: r.try_get("created_at")?,
                    finished_at: r.try_get("finished_at")?,
                })
            })
            .collect()
    }
    pub async fn list_all_alert_deliveries(&self, limit: i64) -> Result<Vec<AlertDeliveryRow>> {
        let rows = sqlx::query("SELECT * FROM alert_deliveries ORDER BY created_at DESC LIMIT ?")
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(AlertDeliveryRow {
                    id: r.try_get("id")?,
                    event_id: r.try_get("event_id")?,
                    channel_id: r.try_get("channel_id")?,
                    status: r.try_get("status")?,
                    attempt: r.try_get("attempt")?,
                    response_code: r.try_get("response_code")?,
                    error_message: r.try_get("error_message")?,
                    created_at: r.try_get("created_at")?,
                    finished_at: r.try_get("finished_at")?,
                })
            })
            .collect()
    }
    pub async fn latest_metric_rollup(&self, host_id: &str, metric: &str) -> Result<Option<f64>> {
        let row = sqlx::query("SELECT last FROM metric_rollups WHERE host_id = ? AND metric = ? ORDER BY ts DESC LIMIT 1")
            .bind(host_id)
            .bind(metric)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(r.try_get::<f64, _>("last")?)),
        }
    }

    pub async fn list_certificate_expiries(
        &self,
        host_id: &str,
    ) -> Result<Vec<CertificateExpiryRow>> {
        let rows = sqlx::query("SELECT id, host_id, name, not_after FROM certificates WHERE host_id = ? AND not_after IS NOT NULL ORDER BY not_after ASC")
            .bind(host_id)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(CertificateExpiryRow {
                    id: r.try_get("id")?,
                    host_id: r.try_get("host_id")?,
                    name: r.try_get("name")?,
                    not_after: r.try_get("not_after")?,
                })
            })
            .collect()
    }

    // ---- database instances / accounts ----
    fn map_database_instance(r: &sqlx::any::AnyRow) -> Result<DatabaseInstanceRow> {
        Ok(DatabaseInstanceRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            engine: r.try_get("engine")?,
            version: r.try_get("version")?,
            name: r.try_get("name")?,
            listen_host: r.try_get("listen_host")?,
            port: r.try_get::<i64, _>("port")? as u16,
            service_name: r.try_get("service_name")?,
            managed: r.try_get("managed")?,
            status: r.try_get("status")?,
            admin_user: r.try_get("admin_user")?,
            admin_secret_id: r.try_get("admin_secret_id")?,
            config: r
                .try_get::<Option<String>, _>("config_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            observed: r
                .try_get::<Option<String>, _>("observed_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            last_checked_at: r.try_get("last_checked_at")?,
            last_error: r.try_get("last_error")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
            row_version: r.try_get("row_version")?,
        })
    }

    pub async fn list_database_instances(
        &self,
        host_id: Option<&str>,
    ) -> Result<Vec<DatabaseInstanceRow>> {
        let rows = if let Some(host) = host_id {
            sqlx::query(
                "SELECT * FROM database_instances WHERE host_id = ? ORDER BY created_at DESC",
            )
            .bind(host)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query("SELECT * FROM database_instances ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_database_instance).collect()
    }
    pub async fn get_database_instance(&self, id: &str) -> Result<Option<DatabaseInstanceRow>> {
        let row = sqlx::query("SELECT * FROM database_instances WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_database_instance).transpose()
    }
    pub async fn find_database_instance(
        &self,
        host_id: &str,
        engine: &str,
        port: u16,
    ) -> Result<Option<DatabaseInstanceRow>> {
        let row = sqlx::query(
            "SELECT * FROM database_instances WHERE host_id = ? AND engine = ? AND port = ?",
        )
        .bind(host_id)
        .bind(engine)
        .bind(port as i64)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(Self::map_database_instance).transpose()
    }
    pub async fn insert_database_instance(&self, d: &DatabaseInstanceRow) -> Result<()> {
        sqlx::query("INSERT INTO database_instances (id, host_id, engine, version, name, listen_host, port, service_name, managed, status, admin_user, admin_secret_id, config_json, observed_json, last_checked_at, last_error, created_at, updated_at, row_version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&d.id)
            .bind(&d.host_id)
            .bind(&d.engine)
            .bind(&d.version)
            .bind(&d.name)
            .bind(&d.listen_host)
            .bind(d.port as i64)
            .bind(&d.service_name)
            .bind(&d.managed)
            .bind(&d.status)
            .bind(&d.admin_user)
            .bind(&d.admin_secret_id)
            .bind(d.config.as_ref().map(|v| v.to_string()))
            .bind(d.observed.as_ref().map(|v| v.to_string()))
            .bind(d.last_checked_at)
            .bind(&d.last_error)
            .bind(d.created_at)
            .bind(d.updated_at)
            .bind(d.row_version)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_database_instance(&self, d: &DatabaseInstanceRow) -> Result<bool> {
        let res = sqlx::query("UPDATE database_instances SET engine = ?, version = ?, name = ?, listen_host = ?, port = ?, service_name = ?, managed = ?, status = ?, admin_user = ?, admin_secret_id = ?, config_json = ?, observed_json = ?, last_checked_at = ?, last_error = ?, updated_at = ?, row_version = row_version + 1 WHERE id = ?")
            .bind(&d.engine)
            .bind(&d.version)
            .bind(&d.name)
            .bind(&d.listen_host)
            .bind(d.port as i64)
            .bind(&d.service_name)
            .bind(&d.managed)
            .bind(&d.status)
            .bind(&d.admin_user)
            .bind(&d.admin_secret_id)
            .bind(d.config.as_ref().map(|v| v.to_string()))
            .bind(d.observed.as_ref().map(|v| v.to_string()))
            .bind(d.last_checked_at)
            .bind(&d.last_error)
            .bind(d.updated_at)
            .bind(&d.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_database_instance(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM database_accounts WHERE instance_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM database_instances WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    fn map_database_account(r: &sqlx::any::AnyRow) -> Result<DatabaseAccountRow> {
        Ok(DatabaseAccountRow {
            id: r.try_get("id")?,
            instance_id: r.try_get("instance_id")?,
            username: r.try_get("username")?,
            kind: r.try_get("kind")?,
            database_name: r.try_get("database_name")?,
            privileges: r
                .try_get::<Option<String>, _>("privileges_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            secret_id: r.try_get("secret_id")?,
            created_at: r.try_get("created_at")?,
        })
    }
    pub async fn list_database_accounts(
        &self,
        instance_id: &str,
    ) -> Result<Vec<DatabaseAccountRow>> {
        let rows = sqlx::query(
            "SELECT * FROM database_accounts WHERE instance_id = ? ORDER BY created_at ASC",
        )
        .bind(instance_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_database_account).collect()
    }
    pub async fn get_database_account(&self, id: &str) -> Result<Option<DatabaseAccountRow>> {
        let row = sqlx::query("SELECT * FROM database_accounts WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_database_account).transpose()
    }
    pub async fn insert_database_account(&self, a: &DatabaseAccountRow) -> Result<()> {
        sqlx::query("INSERT INTO database_accounts (id, instance_id, username, kind, database_name, privileges_json, secret_id, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&a.id)
            .bind(&a.instance_id)
            .bind(&a.username)
            .bind(&a.kind)
            .bind(&a.database_name)
            .bind(a.privileges.as_ref().map(|v| v.to_string()))
            .bind(&a.secret_id)
            .bind(a.created_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_database_account(&self, a: &DatabaseAccountRow) -> Result<bool> {
        let res = sqlx::query(
            "UPDATE database_accounts SET username = ?, kind = ?, database_name = ?, privileges_json = ?, secret_id = ? WHERE id = ?",
        )
        .bind(&a.username)
        .bind(&a.kind)
        .bind(&a.database_name)
        .bind(a.privileges.as_ref().map(|v| v.to_string()))
        .bind(&a.secret_id)
        .bind(&a.id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_database_account(&self, id: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM database_accounts WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    // ---- app store sources / snapshots / cache ----
    fn map_app_source(r: &sqlx::any::AnyRow) -> Result<AppSourceRow> {
        Ok(AppSourceRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            kind: r.try_get("kind")?,
            url: r.try_get("url")?,
            git_ref: r.try_get("git_ref")?,
            trust_mode: r.try_get("trust_mode")?,
            pinned_fingerprint: r.try_get("pinned_fingerprint")?,
            pending_fingerprint: r.try_get("pending_fingerprint")?,
            auth_secret_id: r.try_get("auth_secret_id")?,
            enabled: parse_bool_i64(r.try_get::<i64, _>("enabled")?),
            auto_sync: parse_bool_i64(r.try_get::<i64, _>("auto_sync")?),
            sync_interval_hours: r.try_get("sync_interval_hours")?,
            last_sync_at: r.try_get("last_sync_at")?,
            last_commit: r.try_get("last_commit")?,
            last_index_sha256: r.try_get("last_index_sha256")?,
            last_error: r.try_get("last_error")?,
            created_by: r.try_get("created_by")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }
    pub async fn list_app_sources(&self) -> Result<Vec<AppSourceRow>> {
        let rows = sqlx::query("SELECT * FROM app_sources ORDER BY CASE WHEN kind = 'official' THEN 0 ELSE 1 END, name ASC")
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(Self::map_app_source).collect()
    }
    pub async fn get_app_source(&self, id: &str) -> Result<Option<AppSourceRow>> {
        let row = sqlx::query("SELECT * FROM app_sources WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_app_source).transpose()
    }
    pub async fn insert_app_source(&self, s: &AppSourceRow) -> Result<()> {
        sqlx::query("INSERT INTO app_sources (id, name, kind, url, git_ref, trust_mode, pinned_fingerprint, pending_fingerprint, auth_secret_id, enabled, auto_sync, sync_interval_hours, last_sync_at, last_commit, last_index_sha256, last_error, created_by, created_at, updated_at, version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)")
            .bind(&s.id)
            .bind(&s.name)
            .bind(&s.kind)
            .bind(&s.url)
            .bind(&s.git_ref)
            .bind(&s.trust_mode)
            .bind(&s.pinned_fingerprint)
            .bind(&s.pending_fingerprint)
            .bind(&s.auth_secret_id)
            .bind(if s.enabled { 1i64 } else { 0i64 })
            .bind(if s.auto_sync { 1i64 } else { 0i64 })
            .bind(s.sync_interval_hours)
            .bind(s.last_sync_at)
            .bind(&s.last_commit)
            .bind(&s.last_index_sha256)
            .bind(&s.last_error)
            .bind(&s.created_by)
            .bind(s.created_at)
            .bind(s.updated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_app_source(&self, s: &AppSourceRow) -> Result<bool> {
        let res = sqlx::query("UPDATE app_sources SET name = ?, url = ?, git_ref = ?, trust_mode = ?, pinned_fingerprint = ?, pending_fingerprint = ?, auth_secret_id = ?, enabled = ?, auto_sync = ?, sync_interval_hours = ?, last_sync_at = ?, last_commit = ?, last_index_sha256 = ?, last_error = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(&s.name)
            .bind(&s.url)
            .bind(&s.git_ref)
            .bind(&s.trust_mode)
            .bind(&s.pinned_fingerprint)
            .bind(&s.pending_fingerprint)
            .bind(&s.auth_secret_id)
            .bind(if s.enabled { 1i64 } else { 0i64 })
            .bind(if s.auto_sync { 1i64 } else { 0i64 })
            .bind(s.sync_interval_hours)
            .bind(s.last_sync_at)
            .bind(&s.last_commit)
            .bind(&s.last_index_sha256)
            .bind(&s.last_error)
            .bind(s.updated_at)
            .bind(&s.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_app_source(&self, id: &str) -> Result<bool> {
        sqlx::query("DELETE FROM app_catalog_cache WHERE source_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM app_source_snapshots WHERE source_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        let res = sqlx::query("DELETE FROM app_sources WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    fn map_app_snapshot(r: &sqlx::any::AnyRow) -> Result<AppSourceSnapshotRow> {
        Ok(AppSourceSnapshotRow {
            id: r.try_get("id")?,
            source_id: r.try_get("source_id")?,
            commit_sha: r.try_get("commit_sha")?,
            index_sha256: r.try_get("index_sha256")?,
            store_meta: serde_json::from_str(&r.try_get::<String, _>("store_meta_json")?)
                .unwrap_or_default(),
            signature_status: r.try_get("signature_status")?,
            trusted_fingerprint: r.try_get("trusted_fingerprint")?,
            status: r.try_get("status")?,
            error: r.try_get("error")?,
            fetched_at: r.try_get("fetched_at")?,
            activated_at: r.try_get("activated_at")?,
        })
    }
    pub async fn insert_app_snapshot(&self, s: &AppSourceSnapshotRow) -> Result<()> {
        sqlx::query("INSERT INTO app_source_snapshots (id, source_id, commit_sha, index_sha256, store_meta_json, signature_status, trusted_fingerprint, status, error, fetched_at, activated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&s.id)
            .bind(&s.source_id)
            .bind(&s.commit_sha)
            .bind(&s.index_sha256)
            .bind(s.store_meta.to_string())
            .bind(&s.signature_status)
            .bind(&s.trusted_fingerprint)
            .bind(&s.status)
            .bind(&s.error)
            .bind(s.fetched_at)
            .bind(s.activated_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_app_snapshots(&self, source_id: &str) -> Result<Vec<AppSourceSnapshotRow>> {
        let rows = sqlx::query(
            "SELECT * FROM app_source_snapshots WHERE source_id = ? ORDER BY fetched_at DESC",
        )
        .bind(source_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(Self::map_app_snapshot).collect()
    }
    pub async fn activate_app_snapshot(
        &self,
        source_id: &str,
        snapshot_id: &str,
        now: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE app_source_snapshots SET status = 'superseded' WHERE source_id = ? AND status = 'active' AND id <> ?")
            .bind(source_id)
            .bind(snapshot_id)
            .execute(&self.pool)
            .await?;
        sqlx::query(
            "UPDATE app_source_snapshots SET status = 'active', activated_at = ? WHERE id = ?",
        )
        .bind(now)
        .bind(snapshot_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    pub async fn delete_app_snapshot(&self, id: &str) -> Result<bool> {
        sqlx::query("DELETE FROM app_catalog_cache WHERE snapshot_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        let res = sqlx::query("DELETE FROM app_source_snapshots WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn has_active_app_sync_job(&self, source_id: &str) -> Result<bool> {
        let row = sqlx::query("SELECT COUNT(*) AS cnt FROM jobs WHERE kind = 'app-store.sync' AND target_id = ? AND status IN ('queued', 'running', 'reconciling', 'cancelling')")
            .bind(source_id)
            .fetch_one(&self.pool)
            .await?;
        let cnt: i64 = row.try_get("cnt")?;
        Ok(cnt > 0)
    }

    pub async fn insert_app_catalog_row(&self, r: &AppCatalogCacheRow) -> Result<()> {
        sqlx::query("INSERT INTO app_catalog_cache (snapshot_id, source_id, app_id, version, name, summary, categories_json, icon_path, manifest_json, manifest_sha256, compose_sha256, min_rspanel_version, deprecated, signature_status, synced_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&r.snapshot_id)
            .bind(&r.source_id)
            .bind(&r.app_id)
            .bind(&r.version)
            .bind(&r.name)
            .bind(&r.summary)
            .bind(serde_json::to_string(&r.categories).unwrap_or_default())
            .bind(&r.icon_path)
            .bind(r.manifest.to_string())
            .bind(&r.manifest_sha256)
            .bind(&r.compose_sha256)
            .bind(&r.min_rspanel_version)
            .bind(if r.deprecated { 1i64 } else { 0i64 })
            .bind(&r.signature_status)
            .bind(r.synced_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_catalog_cache_active(
        &self,
        source_id: Option<&str>,
    ) -> Result<Vec<AppCatalogCacheRow>> {
        let sql = if source_id.is_some() {
            "SELECT c.* FROM app_catalog_cache c JOIN app_source_snapshots s ON c.snapshot_id = s.id AND s.status = 'active' JOIN app_sources src ON src.id = c.source_id AND src.enabled = 1 WHERE c.source_id = ? ORDER BY c.app_id ASC, c.version DESC"
        } else {
            "SELECT c.* FROM app_catalog_cache c JOIN app_source_snapshots s ON c.snapshot_id = s.id AND s.status = 'active' JOIN app_sources src ON src.id = c.source_id AND src.enabled = 1 ORDER BY c.app_id ASC, c.version DESC"
        };
        let mut q = sqlx::query(sql);
        if let Some(id) = source_id {
            q = q.bind(id);
        }
        let rows = q.fetch_all(&self.pool).await?;
        rows.iter()
            .map(|r| {
                Ok(AppCatalogCacheRow {
                    snapshot_id: r.try_get("snapshot_id")?,
                    source_id: r.try_get("source_id")?,
                    app_id: r.try_get("app_id")?,
                    version: r.try_get("version")?,
                    name: r.try_get("name")?,
                    summary: r.try_get("summary")?,
                    categories: serde_json::from_str(&r.try_get::<String, _>("categories_json")?)
                        .unwrap_or_default(),
                    icon_path: r.try_get("icon_path")?,
                    manifest: serde_json::from_str(&r.try_get::<String, _>("manifest_json")?)
                        .unwrap_or_default(),
                    manifest_sha256: r.try_get("manifest_sha256")?,
                    compose_sha256: r.try_get("compose_sha256")?,
                    min_rspanel_version: r.try_get("min_rspanel_version")?,
                    deprecated: parse_bool_i64(r.try_get::<i64, _>("deprecated")?),
                    signature_status: r.try_get("signature_status")?,
                    synced_at: r.try_get("synced_at")?,
                })
            })
            .collect()
    }

    pub async fn get_catalog_cache_row(
        &self,
        snapshot_id: &str,
        app_id: &str,
        version: &str,
    ) -> Result<Option<AppCatalogCacheRow>> {
        let row = sqlx::query(
            "SELECT * FROM app_catalog_cache WHERE snapshot_id = ? AND app_id = ? AND version = ?",
        )
        .bind(snapshot_id)
        .bind(app_id)
        .bind(version)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some(AppCatalogCacheRow {
                snapshot_id: r.try_get("snapshot_id")?,
                source_id: r.try_get("source_id")?,
                app_id: r.try_get("app_id")?,
                version: r.try_get("version")?,
                name: r.try_get("name")?,
                summary: r.try_get("summary")?,
                categories: serde_json::from_str(&r.try_get::<String, _>("categories_json")?)
                    .unwrap_or_default(),
                icon_path: r.try_get("icon_path")?,
                manifest: serde_json::from_str(&r.try_get::<String, _>("manifest_json")?)
                    .unwrap_or_default(),
                manifest_sha256: r.try_get("manifest_sha256")?,
                compose_sha256: r.try_get("compose_sha256")?,
                min_rspanel_version: r.try_get("min_rspanel_version")?,
                deprecated: parse_bool_i64(r.try_get::<i64, _>("deprecated")?),
                signature_status: r.try_get("signature_status")?,
                synced_at: r.try_get("synced_at")?,
            })),
        }
    }

    // ---- app stacks ----
    fn map_app_stack(r: &sqlx::any::AnyRow) -> Result<AppStackRow> {
        Ok(AppStackRow {
            id: r.try_get("id")?,
            host_id: r.try_get("host_id")?,
            name: r.try_get("name")?,
            compose_project: r.try_get("compose_project")?,
            app_template_id: r.try_get("app_template_id")?,
            app_template_version: r.try_get("app_template_version")?,
            source: r.try_get("source")?,
            status: r.try_get("status")?,
            compose_hash: r.try_get("compose_hash")?,
            health_status: r.try_get("health_status")?,
            last_error: r.try_get("last_error")?,
            observed: r
                .try_get::<Option<String>, _>("observed_json")?
                .and_then(|s| serde_json::from_str(&s).ok()),
            created_by: r.try_get("created_by")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
            source_id: r.try_get("source_id")?,
            source_snapshot_id: r.try_get("source_snapshot_id")?,
            template_manifest_sha256: r.try_get("template_manifest_sha256")?,
            template_compose_sha256: r.try_get("template_compose_sha256")?,
            source_commit: r.try_get("source_commit")?,
            compose_yaml: r.try_get("compose_yaml")?,
        })
    }
    pub async fn list_app_stacks(&self, host_id: Option<&str>) -> Result<Vec<AppStackRow>> {
        let rows = if let Some(host) = host_id {
            sqlx::query("SELECT * FROM app_stacks WHERE host_id = ? ORDER BY created_at DESC")
                .bind(host)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query("SELECT * FROM app_stacks ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter().map(Self::map_app_stack).collect()
    }
    pub async fn get_app_stack(&self, id: &str) -> Result<Option<AppStackRow>> {
        let row = sqlx::query("SELECT * FROM app_stacks WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_app_stack).transpose()
    }
    pub async fn get_app_stack_by_name(
        &self,
        host_id: &str,
        name: &str,
    ) -> Result<Option<AppStackRow>> {
        let row = sqlx::query("SELECT * FROM app_stacks WHERE host_id = ? AND name = ?")
            .bind(host_id)
            .bind(name)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(Self::map_app_stack).transpose()
    }
    pub async fn insert_app_stack(&self, s: &AppStackRow) -> Result<()> {
        sqlx::query("INSERT INTO app_stacks (id, host_id, name, compose_project, app_template_id, app_template_version, source, status, compose_hash, health_status, last_error, observed_json, created_by, created_at, updated_at, version, source_id, source_snapshot_id, template_manifest_sha256, template_compose_sha256, source_commit, compose_yaml) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?)")
            .bind(&s.id)
            .bind(&s.host_id)
            .bind(&s.name)
            .bind(&s.compose_project)
            .bind(&s.app_template_id)
            .bind(&s.app_template_version)
            .bind(&s.source)
            .bind(&s.status)
            .bind(&s.compose_hash)
            .bind(&s.health_status)
            .bind(&s.last_error)
            .bind(s.observed.as_ref().map(|v| v.to_string()))
            .bind(&s.created_by)
            .bind(s.created_at)
            .bind(s.updated_at)
            .bind(&s.source_id)
            .bind(&s.source_snapshot_id)
            .bind(&s.template_manifest_sha256)
            .bind(&s.template_compose_sha256)
            .bind(&s.source_commit)
            .bind(&s.compose_yaml)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn update_app_stack(&self, s: &AppStackRow) -> Result<bool> {
        let res = sqlx::query("UPDATE app_stacks SET name = ?, compose_project = ?, app_template_id = ?, app_template_version = ?, source = ?, status = ?, compose_hash = ?, health_status = ?, last_error = ?, observed_json = ?, source_id = ?, source_snapshot_id = ?, template_manifest_sha256 = ?, template_compose_sha256 = ?, source_commit = ?, compose_yaml = ?, updated_at = ?, version = version + 1 WHERE id = ?")
            .bind(&s.name)
            .bind(&s.compose_project)
            .bind(&s.app_template_id)
            .bind(&s.app_template_version)
            .bind(&s.source)
            .bind(&s.status)
            .bind(&s.compose_hash)
            .bind(&s.health_status)
            .bind(&s.last_error)
            .bind(s.observed.as_ref().map(|v| v.to_string()))
            .bind(&s.source_id)
            .bind(&s.source_snapshot_id)
            .bind(&s.template_manifest_sha256)
            .bind(&s.template_compose_sha256)
            .bind(&s.source_commit)
            .bind(&s.compose_yaml)
            .bind(s.updated_at)
            .bind(&s.id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
    pub async fn delete_app_stack(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM app_stack_variables WHERE stack_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM app_stacks WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn list_app_stack_variables(
        &self,
        stack_id: &str,
    ) -> Result<Vec<AppStackVariableRow>> {
        let rows = sqlx::query(
            "SELECT * FROM app_stack_variables WHERE stack_id = ? ORDER BY var_key ASC",
        )
        .bind(stack_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(AppStackVariableRow {
                    stack_id: r.try_get("stack_id")?,
                    var_key: r.try_get("var_key")?,
                    value: r
                        .try_get::<Option<String>, _>("value_json")?
                        .and_then(|s| serde_json::from_str(&s).ok()),
                    secret_id: r.try_get("secret_id")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
    pub async fn replace_app_stack_variables(
        &self,
        stack_id: &str,
        vars: &[AppStackVariableRow],
    ) -> Result<()> {
        sqlx::query("DELETE FROM app_stack_variables WHERE stack_id = ?")
            .bind(stack_id)
            .execute(&self.pool)
            .await?;
        for v in vars {
            sqlx::query("INSERT INTO app_stack_variables (stack_id, var_key, value_json, secret_id, updated_at) VALUES (?, ?, ?, ?, ?)")
                .bind(&v.stack_id)
                .bind(&v.var_key)
                .bind(v.value.as_ref().map(|x| x.to_string()))
                .bind(&v.secret_id)
                .bind(v.updated_at)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    // ---- plugins ----
    async fn plugin_permissions(&self, id: &str) -> Result<Vec<String>> {
        let perm_rows = sqlx::query(
            "SELECT permission FROM plugin_permissions WHERE plugin_id = ? ORDER BY permission ASC",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let mut permissions = Vec::new();
        for pr in perm_rows {
            permissions.push(pr.try_get::<String, _>("permission")?);
        }
        Ok(permissions)
    }

    fn plugin_from_row(&self, r: sqlx::any::AnyRow, permissions: Vec<String>) -> Result<PluginRow> {
        Ok(PluginRow {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            version: r.try_get("version")?,
            manifest_json: r.try_get("manifest_json")?,
            package_hash: r.try_get("package_hash")?,
            status: r.try_get("status")?,
            signature_status: r.try_get("signature_status")?,
            last_error: r.try_get("last_error")?,
            source: r.try_get("source")?,
            permissions,
            installed_at: r.try_get("installed_at")?,
            enabled_at: r.try_get("enabled_at")?,
            updated_at: r.try_get("updated_at")?,
        })
    }

    pub async fn list_plugins(&self) -> Result<Vec<PluginRow>> {
        let rows = sqlx::query("SELECT * FROM plugins ORDER BY name ASC")
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::new();
        for r in rows {
            let id: String = r.try_get("id")?;
            let permissions = self.plugin_permissions(&id).await?;
            out.push(self.plugin_from_row(r, permissions)?);
        }
        Ok(out)
    }

    pub async fn get_plugin(&self, id: &str) -> Result<Option<PluginRow>> {
        let row = sqlx::query("SELECT * FROM plugins WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => {
                let permissions = self.plugin_permissions(id).await?;
                Ok(Some(self.plugin_from_row(r, permissions)?))
            }
            None => Ok(None),
        }
    }

    pub async fn insert_plugin(&self, row: &PluginRow) -> Result<()> {
        sqlx::query("INSERT INTO plugins (id, name, version, manifest_json, package_hash, signature_status, status, installed_at, updated_at, enabled_at, last_error, source) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&row.id)
            .bind(&row.name)
            .bind(&row.version)
            .bind(&row.manifest_json)
            .bind(&row.package_hash)
            .bind(&row.signature_status)
            .bind(&row.status)
            .bind(row.installed_at)
            .bind(row.updated_at)
            .bind(row.enabled_at)
            .bind(&row.last_error)
            .bind(&row.source)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_plugin_metadata(&self, row: &PluginRow) -> Result<()> {
        sqlx::query("UPDATE plugins SET name = ?, version = ?, manifest_json = ?, package_hash = ?, signature_status = ?, status = ?, last_error = ?, source = ?, enabled_at = ?, updated_at = ? WHERE id = ?")
            .bind(&row.name)
            .bind(&row.version)
            .bind(&row.manifest_json)
            .bind(&row.package_hash)
            .bind(&row.signature_status)
            .bind(&row.status)
            .bind(&row.last_error)
            .bind(&row.source)
            .bind(row.enabled_at)
            .bind(row.updated_at)
            .bind(&row.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_plugin_status(
        &self,
        id: &str,
        status: &str,
        last_error: Option<&str>,
        enabled_at: Option<i64>,
    ) -> Result<()> {
        sqlx::query("UPDATE plugins SET status = ?, last_error = ?, enabled_at = ?, updated_at = ? WHERE id = ?")
            .bind(status)
            .bind(last_error)
            .bind(enabled_at)
            .bind(now_ms())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn replace_plugin_permissions(
        &self,
        plugin_id: &str,
        permissions: &[String],
        granted_by: Option<&str>,
    ) -> Result<()> {
        sqlx::query("DELETE FROM plugin_permissions WHERE plugin_id = ?")
            .bind(plugin_id)
            .execute(&self.pool)
            .await?;
        let now = now_ms();
        for p in permissions {
            sqlx::query("INSERT INTO plugin_permissions (plugin_id, permission, granted_by, granted_at) VALUES (?, ?, ?, ?)")
                .bind(plugin_id)
                .bind(p)
                .bind(granted_by)
                .bind(now)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn delete_plugin(&self, id: &str, purge_data: bool) -> Result<()> {
        sqlx::query("DELETE FROM plugin_permissions WHERE plugin_id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        if purge_data {
            sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = ?")
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        sqlx::query("DELETE FROM plugins WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_plugin_kv(&self, plugin_id: &str, key: &str) -> Result<Option<String>> {
        let row =
            sqlx::query("SELECT value_json FROM plugin_kv WHERE plugin_id = ? AND kv_key = ?")
                .bind(plugin_id)
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        match row {
            Some(r) => Ok(Some(r.try_get("value_json")?)),
            None => Ok(None),
        }
    }

    pub async fn plugin_kv_stats(&self, plugin_id: &str) -> Result<(i64, i64)> {
        let row = sqlx::query("SELECT COUNT(*) AS cnt, COALESCE(SUM(LENGTH(value_json)), 0) AS bytes FROM plugin_kv WHERE plugin_id = ?")
            .bind(plugin_id)
            .fetch_one(&self.pool)
            .await?;
        let cnt: i64 = row.try_get("cnt")?;
        let bytes: i64 = row.try_get("bytes")?;
        Ok((cnt, bytes))
    }

    pub async fn set_plugin_kv(&self, plugin_id: &str, key: &str, value: &str) -> Result<()> {
        let exists = sqlx::query("SELECT 1 FROM plugin_kv WHERE plugin_id = ? AND kv_key = ?")
            .bind(plugin_id)
            .bind(key)
            .fetch_optional(&self.pool)
            .await?
            .is_some();
        if exists {
            sqlx::query("UPDATE plugin_kv SET value_json = ?, updated_at = ? WHERE plugin_id = ? AND kv_key = ?")
                .bind(value)
                .bind(now_ms())
                .bind(plugin_id)
                .bind(key)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("INSERT INTO plugin_kv (plugin_id, kv_key, value_json, updated_at) VALUES (?, ?, ?, ?)")
                .bind(plugin_id)
                .bind(key)
                .bind(value)
                .bind(now_ms())
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn delete_plugin_kv(&self, plugin_id: &str, key: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = ? AND kv_key = ?")
            .bind(plugin_id)
            .bind(key)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_plugin_kv_keys(
        &self,
        plugin_id: &str,
        prefix: &str,
        limit: i64,
    ) -> Result<Vec<String>> {
        let pattern = format!("{}%", prefix.replace('%', "\\%").replace('_', "\\_"));
        let rows = sqlx::query("SELECT kv_key FROM plugin_kv WHERE plugin_id = ? AND kv_key LIKE ? ESCAPE '\\' ORDER BY kv_key ASC LIMIT ?")
            .bind(plugin_id)
            .bind(pattern)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.try_get("kv_key")?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn sqlite_migrate_and_crud() {
        let dir =
            std::env::temp_dir().join(format!("rspanel-storage-test-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("test.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        assert_eq!(store.count_users().await.unwrap(), 0);
        let now = now_ms();
        store
            .create_user("u1", "admin", "Admin", None, "hash", "active")
            .await
            .unwrap();
        store.assign_role("u1", "role-super-admin").await.unwrap();
        assert_eq!(store.count_users().await.unwrap(), 1);
        assert!(
            store
                .user_permissions("u1")
                .await
                .unwrap()
                .contains(&"*".to_string())
        );
        let host = store.get_host("local").await.unwrap().unwrap();
        assert_eq!(host.id, "local");
        store.set_state("setup_token_hash", "abc").await.unwrap();
        assert_eq!(
            store
                .get_state("setup_token_hash")
                .await
                .unwrap()
                .as_deref(),
            Some("abc")
        );
        store
            .create_job(&JobRow {
                id: "j1".into(),
                host_id: "local".into(),
                kind: "host.service.action".into(),
                target_type: Some("service".into()),
                target_id: Some("nginx".into()),
                status: "queued".into(),
                progress: None,
                message: None,
                result_json: None,
                error_json: None,
                created_by: Some("u1".into()),
                created_at: now,
                started_at: None,
                finished_at: None,
                params: serde_json::json!({"unit": "nginx", "action": "restart"}),
                operation_id: Some("op-test".into()),
                fencing_token: Some("fence-test".into()),
                attempt: 1,
                cancel_requested_at: None,
                lease_expires_at: None,
            })
            .await
            .unwrap();
        store.append_job_log("j1", "system", "hello").await.unwrap();
        assert_eq!(store.list_job_logs("j1", 0, 10).await.unwrap().len(), 1);
        // Built-in roles are synced with the current permission contract.
        let roles = store.list_roles().await.unwrap();
        let viewer = roles.iter().find(|r| r.name == "viewer").unwrap();
        assert!(viewer.permissions.contains(&"logs:read".to_string()));
        // Access events are deduplicated by id and support pruning.
        let ev = AccessEventRow {
            id: "ev1".into(),
            ts: now - 10_000,
            host_id: "local".into(),
            kind: "panel_login".into(),
            username: Some("admin".into()),
            source_ip: Some("127.0.0.1".into()),
            source_port: None,
            target: Some("web".into()),
            result: "success".into(),
            session_ref: Some("s1".into()),
            request_id: None,
            detail: Some(serde_json::json!({"method":"password"})),
        };
        assert!(store.insert_access_event(&ev).await.unwrap());
        assert!(!store.insert_access_event(&ev).await.unwrap());
        assert_eq!(
            store
                .list_access_events(10, Some("local"), Some("panel_login"), None)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .list_access_events_range("local", now - 60_000, 100)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .list_access_events_range("local", now + 1, 100)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.prune_access_events_before(now).await.unwrap(), 1);
        assert_eq!(
            store
                .list_access_events(10, None, None, None)
                .await
                .unwrap()
                .len(),
            0
        );
        // Claim / cancel / recovery helpers
        let claimed = store.claim_next_job(60_000).await.unwrap().unwrap();
        assert_eq!(claimed.status, "running");
        assert_eq!(claimed.params["unit"], "nginx");
        let cancelling = store.request_job_cancel("j1").await.unwrap().unwrap();
        assert_eq!(cancelling.status, "cancelling");
        assert!(store.mark_jobs_reconciling().await.unwrap() >= 1);
        let rec = store.list_reconciling_jobs(10).await.unwrap();
        assert_eq!(rec[0].id, "j1");
        store
            .update_job("j1", "succeeded", Some(100), None, None, None)
            .await
            .unwrap();
        assert_eq!(store.prune_job_logs_before(now + 100_000).await.unwrap(), 1);
        assert_eq!(store.prune_jobs_before(now + 100_000).await.unwrap(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn api_tokens_sessions_profile_and_lockout() {
        let dir = std::env::temp_dir().join(format!(
            "rspanel-storage-auth-test-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("auth.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        let now = now_ms();
        store
            .create_user("u2", "alice", "Alice", None, "hash", "active")
            .await
            .unwrap();
        store.assign_role("u2", "role-operator").await.unwrap();
        store
            .create_session(
                "s1",
                "u2",
                "t1",
                "c1",
                now + 60_000,
                now + 60_000,
                None,
                None,
            )
            .await
            .unwrap();
        store
            .create_session(
                "s2",
                "u2",
                "t2",
                "c2",
                now + 60_000,
                now + 60_000,
                None,
                None,
            )
            .await
            .unwrap();
        store.revoke_other_sessions("u2", "s1").await.unwrap();
        let sessions = store.list_sessions("u2").await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "s1");
        assert!(!store.revoke_session_for_user("s2", "u2").await.unwrap());
        assert!(store.revoke_session_for_user("s1", "u2").await.unwrap());

        store
            .update_profile("u2", "Alice Updated", Some("alice@example.test"))
            .await
            .unwrap();
        let u = store.get_user_by_id("u2").await.unwrap().unwrap();
        assert_eq!(u.display_name, "Alice Updated");
        assert_eq!(u.email.as_deref(), Some("alice@example.test"));

        let (count, locked) = store.record_login_failure("u2", 2, 60_000).await.unwrap();
        assert_eq!(count, 1);
        assert!(locked.is_none());
        let (count, locked) = store.record_login_failure("u2", 2, 60_000).await.unwrap();
        assert_eq!(count, 2);
        assert!(locked.is_some());
        let (_, state_locked) = store.get_login_failure_state("u2").await.unwrap();
        assert!(state_locked.is_some());
        store.reset_login_failures("u2").await.unwrap();
        assert_eq!(
            store.get_login_failure_state("u2").await.unwrap(),
            (0, None)
        );

        store
            .create_api_token(
                "tok1",
                "u2",
                "ci",
                "hash1",
                &["host:read".to_string()],
                &serde_json::json!({"type":"all"}),
                None,
            )
            .await
            .unwrap();
        assert_eq!(store.list_api_tokens("u2").await.unwrap().len(), 1);
        assert!(
            store
                .get_api_token_by_hash("tok1", "wrong")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .get_api_token_by_hash("tok1", "hash1")
                .await
                .unwrap()
                .is_some()
        );
        store.touch_api_token("tok1").await.unwrap();
        assert!(
            store.list_api_tokens("u2").await.unwrap()[0]
                .last_used_at
                .is_some()
        );
        assert!(store.revoke_api_token("tok1", "u2").await.unwrap());
        assert!(
            store
                .get_api_token_by_hash("tok1", "hash1")
                .await
                .unwrap()
                .is_none()
        );

        store
            .create_secret(
                "sec1",
                "totp:alice",
                "totp",
                "ct",
                "nonce",
                1,
                "totp:sec1",
                Some("u2"),
            )
            .await
            .unwrap();
        let sec = store.get_secret("sec1").await.unwrap().unwrap();
        assert_eq!(sec.ciphertext, "ct");
        store.set_totp_pending("u2", "sec1").await.unwrap();
        let (enabled, sid, _, _) = store.get_totp_state("u2").await.unwrap();
        assert!(!enabled);
        assert_eq!(sid.as_deref(), Some("sec1"));
        store
            .enable_user_totp("u2", &serde_json::json!(["h1", "h2"]).to_string())
            .await
            .unwrap();
        let (enabled, _, _, _) = store.get_totp_state("u2").await.unwrap();
        assert!(enabled);
        store.set_totp_last_step("u2", 12345).await.unwrap();
        let (_, _, _, step) = store.get_totp_state("u2").await.unwrap();
        assert_eq!(step, Some(12345));
        assert!(store.use_recovery_code("u2", "h1").await.unwrap());
        assert!(!store.use_recovery_code("u2", "h1").await.unwrap());
        assert!(store.use_recovery_code("u2", "h2").await.unwrap());
        store.disable_user_totp("u2").await.unwrap();
        let (enabled, sid, codes, step) = store.get_totp_state("u2").await.unwrap();
        assert!(!enabled);
        assert!(sid.is_none() && codes.is_none() && step.is_none());
        store.delete_secret("sec1").await.unwrap();
        assert!(store.get_secret("sec1").await.unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn migrations_are_idempotent_and_app_stacks_crud() {
        let dir =
            std::env::temp_dir().join(format!("rspanel-storage-stack-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("stacks.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        // Legacy databases have 0001-0004 already applied; simulated by running
        // migrate again without recreating schema_migrations or tables.
        store.migrate().await.unwrap();
        let now = now_ms();
        let stack = AppStackRow {
            id: "s1".into(),
            host_id: "local".into(),
            name: "demo".into(),
            compose_project: "rp_s1".into(),
            app_template_id: Some("demo".into()),
            app_template_version: Some("1.0.0".into()),
            source: "template".into(),
            status: "installing".into(),
            compose_hash: None,
            health_status: None,
            last_error: None,
            observed: None,
            created_by: Some("u1".into()),
            created_at: now,
            updated_at: now,
            source_id: Some("official".into()),
            source_snapshot_id: Some("snap1".into()),
            template_manifest_sha256: Some("sha256:a".into()),
            template_compose_sha256: Some("sha256:b".into()),
            source_commit: Some("abc".into()),
            compose_yaml: None,
        };
        store.insert_app_stack(&stack).await.unwrap();
        assert_eq!(store.list_app_stacks(Some("local")).await.unwrap().len(), 1);
        assert!(
            store
                .get_app_stack_by_name("local", "demo")
                .await
                .unwrap()
                .is_some()
        );
        let vars = vec![
            AppStackVariableRow {
                stack_id: "s1".into(),
                var_key: "port".into(),
                value: Some(serde_json::json!(8080)),
                secret_id: None,
                updated_at: now,
            },
            AppStackVariableRow {
                stack_id: "s1".into(),
                var_key: "password".into(),
                value: None,
                secret_id: Some("sec1".into()),
                updated_at: now,
            },
        ];
        store
            .replace_app_stack_variables("s1", &vars)
            .await
            .unwrap();
        let listed = store.list_app_stack_variables("s1").await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].secret_id.as_deref(), Some("sec1"));
        let mut updated = stack.clone();
        updated.status = "running".into();
        assert!(store.update_app_stack(&updated).await.unwrap());
        assert_eq!(
            store.get_app_stack("s1").await.unwrap().unwrap().status,
            "running"
        );
        store.delete_app_stack("s1").await.unwrap();
        assert!(store.get_app_stack("s1").await.unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn metric_rollups_accumulate_query_and_prune() {
        let dir = std::env::temp_dir().join(format!(
            "rspanel-storage-metric-test-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("metric.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        let bucket = 60_000i64;
        let ts = 1_700_000_040_000i64 / bucket * bucket;
        store
            .record_metric_rollup("local", "cpu.usage_pct", "", bucket, ts, 10.0)
            .await
            .unwrap();
        store
            .record_metric_rollup("local", "cpu.usage_pct", "", bucket, ts, 30.0)
            .await
            .unwrap();
        let rows = store
            .query_metric_rollups("local", "cpu.usage_pct", bucket, ts, ts, 100)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].count, 2);
        assert_eq!(rows[0].avg, 20.0);
        assert_eq!(rows[0].min, 10.0);
        assert_eq!(rows[0].max, 30.0);
        assert_eq!(rows[0].last, 30.0);
        assert_eq!(
            store
                .prune_metric_rollups_before(bucket, ts + 1)
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .query_metric_rollups("local", "cpu.usage_pct", bucket, ts, ts, 100)
                .await
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn alert_rules_channels_events_and_deliveries() {
        let dir = std::env::temp_dir().join(format!(
            "rspanel-storage-alert-test-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("alert.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        let now = now_ms();
        let rule = AlertRuleRow {
            id: "rule-1".into(),
            name: "cpu high".into(),
            kind: "metric_threshold".into(),
            host_selector: serde_json::json!({"type":"host","id":"local"}),
            target: serde_json::json!({"metric":"cpu.usage_pct","operator":">","threshold":90.0}),
            severity: "warning".into(),
            channel_ids: vec!["ch-1".into()],
            cooldown_secs: 60,
            enabled: true,
            created_at: now,
            updated_at: now,
        };
        store.insert_alert_rule(&rule).await.unwrap();
        assert_eq!(
            store.get_alert_rule("rule-1").await.unwrap().unwrap().name,
            "cpu high"
        );
        let mut updated = rule.clone();
        updated.name = "cpu very high".into();
        updated.enabled = false;
        assert!(store.update_alert_rule(&updated).await.unwrap());
        let fetched = store.get_alert_rule("rule-1").await.unwrap().unwrap();
        assert_eq!(fetched.name, "cpu very high");
        assert!(!fetched.enabled);

        let channel = AlertChannelRow {
            id: "ch-1".into(),
            name: "hook".into(),
            kind: "webhook".into(),
            config: serde_json::json!({"url":"https://example.com/hook"}),
            config_secret_id: Some("sec-1".into()),
            enabled: true,
            created_at: now,
            updated_at: now,
        };
        store.insert_alert_channel(&channel).await.unwrap();
        let ch = store.get_alert_channel("ch-1").await.unwrap().unwrap();
        assert_eq!(ch.config_secret_id.as_deref(), Some("sec-1"));
        assert_eq!(store.list_alert_channels().await.unwrap().len(), 1);
        let mut ch2 = ch.clone();
        ch2.enabled = false;
        ch2.config_secret_id = None;
        assert!(store.update_alert_channel(&ch2).await.unwrap());
        assert_eq!(
            store
                .get_alert_channel("ch-1")
                .await
                .unwrap()
                .unwrap()
                .config_secret_id,
            None
        );

        for (id, status, severity, host, started) in [
            ("ev-1", "active", "warning", "local", now - 1000),
            ("ev-2", "resolved", "critical", "local", now - 500),
        ] {
            store
                .insert_alert_event(&AlertEventRow {
                    id: id.into(),
                    rule_id: Some("rule-1".into()),
                    host_id: Some(host.into()),
                    fingerprint: format!("fp-{id}"),
                    severity: severity.into(),
                    status: status.into(),
                    title: format!("title-{id}"),
                    summary: "summary".into(),
                    detail: Some(serde_json::json!({"x": 1})),
                    started_at: started,
                    resolved_at: None,
                    last_notified_at: Some(started),
                    notify_count: 1,
                })
                .await
                .unwrap();
        }
        let active = store.list_active_alert_events().await.unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, "ev-1");
        assert_eq!(active[0].detail.as_ref().unwrap()["x"], 1);
        assert_eq!(
            store
                .list_alert_events_filtered(
                    Some("resolved"),
                    Some("critical"),
                    Some("local"),
                    None,
                    None,
                    10
                )
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(store.ack_alert_event("ev-1").await.unwrap());
        let acked = store.get_alert_event("ev-1").await.unwrap().unwrap();
        assert_eq!(acked.status, "acknowledged");
        assert_eq!(store.list_active_alert_events().await.unwrap().len(), 1);
        store.resolve_alert_event("ev-1", now).await.unwrap();
        assert_eq!(
            store.get_alert_event("ev-1").await.unwrap().unwrap().status,
            "resolved"
        );
        assert!(store.list_active_alert_events().await.unwrap().is_empty());

        store
            .insert_alert_delivery(&AlertDeliveryRow {
                id: "d-1".into(),
                event_id: "ev-1".into(),
                channel_id: "ch-1".into(),
                status: "failed".into(),
                attempt: 1,
                response_code: Some(500),
                error_message: Some("boom".into()),
                created_at: now,
                finished_at: Some(now),
            })
            .await
            .unwrap();
        assert_eq!(store.list_alert_deliveries("ev-1").await.unwrap().len(), 1);
        assert_eq!(store.list_all_alert_deliveries(10).await.unwrap().len(), 1);
        assert!(store.delete_alert_rule("rule-1").await.unwrap());
        assert!(!store.delete_alert_rule("rule-1").await.unwrap());
        assert!(store.delete_alert_channel("ch-1").await.unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn site_versions_state_and_certificates() {
        let dir = std::env::temp_dir().join(format!(
            "rspanel-storage-site-cert-test-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("sitecert.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        let now = now_ms();
        let site = SiteRow {
            id: "site-1".into(),
            host_id: "local".into(),
            name: "demo".into(),
            kind: "static".into(),
            domains: vec!["example.com".into()],
            listen_port: 80,
            root_path: Some("/var/www/demo".into()),
            upstream: None,
            ssl_enabled: false,
            status: "synced".into(),
            last_error: None,
            created_at: now,
            updated_at: now,
        };
        store.insert_site(&site).await.unwrap();
        let mut changed = site.clone();
        changed.status = "drifted".into();
        changed.domains = vec!["example.com".into(), "www.example.com".into()];
        assert!(store.update_site(&changed).await.unwrap());
        let fetched = store.get_site("site-1").await.unwrap().unwrap();
        assert_eq!(fetched.status, "drifted");
        assert_eq!(fetched.domains.len(), 2);
        store
            .set_site_status("site-1", "synced", None)
            .await
            .unwrap();
        assert_eq!(
            store.get_site("site-1").await.unwrap().unwrap().status,
            "synced"
        );

        let state = SiteStateRow {
            site_id: "site-1".into(),
            certificate_id: Some("cert-1".into()),
            options: serde_json::json!({"gzip": true, "proxy_read_timeout": 30}),
            desired_config_hash: Some("hash-a".into()),
            observed_config_hash: Some("hash-b".into()),
            drift: true,
            updated_at: now,
        };
        store.upsert_site_state(&state).await.unwrap();
        let st = store.get_site_state("site-1").await.unwrap().unwrap();
        assert_eq!(st.certificate_id.as_deref(), Some("cert-1"));
        assert_eq!(st.options["gzip"], true);
        assert!(st.drift);

        for v in 1..=2i64 {
            store
                .insert_site_version(&SiteVersionRow {
                    id: format!("sv-{v}"),
                    site_id: "site-1".into(),
                    version: v,
                    config_hash: format!("hash-{v}"),
                    spec: serde_json::json!({"name":"demo","listen_port":80,"v":v}),
                    action: if v == 1 {
                        "create".into()
                    } else {
                        "update".into()
                    },
                    created_by: Some("admin".into()),
                    created_at: now + v,
                })
                .await
                .unwrap();
        }
        let versions = store.list_site_versions("site-1", 10).await.unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].version, 2);
        assert_eq!(
            store
                .get_site_version("site-1", 1)
                .await
                .unwrap()
                .unwrap()
                .spec["v"],
            1
        );

        let cert = CertificateRow {
            id: "cert-1".into(),
            host_id: "local".into(),
            name: "demo-cert".into(),
            domains: vec!["example.com".into(), "*.example.com".into()],
            source: "upload".into(),
            issuer: Some("CN=Example".into()),
            not_before: Some(now),
            not_after: Some(now + 30 * 86_400_000),
            key_secret_id: None,
            acme_config: None,
            auto_renew: false,
            status: "valid".into(),
            observed: Some(serde_json::json!({"fingerprint":"abc","has_private_key":true})),
            created_at: now,
            updated_at: now,
        };
        store.insert_certificate(&cert).await.unwrap();
        assert_eq!(
            store.list_certificates(Some("local")).await.unwrap().len(),
            1
        );
        let mut cert2 = store.get_certificate("cert-1").await.unwrap().unwrap();
        assert_eq!(cert2.domains.len(), 2);
        assert_eq!(cert2.observed.as_ref().unwrap()["has_private_key"], true);
        cert2.auto_renew = true;
        cert2.status = "expiring".into();
        assert!(store.update_certificate(&cert2).await.unwrap());
        assert_eq!(
            store
                .get_certificate("cert-1")
                .await
                .unwrap()
                .unwrap()
                .status,
            "expiring"
        );
        assert!(store.delete_certificate("cert-1").await.unwrap());
        assert!(store.get_certificate("cert-1").await.unwrap().is_none());

        store.delete_site("site-1").await.unwrap();
        assert!(store.get_site_state("site-1").await.unwrap().is_none());
        assert!(
            store
                .list_site_versions("site-1", 10)
                .await
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn app_sources_snapshots_and_catalog_cache() {
        let dir = std::env::temp_dir().join(format!(
            "rspanel-storage-appstore-test-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("appstore.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        let now = now_ms();
        let mut src = AppSourceRow {
            id: "official".into(),
            name: "Official".into(),
            kind: "official".into(),
            url: "https://github.com/DingWH03/rspanel-appstore.git".into(),
            git_ref: Some("main".into()),
            trust_mode: "pinned_key".into(),
            pinned_fingerprint: Some("sha256:abc".into()),
            pending_fingerprint: None,
            auth_secret_id: None,
            enabled: true,
            auto_sync: true,
            sync_interval_hours: 24,
            last_sync_at: None,
            last_commit: None,
            last_index_sha256: None,
            last_error: None,
            created_by: None,
            created_at: now,
            updated_at: now,
        };
        store.insert_app_source(&src).await.unwrap();
        assert_eq!(store.list_app_sources().await.unwrap().len(), 1);
        src.last_commit = Some("deadbeef".into());
        src.last_error = Some("x".into());
        assert!(store.update_app_source(&src).await.unwrap());
        assert_eq!(
            store
                .get_app_source("official")
                .await
                .unwrap()
                .unwrap()
                .last_commit
                .as_deref(),
            Some("deadbeef")
        );
        let snap = AppSourceSnapshotRow {
            id: "snap-1".into(),
            source_id: "official".into(),
            commit_sha: "deadbeef".into(),
            index_sha256: "sha256:idx".into(),
            store_meta: serde_json::json!({"store_id":"official"}),
            signature_status: "verified".into(),
            trusted_fingerprint: Some("sha256:abc".into()),
            status: "active".into(),
            error: None,
            fetched_at: now,
            activated_at: Some(now),
        };
        store.insert_app_snapshot(&snap).await.unwrap();
        let mut snap2 = snap.clone();
        snap2.id = "snap-2".into();
        snap2.status = "superseded".into();
        snap2.activated_at = None;
        store.insert_app_snapshot(&snap2).await.unwrap();
        store
            .activate_app_snapshot("official", "snap-1", now + 1)
            .await
            .unwrap();
        let snaps = store.list_app_snapshots("official").await.unwrap();
        assert_eq!(snaps.len(), 2);
        assert!(
            snaps
                .iter()
                .any(|s| s.id == "snap-1" && s.status == "active")
        );
        store
            .insert_app_catalog_row(&AppCatalogCacheRow {
                snapshot_id: "snap-1".into(),
                source_id: "official".into(),
                app_id: "redis".into(),
                version: "1.0.0".into(),
                name: "Redis".into(),
                summary: Some("cache".into()),
                categories: vec!["cache".into()],
                icon_path: Some("templates/redis/1.0.0/icon.svg".into()),
                manifest: serde_json::json!({"id":"redis","version":"1.0.0"}),
                manifest_sha256: "sha256:m".into(),
                compose_sha256: "sha256:c".into(),
                min_rspanel_version: "0.1.0".into(),
                deprecated: false,
                signature_status: "verified".into(),
                synced_at: now,
            })
            .await
            .unwrap();
        let catalog = store
            .list_catalog_cache_active(Some("official"))
            .await
            .unwrap();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].app_id, "redis");
        assert_eq!(catalog[0].categories, vec!["cache"]);
        assert!(store.delete_app_source("official").await.unwrap());
        assert!(
            store
                .list_catalog_cache_active(None)
                .await
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn database_instances_and_accounts_crud() {
        let dir = std::env::temp_dir().join(format!("rspanel-storage-db-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("dbres.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store.migrate().await.unwrap();
        let now = now_ms();
        let row = DatabaseInstanceRow {
            id: "d1".into(),
            host_id: "local".into(),
            engine: "postgresql".into(),
            version: None,
            name: "pg-main".into(),
            listen_host: "127.0.0.1".into(),
            port: 5432,
            service_name: Some("postgresql".into()),
            managed: "panel".into(),
            status: "installing".into(),
            admin_user: Some("postgres".into()),
            admin_secret_id: Some("sec-admin".into()),
            config: None,
            observed: None,
            last_checked_at: None,
            last_error: None,
            created_at: now,
            updated_at: now,
            row_version: 1,
        };
        store.insert_database_instance(&row).await.unwrap();
        assert_eq!(
            store
                .list_database_instances(Some("local"))
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .find_database_instance("local", "postgresql", 5432)
                .await
                .unwrap()
                .is_some()
        );
        let mut updated = row.clone();
        updated.status = "running".into();
        updated.version = Some("16".into());
        updated.observed = Some(serde_json::json!({"service_name":"postgresql"}));
        assert!(store.update_database_instance(&updated).await.unwrap());
        let got = store.get_database_instance("d1").await.unwrap().unwrap();
        assert_eq!(got.status, "running");
        assert_eq!(got.row_version, 2);
        let account = DatabaseAccountRow {
            id: "a1".into(),
            instance_id: "d1".into(),
            username: "appuser".into(),
            kind: "user".into(),
            database_name: Some("appdb".into()),
            privileges: Some(serde_json::json!({"host":"localhost","grants":[]})),
            secret_id: Some("sec-user".into()),
            created_at: now,
        };
        store.insert_database_account(&account).await.unwrap();
        let accounts = store.list_database_accounts("d1").await.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].username, "appuser");
        let mut account2 = account.clone();
        account2.secret_id = Some("sec-user-2".into());
        assert!(store.update_database_account(&account2).await.unwrap());
        assert_eq!(
            store
                .get_database_account("a1")
                .await
                .unwrap()
                .unwrap()
                .secret_id
                .as_deref(),
            Some("sec-user-2")
        );
        assert!(store.delete_database_account("a1").await.unwrap());
        store.insert_database_account(&account).await.unwrap();
        store.delete_database_instance("d1").await.unwrap();
        assert!(store.get_database_instance("d1").await.unwrap().is_none());
        assert!(store.list_database_accounts("d1").await.unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn plugin_rows_permissions_and_kv_crud() {
        let dir = std::env::temp_dir().join(format!(
            "rspanel-storage-plugin-test-{}",
            uuid::Uuid::now_v7()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}", dir.join("plugins.db").display());
        let store = Store::connect(&url, 2).await.unwrap();
        store.migrate().await.unwrap();
        let now = now_ms();
        let row = PluginRow {
            id: "com.example.test".into(),
            name: "Test Plugin".into(),
            version: "1.0.0".into(),
            manifest_json: "{}".into(),
            package_hash: "sha256:abc".into(),
            status: "installed".into(),
            signature_status: "unsigned".into(),
            last_error: None,
            source: "upload".into(),
            permissions: vec!["kv".into()],
            installed_at: now,
            enabled_at: None,
            updated_at: now,
        };
        store.insert_plugin(&row).await.unwrap();
        store
            .replace_plugin_permissions(
                "com.example.test",
                &["kv".into(), "notify".into()],
                Some("u1"),
            )
            .await
            .unwrap();
        let got = store.get_plugin("com.example.test").await.unwrap().unwrap();
        assert_eq!(got.permissions, vec!["kv", "notify"]);
        assert_eq!(got.status, "installed");
        store
            .update_plugin_status("com.example.test", "enabled", None, Some(now))
            .await
            .unwrap();
        let got = store.get_plugin("com.example.test").await.unwrap().unwrap();
        assert_eq!(got.status, "enabled");
        assert_eq!(got.enabled_at, Some(now));
        assert_eq!(store.list_plugins().await.unwrap().len(), 1);

        store
            .set_plugin_kv("com.example.test", "a", "hello")
            .await
            .unwrap();
        store
            .set_plugin_kv("com.example.test", "ab", "world")
            .await
            .unwrap();
        store
            .set_plugin_kv("com.example.test", "a", "hi")
            .await
            .unwrap();
        assert_eq!(
            store
                .get_plugin_kv("com.example.test", "a")
                .await
                .unwrap()
                .as_deref(),
            Some("hi")
        );
        let (count, bytes) = store.plugin_kv_stats("com.example.test").await.unwrap();
        assert_eq!(count, 2);
        assert_eq!(bytes, 7);
        let keys = store
            .list_plugin_kv_keys("com.example.test", "a", 10)
            .await
            .unwrap();
        assert_eq!(keys, vec!["a", "ab"]);
        assert!(
            store
                .delete_plugin_kv("com.example.test", "ab")
                .await
                .unwrap()
        );
        assert_eq!(
            store.plugin_kv_stats("com.example.test").await.unwrap().0,
            1
        );
        store.delete_plugin("com.example.test", true).await.unwrap();
        assert!(
            store
                .get_plugin("com.example.test")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .get_plugin_kv("com.example.test", "a")
                .await
                .unwrap()
                .is_none()
        );
    }
}
