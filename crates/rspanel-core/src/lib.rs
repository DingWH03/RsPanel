//! RsPanel core contracts: IDs, time, permissions, job status and configuration.
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use thiserror::Error;
use uuid::Uuid;

pub mod logging;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("config error: {0}")]
    Config(String),
    #[error("invalid value: {0}")]
    Invalid(String),
}

pub mod job_status {
    pub const QUEUED: &str = "queued";
    pub const RUNNING: &str = "running";
    pub const RECONCILING: &str = "reconciling";
    pub const CANCELLING: &str = "cancelling";
    pub const SUCCEEDED: &str = "succeeded";
    pub const FAILED: &str = "failed";
    pub const CANCELLED: &str = "cancelled";
}

pub mod ids {
    use super::*;

    pub fn new_id() -> String {
        Uuid::now_v7().to_string()
    }

    pub fn now_ms() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct HostId(pub String);

    impl HostId {
        pub fn local() -> Self {
            Self("local".to_string())
        }
        pub fn is_local(&self) -> bool {
            self.0 == "local"
        }
        pub fn as_str(&self) -> &str {
            &self.0
        }
    }

    impl fmt::Display for HostId {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }
}

pub mod permissions {
    pub const ALL: &[&str] = &[
        "hosts:read",
        "hosts:manage",
        "host:read",
        "host:manage",
        "terminal:use",
        "files:read",
        "files:write",
        "sites:read",
        "sites:manage",
        "databases:read",
        "databases:manage",
        "containers:read",
        "containers:manage",
        "apps:read",
        "apps:manage",
        "security:read",
        "security:manage",
        "users:read",
        "users:manage",
        "audit:read",
        "alerts:read",
        "alerts:manage",
        "plugins:read",
        "plugins:manage",
        "settings:read",
        "settings:manage",
        "secrets:reveal",
        "logs:read",
        "logs:manage",
        "scheduler:read",
        "scheduler:manage",
        "backups:read",
        "backups:manage",
    ];

    pub const SUPER_ADMIN: &str = "super_admin";
    pub const OPERATOR: &str = "operator";
    pub const VIEWER: &str = "viewer";

    pub fn builtin_roles() -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("role-super-admin", &["*"]),
            (
                "role-operator",
                &[
                    "hosts:read",
                    "host:read",
                    "host:manage",
                    "terminal:use",
                    "files:read",
                    "files:write",
                    "sites:read",
                    "sites:manage",
                    "databases:read",
                    "databases:manage",
                    "containers:read",
                    "containers:manage",
                    "apps:read",
                    "apps:manage",
                    "security:read",
                    "security:manage",
                    "audit:read",
                    "alerts:read",
                    "alerts:manage",
                    "plugins:read",
                    "settings:read",
                    "secrets:reveal",
                    "logs:read",
                    "logs:manage",
                    "scheduler:read",
                    "scheduler:manage",
                    "backups:read",
                    "backups:manage",
                ],
            ),
            (
                "role-viewer",
                &[
                    "hosts:read",
                    "host:read",
                    "files:read",
                    "sites:read",
                    "databases:read",
                    "containers:read",
                    "apps:read",
                    "security:read",
                    "users:read",
                    "audit:read",
                    "alerts:read",
                    "plugins:read",
                    "settings:read",
                    "logs:read",
                    "scheduler:read",
                    "backups:read",
                ],
            ),
        ]
    }

    pub fn role_names() -> [&'static str; 3] {
        [SUPER_ADMIN, OPERATOR, VIEWER]
    }

    pub fn has_permission(granted: &[String], required: &str) -> bool {
        granted.iter().any(|p| p == "*" || p == required)
    }
}

pub mod config {
    use super::*;
    use serde::Deserialize;

