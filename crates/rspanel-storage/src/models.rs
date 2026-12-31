//! Row models and small serialization helpers.
use serde::{Deserialize, Serialize};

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

pub(crate) fn parse_bool_i64(v: i64) -> bool {
    v != 0
}
pub(crate) fn json_opt(raw: Option<String>) -> Option<serde_json::Value> {
    raw.and_then(|s| serde_json::from_str(&s).ok())
}
