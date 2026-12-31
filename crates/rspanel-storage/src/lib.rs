//! Metadata storage for RsPanel. Uses sqlx Any drivers so SQLite (default),
//! PostgreSQL and MySQL can be selected through `[database].url`.
use rspanel_core::ids::now_ms;
use rspanel_core::permissions as perms;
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

mod models;
pub use models::*;
pub(crate) use models::{json_opt, parse_bool_i64};
pub use store_idempotency::IdempotencyRow;

mod store_access_events;
mod store_alerts;
mod store_api_tokens;
mod store_appstacks;
mod store_appstore;
mod store_audit;
mod store_bootstrap;
mod store_databases;
mod store_hosts;
mod store_idempotency;
mod store_jobs;
mod store_metrics;
mod store_plugins;
mod store_secrets;
mod store_sessions;
mod store_settings;
mod store_sites;
mod store_users;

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
        let migrations: [(i64, &str); 7] = match self.kind {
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
                (
                    7,
                    include_str!("../migrations/sqlite/0007_idempotency_keys.sql"),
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
                (
                    7,
                    include_str!("../migrations/postgres/0007_idempotency_keys.sql"),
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
                (
                    7,
                    include_str!("../migrations/mysql/0007_idempotency_keys.sql"),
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
            let statements: Vec<&str> = sql
                .split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            // SQLite and PostgreSQL support transactional DDL: keep the migration and
            // its schema_migrations marker atomic so a terminated startup cannot leave
            // a partially applied migration behind.
            if matches!(self.kind, DbKind::Sqlite | DbKind::Postgres) {
                let mut tx = self.pool.begin().await?;
                for trimmed in &statements {
                    sqlx::query(trimmed).execute(&mut *tx).await.map_err(|e| {
                        StorageError::Invalid(format!(
                            "migration {version} failed: {e}: {}",
                            trimmed.chars().take(80).collect::<String>()
                        ))
                    })?;
                }
                sqlx::query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)")
                    .bind(version)
                    .bind(now_ms())
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            } else {
                // MySQL DDL implicitly commits; execute statements sequentially and
                // record the version only after all statements succeed.
                for trimmed in &statements {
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
}

#[cfg(test)]
mod tests;