    fn default_true() -> bool {
        true
    }

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct ServerConfig {
        pub server: NetConfig,
        pub database: DatabaseConfig,
        pub agent: AgentClientConfig,
        pub agent_gateway: GatewayConfig,
        pub secrets: SecretsConfig,
        pub security: SecurityConfig,
        pub retention: RetentionConfig,
        pub plugin: PluginConfig,
        pub telemetry: TelemetryConfig,
        pub logging: LoggingConfig,
        pub terminal: AgentTerminalConfig,
        pub app_store: AppStoreConfig,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AppStoreConfig {
        pub official_url: String,
        pub official_ref: String,
        pub official_key_id: String,
        pub official_fingerprint: String,
        pub cache_dir: String,
    }
    impl Default for AppStoreConfig {
        fn default() -> Self {
            Self {
                official_url: "https://github.com/DingWH03/rspanel-appstore.git".into(),
                official_ref: "main".into(),
                official_key_id: "official-2026".into(),
                official_fingerprint:
                    "sha256:692a1a739107fd67e15a23de3a5d978fe64e00af27ddca58ee53288f418c2c8b".into(),
                cache_dir: "/var/lib/rspanel/server/appstore".into(),
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct NetConfig {
        pub bind: String,
        pub public_url: String,
        pub trusted_proxies: Vec<String>,
    }
    impl Default for NetConfig {
        fn default() -> Self {
            Self {
                bind: "127.0.0.1:7080".into(),
                public_url: "http://127.0.0.1:7080".into(),
                trusted_proxies: vec![],
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct DatabaseConfig {
        pub url: String,
        pub max_connections: u32,
        pub run_migrations: bool,
    }
    impl Default for DatabaseConfig {
        fn default() -> Self {
            Self {
                url: "sqlite:///var/lib/rspanel/server/rspanel.db".into(),
                max_connections: 8,
                run_migrations: true,
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentClientConfig {
        pub socket: String,
        pub request_timeout_ms: u64,
    }
    impl Default for AgentClientConfig {
        fn default() -> Self {
            Self {
                socket: "/run/rspanel/agent.sock".into(),
                request_timeout_ms: 10_000,
            }
        }
    }

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct GatewayConfig {
        pub enabled: bool,
        pub listen: String,
        pub public_url: String,
        pub tls_cert_file: String,
        pub tls_key_file: String,
        pub ca_cert_file: String,
        pub ca_key_file: String,
        pub enrollment_token_ttl_minutes: u64,
        pub heartbeat_interval_secs: u64,
        #[serde(default)]
        pub auto_approve_enrollment: bool,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct SecretsConfig {
        pub master_key_file: String,
    }
    impl Default for SecretsConfig {
        fn default() -> Self {
            Self {
                master_key_file: "/var/lib/rspanel/server/master.key".into(),
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct SecurityConfig {
        pub session_idle_minutes: u64,
        pub session_absolute_hours: u64,
        pub setup_token_ttl_hours: u64,
        pub cookie_secure: String,
        #[serde(default = "default_true")]
        pub allow_unsigned_plugins: bool,
    }
    impl Default for SecurityConfig {
        fn default() -> Self {
            Self {
                session_idle_minutes: 120,
                session_absolute_hours: 24,
                setup_token_ttl_hours: 24,
                cookie_secure: "auto".into(),
                allow_unsigned_plugins: true,
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct RetentionConfig {
        pub audit_days: u64,
        pub job_days: u64,
        pub job_log_days: u64,
        pub metric_1m_days: u64,
        pub metric_5m_days: u64,
        pub access_event_days: u64,
        pub site_log_days: u64,
    }
    impl Default for RetentionConfig {
        fn default() -> Self {
            Self {
                audit_days: 180,
                job_days: 30,
                job_log_days: 14,
                metric_1m_days: 7,
                metric_5m_days: 30,
                access_event_days: 90,
                site_log_days: 14,
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct PluginConfig {
        pub enabled: bool,
        pub root: String,
        pub max_memory_mb: u64,
        pub max_execution_ms: u64,
        pub trusted_signing_keys: Vec<String>,
    }
    impl Default for PluginConfig {
        fn default() -> Self {
            Self {
                enabled: true,
                root: "/var/lib/rspanel/plugins".into(),
                max_memory_mb: 64,
                max_execution_ms: 5000,
                trusted_signing_keys: vec![],
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct TelemetryConfig {
        pub log_level: String,
    }
    impl Default for TelemetryConfig {
        fn default() -> Self {
            Self {
                log_level: "info".into(),
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct LoggingConfig {
        pub dir: String,
        pub max_size_mb: u64,
        pub retention_days: u64,
        pub archive_max_mb: u64,
    }
    impl Default for LoggingConfig {
        fn default() -> Self {
            Self {
                dir: "/var/log/rspanel/server".into(),
                max_size_mb: 20,
                retention_days: 30,
                archive_max_mb: 512,
            }
        }
    }

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentConfig {
        pub socket: AgentSocketConfig,
        pub host: AgentHostConfig,
        pub remote: RemoteConfig,
        pub terminal: AgentTerminalConfig,
        pub files: AgentFilesConfig,
        pub sites: AgentSitesConfig,
        pub stacks: AgentStacksConfig,
        pub security: AgentSecurityConfig,
        pub log: AgentLogConfig,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentSocketConfig {
        pub path: String,
        pub allowed_uid: u32,
        pub mode: String,
    }
    impl Default for AgentSocketConfig {
        fn default() -> Self {
            Self {
                path: "/run/rspanel/agent.sock".into(),
                allowed_uid: 0,
                mode: "0660".into(),
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentHostConfig {
        pub host_id: String,
        pub metric_sample_interval_ms: u64,
        pub ring_buffer_seconds: u64,
        pub heartbeat_interval_secs: u64,
    }
    impl Default for AgentHostConfig {
        fn default() -> Self {
            Self {
                host_id: "local".into(),
                metric_sample_interval_ms: 1000,
                ring_buffer_seconds: 60,
                heartbeat_interval_secs: 10,
            }
        }
    }

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct RemoteConfig {
        pub enabled: bool,
        pub gateway_url: String,
        pub cert_file: String,
        pub key_file: String,
        pub ca_file: String,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentTerminalConfig {
        pub default_shell: String,
        pub idle_timeout_minutes: u64,
        pub max_session_hours: u64,
        pub max_sessions_per_user: u64,
    }
    impl Default for AgentTerminalConfig {
        fn default() -> Self {
            Self {
                default_shell: String::new(),
                idle_timeout_minutes: 30,
                max_session_hours: 8,
                max_sessions_per_user: 5,
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentFilesConfig {
        pub managed_root_mode: String,
        pub max_edit_bytes: u64,
        pub max_upload_bytes: u64,
    }
    impl Default for AgentFilesConfig {
        fn default() -> Self {
            Self {
                managed_root_mode: "host".into(),
                max_edit_bytes: 2_097_152,
                max_upload_bytes: 2_147_483_648,
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentSitesConfig {
        pub managed_include_dir: String,
        pub cert_dir: String,
        pub backup_dir: String,
        pub acme_root: String,
        pub acme_account_key: String,
        pub acme_allow_local: bool,
    }
    impl Default for AgentSitesConfig {
        fn default() -> Self {
            Self {
                managed_include_dir: String::new(),
                cert_dir: "/etc/rspanel/certs".into(),
                backup_dir: "/var/lib/rspanel/agent/sites/backups".into(),
                acme_root: "/var/www/rspanel-acme".into(),
                acme_account_key: "/var/lib/rspanel/agent/acme/account.key".into(),
                acme_allow_local: false,
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentStacksConfig {
        pub root: String,
    }
    impl Default for AgentStacksConfig {
        fn default() -> Self {
            Self {
                root: "/opt/rspanel/stacks".into(),
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentSecurityConfig {
        pub ssh_confirm_window_secs: u64,
    }
    impl Default for AgentSecurityConfig {
        fn default() -> Self {
            Self {
                ssh_confirm_window_secs: 60,
            }
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    pub struct AgentLogConfig {
        pub level: String,
        pub dir: String,
        pub file_enabled: bool,
        pub max_size_mb: u64,
        pub retention_days: u64,
        pub archive_max_mb: u64,
    }
    impl Default for AgentLogConfig {
        fn default() -> Self {
            Self {
                level: "info".into(),
                dir: "/var/log/rspanel/agent".into(),
                file_enabled: true,
                max_size_mb: 20,
                retention_days: 30,
                archive_max_mb: 512,
            }
        }
    }

    pub fn load_server_config(path: &Path) -> Result<ServerConfig, CoreError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| CoreError::Config(format!("{}: {e}", path.display())))?;
        toml::from_str(&text).map_err(|e| CoreError::Config(e.to_string()))
    }

    pub fn load_agent_config(path: &Path) -> Result<AgentConfig, CoreError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| CoreError::Config(format!("{}: {e}", path.display())))?;
        toml::from_str(&text).map_err(|e| CoreError::Config(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permissions_match() {
        let op: Vec<String> = permissions::builtin_roles()[1]
            .1
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(permissions::has_permission(&op, "host:read"));
        assert!(!permissions::has_permission(&op, "users:manage"));
        let admin = vec!["*".to_string()];
        assert!(permissions::has_permission(&admin, "anything:read"));
    }
    #[test]
    fn default_configs_parse() {
        let s = toml::from_str::<config::ServerConfig>("").unwrap();
        assert_eq!(s.server.bind, "127.0.0.1:7080");
        let a = toml::from_str::<config::AgentConfig>("").unwrap();
        assert_eq!(a.host.host_id, "local");
    }
}
