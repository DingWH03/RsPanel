#![recursion_limit = "512"]
//! Wire contracts shared by server, agent, gateway, CLI and frontend generation.
pub mod capability;
pub mod container_contract;
pub mod database_contract;
pub mod system_contract;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

pub const API_PREFIX: &str = "/api/v1";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FieldError {
    pub field: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProblemDetails {
    #[serde(rename = "type")]
    pub type_uri: String,
    pub title: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldError>,
}

impl ProblemDetails {
    pub fn new(status: u16, code: &str, title: &str, detail: impl Into<String>) -> Self {
        let slug = code.replace('_', "-");
        Self {
            type_uri: format!("https://rspanel.dev/problems/{slug}"),
            title: title.to_string(),
            status,
            detail: Some(detail.into()),
            code: code.to_string(),
            host_id: None,
            request_id: None,
            errors: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PageQuery {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

// ---------- Auth / RBAC ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SetupRequest {
    pub token: String,
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub totp: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UserDto {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub status: String,
    pub totp_enabled: bool,
    pub last_login_at: Option<i64>,
    pub created_at: i64,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RoleBindingDto {
    pub role_id: String,
    pub role_name: String,
    pub scope_type: String,
    pub scope_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuthMe {
    pub user: UserDto,
    pub permissions: Vec<String>,
    pub host_scope: String,
    pub roles: Vec<RoleBindingDto>,
    pub initialized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginResponse {
    pub user: UserDto,
    pub permissions: Vec<String>,
    pub csrf_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateUserRequest {
    pub username: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub password: String,
    pub role_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateUserRequest {
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub status: Option<String>,
    pub role_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ResetPasswordRequest {
    pub new_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RoleDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub built_in: bool,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateRoleRequest {
    pub name: String,
    pub description: Option<String>,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApiTokenDto {
    pub id: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub host_scope: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateTokenRequest {
    pub name: String,
    pub scopes: Option<Vec<String>>,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreatedTokenResponse {
    pub token: ApiTokenDto,
    pub secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SessionDto {
    pub id: String,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
    pub current: bool,
}

// ---------- Host / monitoring ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HostSummary {
    pub id: String,
    pub name: String,
    pub status: String,
    pub transport: String,
    pub agent_version: Option<String>,
    pub os_info: Option<Value>,
    pub last_seen_at: Option<i64>,
    pub host_group_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoadAvg {
    pub one: f64,
    pub five: f64,
    pub fifteen: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DiskUsage {
    pub mount: String,
    pub device: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub usage_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NetworkInterface {
    pub name: String,
    pub rx_bytes_total: u64,
    pub tx_bytes_total: u64,
    pub rx_rate_bps: f64,
    pub tx_rate_bps: f64,
    pub is_up: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HostOverview {
    pub host_id: String,
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub uptime_secs: u64,
    pub cpu_count: usize,
    pub cpu_model: String,
    pub cpu_usage_pct: f64,
    pub load: LoadAvg,
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    pub mem_available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub disks: Vec<DiskUsage>,
    pub networks: Vec<NetworkInterface>,
    pub process_count: usize,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MetricPoint {
    pub ts: i64,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MetricSeries {
    pub metric: String,
    pub unit: String,
    pub points: Vec<MetricPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProcessInfo {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    pub user: Option<String>,
    pub state: String,
    pub cpu_pct: f64,
    pub mem_rss_bytes: u64,
    pub started_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProcessListResponse {
    pub items: Vec<ProcessInfo>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServiceInfo {
    pub unit: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServiceListResponse {
    pub items: Vec<ServiceInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JobDto {
    pub id: String,
    pub host_id: String,
    pub kind: String,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub status: String,
    pub progress: Option<i64>,
    pub message: Option<String>,
    pub error: Option<Value>,
    pub result: Option<Value>,
    pub created_by: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JobLogLine {
    pub seq: i64,
    pub ts: i64,
    pub stream: String,
    pub line: String,
}

// ---------- Files ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub mode: u32,
    pub mtime_ms: i64,
    pub symlink_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileListResponse {
    pub path: String,
    pub items: Vec<FileEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileStat {
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub mode: u32,
    pub mtime_ms: i64,
    pub uid: u32,
    pub gid: u32,
    pub etag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileReadResponse {
    pub path: String,
    pub size: u64,
    pub offset: u64,
    pub length: u64,
    pub content_base64: String,
    pub etag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileWriteRequest {
    pub path: String,
    pub content_base64: String,
    #[serde(default)]
    pub expected_etag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MkdirRequest {
    pub path: String,
    #[serde(default)]
    pub parents: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RenameRequest {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RemoveRequest {
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
    #[serde(default)]
    pub confirm_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChmodRequest {
    pub path: String,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ArchiveRequest {
    #[serde(default)]
    pub host_id: String,
    pub paths: Vec<String>,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExtractRequest {
    #[serde(default)]
    pub host_id: String,
    pub archive: String,
    pub destination: String,
}

// ---------- Terminal ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateTerminalRequest {
    #[serde(default = "default_host")]
    pub host_id: String,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}
fn default_host() -> String {
    "local".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TerminalSessionDto {
    pub session_id: String,
    pub host_id: String,
    pub ws_url: String,
}

// ---------- Sites / certificates ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SiteDto {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub kind: String,
    pub domains: Vec<String>,
    pub listen_port: u16,
    pub root_path: Option<String>,
    pub upstream: Option<String>,
    pub ssl_enabled: bool,
    #[serde(default)]
    pub certificate_id: Option<String>,
    #[serde(default)]
    pub options: Value,
    #[serde(default)]
    pub config_hash: Option<String>,
    #[serde(default)]
    pub observed_hash: Option<String>,
    #[serde(default)]
    pub drift: bool,
    #[serde(default)]
    pub desired_version: i64,
    pub status: String,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateSiteRequest {
    #[serde(default = "default_host")]
    pub host_id: String,
    pub name: String,
    pub kind: String,
    pub domains: Vec<String>,
    #[serde(default = "default_port")]
    pub listen_port: u16,
    #[serde(default)]
    pub root_path: Option<String>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ssl_enabled: bool,
    #[serde(default)]
    pub certificate_id: Option<String>,
    #[serde(default)]
    pub options: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateSiteRequest {
    pub kind: Option<String>,
    pub domains: Option<Vec<String>>,
    pub listen_port: Option<u16>,
    pub root_path: Option<String>,
    pub upstream: Option<String>,
    pub ssl_enabled: Option<bool>,
    pub certificate_id: Option<String>,
    pub options: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SiteVersionDto {
    pub id: String,
    pub site_id: String,
    pub version: i64,
    pub config_hash: String,
    pub action: String,
    pub created_by: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CertificateDto {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub domains: Vec<String>,
    pub source: String,
    pub issuer: Option<String>,
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
    pub auto_renew: bool,
    pub status: String,
    #[serde(default)]
    pub fingerprint: Option<String>,
    pub has_private_key: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateCertificateRequest {
    #[serde(default = "default_host")]
    pub host_id: String,
    pub name: String,
    pub cert_pem: String,
    pub key_pem: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateCertificateRequest {
    pub name: Option<String>,
    pub auto_renew: Option<bool>,
}

fn default_port() -> u16 {
    80
}

// ---------- Databases / containers / apps ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DatabaseInstanceDto {
    pub id: String,
    pub host_id: String,
    pub engine: String,
    pub version: Option<String>,
    pub name: String,
    pub listen_host: String,
    pub port: u16,
    pub status: String,
    pub managed: String,
    pub last_checked_at: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DatabaseCapabilityDto {
    pub engine: String,
    pub installed: bool,
    pub version: Option<String>,
    pub client: Option<String>,
    pub service: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ContainerSummary {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ImageSummary {
    pub id: String,
    pub repository: String,
    pub tag: String,
    pub size: String,
    pub created: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ContainerStatusDto {
    pub host_id: String,
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub compose_available: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppStackDto {
    pub id: String,
    pub host_id: String,
    pub name: String,
    pub source: String,
    pub template_id: Option<String>,
    pub template_version: Option<String>,
    pub status: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppTemplateDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub category: String,
}

// ---------- Security ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BaselineCheck {
    pub id: String,
    pub title: String,
    pub status: String,
    pub detail: String,
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SecurityOverview {
    pub host_id: String,
    pub firewall: Value,
    pub ssh: Value,
    pub fail2ban: Value,
    pub baseline: Vec<BaselineCheck>,
}

// ---------- Audit / alerts / plugins ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuditLogDto {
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
    pub detail: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AlertRuleDto {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub host_selector: Value,
    pub target: Value,
    pub severity: String,
    pub channel_ids: Vec<String>,
    pub cooldown_secs: i64,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateAlertRuleRequest {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub host_selector: Option<Value>,
    pub target: Value,
    pub severity: String,
    #[serde(default)]
    pub channel_ids: Vec<String>,
    #[serde(default)]
    pub cooldown_secs: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateAlertRuleRequest {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub host_selector: Option<Value>,
    pub target: Option<Value>,
    pub severity: Option<String>,
    pub channel_ids: Option<Vec<String>>,
    pub cooldown_secs: Option<i64>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AlertChannelDto {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub config: Value,
    pub has_password: bool,
    pub has_secret: bool,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateAlertChannelRequest {
    pub name: String,
    pub kind: String,
    pub config: Value,
    #[serde(default = "default_true")]
    pub enabled: bool,
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateAlertChannelRequest {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub config: Option<Value>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AlertTestResult {
    pub ok: bool,
    pub response_code: Option<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AlertEventDto {
    pub id: String,
    pub rule_id: Option<String>,
    pub host_id: Option<String>,
    pub fingerprint: String,
    pub severity: String,
    pub status: String,
    pub title: String,
    pub summary: String,
    pub detail: Option<Value>,
    pub started_at: i64,
    pub resolved_at: Option<i64>,
    pub last_notified_at: Option<i64>,
    pub notify_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AlertDeliveryDto {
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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AlertEventDetailDto {
    pub event: AlertEventDto,
    pub deliveries: Vec<AlertDeliveryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PluginDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub status: String,
    pub signature_status: String,
    /// Granted permissions currently active for this plugin.
    pub permissions: Vec<String>,
    /// Permissions declared by the plugin manifest (may exceed granted).
    pub declared_permissions: Vec<String>,
    pub manifest: Value,
    pub package_hash: String,
    pub last_error: Option<String>,
    pub source: String,
    pub installed_at: i64,
    pub enabled_at: Option<i64>,
    pub updated_at: i64,
}

// ---------- System / settings ----------
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SystemInfo {
    pub version: String,
    pub build: String,
    pub server_hostname: String,
    pub initialized: bool,
    pub agent_connected: bool,
    pub host_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SettingsDto {
    pub site_name: String,
    pub language: String,
    #[serde(default)]
    pub security_entrance: String,
    pub audit_days: u64,
    pub job_days: u64,
    pub job_log_days: u64,
    pub metric_1m_days: u64,
    pub metric_5m_days: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateSettingsRequest {
    pub site_name: Option<String>,
    pub language: Option<String>,
    pub security_entrance: Option<String>,
    pub audit_days: Option<u64>,
    pub job_days: Option<u64>,
    pub job_log_days: Option<u64>,
    pub metric_1m_days: Option<u64>,
    pub metric_5m_days: Option<u64>,
}

// ---------- Agent JSON-RPC ----------
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcMeta {
    pub request_id: String,
    pub host_id: String,
    #[serde(default)]
    pub actor: Value,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub fencing_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub meta: Option<RpcMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    pub fn ok(id: impl Into<String>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id: id.into(),
            result: Some(result),
            error: None,
        }
    }
    pub fn err(
        id: impl Into<String>,
        code: i32,
        err_code: &str,
        message: &str,
        details: Option<Value>,
    ) -> Self {
        let mut data = json!({ "code": err_code });
        if let (Some(d), Some(obj)) = (details, data.as_object_mut()) {
            obj.insert("details".into(), d);
        }
        Self {
            jsonrpc: "2.0".into(),
            id: id.into(),
            result: None,
            error: Some(RpcError {
                code,
                message: message.to_string(),
                data: Some(data),
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentHealth {
    pub protocol: String,
    pub protocol_version: String,
    pub agent_version: String,
    pub build: String,
    pub host_id: String,
    pub boot_id: String,
    pub os: Value,
    pub arch: String,
    pub min_server_version: String,
    pub max_server_version: String,
    pub capabilities: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub topic: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub ts: i64,
    pub payload: Value,
}

/// Static OpenAPI 3.1 document exported by `rspanel-ctl export-openapi` and served at `/api-docs/openapi.json`.
pub fn openapi_document() -> Value {
    let op = |summary: &str, perm: &str| {
        json!({
            "summary": summary,
            "security": [{"cookieAuth": []}, {"bearerAuth": []}],
            "x-required-permission": perm,
            "responses": { "200": {"description": "OK"}, "default": {"$ref": "#/components/responses/Problem"}}
        })
    };
    let post = |summary: &str, perm: &str| {
        json!({
            "summary": summary,
            "security": [{"cookieAuth": []}, {"bearerAuth": []}],
            "x-required-permission": perm,
            "responses": { "200": {"description": "OK"}, "202": {"description": "Accepted Job"}, "default": {"$ref": "#/components/responses/Problem"}}
        })
    };
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "RsPanel API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "RsPanel REST API v1 (documentation baseline; keep in sync with server routes)."
        },
        "servers": [{"url": "/"}],
        "security": [{"cookieAuth": []}, {"bearerAuth": []}],
        "paths": {
            "/healthz": {"get": {"summary": "Liveness", "security": [], "responses": {"200": {"description": "ok"}}}},
            "/readyz": {"get": {"summary": "Control-plane readiness", "security": [], "responses": {"200": {"description": "ready"}, "503": {"description": "not ready"}}}},
            "/api/v1/auth/status": {"get": {"summary": "Initialization status (public)", "security": [], "responses": {"200": {"description": "{initialized, setup_token_available}"}}}},
            "/api/v1/auth/totp/setup": {"post": op("Generate encrypted TOTP secret and otpauth URL (password required)", "authenticated")},
            "/api/v1/auth/totp/enable": {"post": op("Verify code and enable TOTP (returns one-time recovery codes)", "authenticated")},
            "/api/v1/auth/totp/disable": {"post": op("Disable TOTP (password + TOTP/recovery code)", "authenticated")},
            "/api/v1/auth/setup": {"post": {"summary": "Create initial SuperAdmin with one-time setup token", "security": [], "responses": {"200": {"description": "Session created"}, "default": {"$ref": "#/components/responses/Problem"}}}},
            "/api/v1/auth/login": {"post": {"summary": "Login", "security": [], "responses": {"200": {"description": "Session created"}, "default": {"$ref": "#/components/responses/Problem"}}}},
            "/api/v1/auth/logout": {"post": {"summary": "Logout", "responses": {"204": {"description": "Logged out"}}}},
            "/api/v1/auth/me": {"get": op("Current user, permissions and host scope", "authenticated")},
            "/api/v1/auth/csrf": {"get": op("Rotate and return CSRF token for current session", "authenticated")},
            "/api/v1/auth/password": {"post": op("Change own password and revoke other sessions", "authenticated")},
            "/api/v1/auth/profile": {"patch": op("Update own display name/email", "authenticated")},
            "/api/v1/auth/sessions": {"get": op("List own active sessions", "authenticated")},
            "/api/v1/auth/sessions/{id}": {"delete": op("Revoke another own session", "authenticated")},
            "/api/v1/auth/logout-all": {"post": op("Revoke all own sessions", "authenticated")},
            "/api/v1/tokens": {"get": op("List own API tokens", "authenticated"), "post": op("Create API token (secret shown once)", "authenticated")},
            "/api/v1/tokens/{id}": {"delete": op("Revoke own API token", "authenticated")},
            "/api/v1/users": {"get": op("List users", "users:read"), "post": post("Create user", "users:manage")},
            "/api/v1/users/{id}": {"get": op("Get user", "users:read"), "patch": post("Update user", "users:manage"), "delete": post("Delete user", "users:manage")},
            "/api/v1/users/{id}/reset-password": {"post": post("Reset user password", "users:manage")},
            "/api/v1/roles": {"get": op("List roles", "users:read"), "post": post("Create role", "users:manage")},
            "/api/v1/hosts": {"get": op("List hosts", "hosts:read")},
            "/api/v1/hosts/{host_id}/overview": {"get": op("Host overview", "host:read")},
            "/api/v1/hosts/{host_id}/health": {"get": op("Host agent health", "host:read")},
            "/api/v1/hosts/{host_id}/metrics": {"get": op("Host metric history", "host:read")},
            "/api/v1/hosts/{host_id}/processes": {"get": op("List processes", "host:read")},
            "/api/v1/hosts/{host_id}/processes/{pid}/kill": {"post": post("Kill process", "host:manage")},
            "/api/v1/hosts/{host_id}/services": {"get": op("List systemd services", "host:read")},
            "/api/v1/hosts/{host_id}/services/{unit}/action": {"post": post("Control systemd service", "host:manage")},
            "/api/v1/hosts/{host_id}/services/{unit}/logs": {"get": op("Read service logs", "host:read")},
            "/api/v1/files/list": {"get": op("List directory", "files:read")},
            "/api/v1/files/stat": {"get": op("Stat file", "files:read")},
            "/api/v1/files/read": {"get": op("Read file", "files:read")},
            "/api/v1/files/content": {"get": op("Streaming download with Range/ETag", "files:read"), "put": post("Streaming upload via agent chunk session", "files:write")},
            "/api/v1/files/mkdir": {"post": post("Create directory", "files:write")},
            "/api/v1/files/rename": {"post": post("Rename/move path", "files:write")},
            "/api/v1/files/remove": {"post": post("Remove path", "files:write")},
            "/api/v1/files/chmod": {"post": post("Change mode", "files:write")},
            "/api/v1/files/archive": {"post": post("Create tar.gz archive", "files:write")},
            "/api/v1/files/extract": {"post": post("Safely extract tar.gz archive", "files:write")},
            "/api/v1/terminal/sessions": {"post": post("Create terminal session", "terminal:use")},
            "/api/v1/terminal/sessions/{id}": {"delete": post("Close terminal session", "terminal:use")},
            "/api/v1/ws/terminal/{session_id}": {"get": op("Terminal WebSocket", "terminal:use")},
            "/api/v1/jobs": {"get": op("List jobs", "authenticated")},
            "/api/v1/jobs/{id}": {"get": op("Get job", "authenticated")},
            "/api/v1/jobs/{id}/cancel": {"post": op("Request job cancellation", "authenticated (creator or host:manage)")},
            "/api/v1/jobs/{id}/logs": {"get": op("Get job logs", "authenticated")},
            "/api/v1/events": {"get": op("SSE event stream", "authenticated")},
            "/api/v1/hosts/{host_id}/logs/panel": {"get": op("Query fixed-path panel logs (server/agent/ctl)", "logs:read")},
            "/api/v1/hosts/{host_id}/logs/panel/archives": {"get": op("List compressed panel log archives", "logs:read")},
            "/api/v1/hosts/{host_id}/logs/panel/archives/{name}": {"get": op("Download compressed panel log archive", "logs:read")},
            "/api/v1/hosts/{host_id}/logs/units/{unit}": {"get": op("Query systemd unit logs via journalctl", "logs:read")},
            "/api/v1/hosts/{host_id}/logs/cleanup": {"post": post("Prune log archives or SQL logs (confirm required)", "logs:manage")},
            "/api/v1/hosts/{host_id}/access-events": {"get": op("List panel login and SSH connection monitoring events", "logs:read")},
            "/api/v1/hosts/{host_id}/access-events/stats": {"get": op("Access event totals, failures by day and kind counts", "logs:read")},
            "/api/v1/hosts/{host_id}/logs/stream": {"get": op("SSE streaming log follow (panel/services/sites/containers)", "logs:read")},
            "/api/v1/hosts/{host_id}/ssh-sessions": {"get": op("List active SSH sessions (who -u)", "logs:read")},
            "/api/v1/sites": {"get": op("List sites with certificate/version/drift summary", "sites:read"), "post": post("Create/apply site", "sites:manage")},
            "/api/v1/sites/{id}": {"get": op("Get site details and versions", "sites:read"), "patch": post("Update site spec and re-apply", "sites:manage"), "delete": post("Delete site and rendered config", "sites:manage")},
            "/api/v1/sites/{id}/reapply": {"post": post("Re-apply current desired site spec", "sites:manage")},
            "/api/v1/sites/{id}/status": {"get": op("Check site drift against agent observed config hash", "sites:read")},
            "/api/v1/sites/{id}/health": {"get": op("Site HTTP/HTTPS health probe via Agent (reachability/status/latency; read-only)", "sites:read")},
            "/api/v1/sites/{id}/versions": {"get": op("List site config versions", "sites:read")},
            "/api/v1/sites/{id}/rollback": {"post": post("Rollback site to a previous config version", "sites:manage")},
            "/api/v1/sites/{id}/logs": {"get": op("Query fixed-path site access/error logs", "logs:read")},
            "/api/v1/certificates": {"get": op("List uploaded/ACME certificates", "sites:read"), "post": post("Upload certificate and private key", "sites:manage")},
            "/api/v1/certificates/acme": {"post": post("Issue an ACME HTTP-01 certificate via Job", "sites:manage")},
            "/api/v1/certificates/{id}": {"patch": post("Update certificate name/auto-renew", "sites:manage"), "delete": post("Delete certificate and files", "sites:manage")},
            "/api/v1/certificates/{id}/renew": {"post": post("Queue ACME certificate renewal via Job", "sites:manage")},
            "/api/v1/database-instances": {"get": op("List database engine capabilities and managed instances", "databases:read")},
            "/api/v1/database-instances/install": {"post": post("Install a database engine via Job", "databases:manage")},
            "/api/v1/database-instances/adopt": {"post": post("Adopt/register an existing database instance", "databases:manage")},
            "/api/v1/database-instances/test-connection": {"post": post("Test TCP connectivity to a database endpoint", "databases:read")},
            "/api/v1/database-instances/{id}": {"get": op("Get database instance detail/accounts", "databases:read"), "delete": post("Forget database registration (forget=true, keeps data)", "databases:manage")},
            "/api/v1/database-instances/{id}/actions": {"post": post("Database service start/stop/restart", "databases:manage")},
            "/api/v1/database-instances/{id}/databases": {"get": op("List databases on instance", "databases:read"), "post": post("Create database", "databases:manage")},
            "/api/v1/database-instances/{id}/databases/{name}": {"delete": post("Drop database (confirm_name)", "databases:manage")},
            "/api/v1/database-instances/{id}/users": {"get": op("List database users", "databases:read"), "post": post("Create database user and grants", "databases:manage")},
            "/api/v1/database-instances/{id}/users/{user}": {"patch": post("Change user password or grant/revoke privileges", "databases:manage"), "delete": post("Drop database user (confirm=true)", "databases:manage")},
            "/api/v1/database-instances/{id}/reveal-credential": {"post": post("Reveal stored database credential (audited, no-store)", "secrets:reveal")},
            "/api/v1/database-instances/{id}/test-connection": {"post": post("Authenticate/test stored database connectivity", "databases:read")},
            "/api/v1/hosts/{host_id}/components": {"get": op("Detect optional components (nginx/docker/fail2ban) and service state", "host:read")},
            "/api/v1/hosts/{host_id}/components/install": {"post": post("Install/enable whitelisted component (nginx/docker/fail2ban) as Job", "sites:manage|containers:manage|security:manage")},
            "/api/v1/containers/status": {"get": op("Container backend status", "containers:read")},
            "/api/v1/hosts/{host_id}/system/toolbox": {"get": op("Host toolbox summary (timezone, disk/journal usage, reboot flag, package manager)", "host:read")},
            "/api/v1/hosts/{host_id}/system/timezone": {"post": op("Set host timezone (IANA zone, confirm=true, audited)", "host:manage")},
            "/api/v1/hosts/{host_id}/system/journal/vacuum": {"post": op("Vacuum journald logs by days (1-365, confirm=true, audited)", "host:manage")},
            "/api/v1/hosts/{host_id}/system/docker/prune": {"post": op("Prune Docker resources by category (confirm=true, audited)", "host:manage")},
            "/api/v1/hosts/{host_id}/system/updates": {"get": op("Check available OS package updates (read-only, apt/dnf/pacman)", "host:read")},
            "/api/v1/containers/daemon-config": {"get": op("Get managed Docker daemon.json summary", "containers:read"), "post": post("Apply safe Docker daemon.json options with backup/restart/rollback (confirm=true)", "containers:manage")},
            "/api/v1/containers/registries/login": {"post": post("Login to container registry (password via stdin, audited)", "containers:manage")},
            "/api/v1/containers/registries/logout": {"post": post("Logout from container registry", "containers:manage")},
            "/api/v1/containers/{id}": {"get": op("Container detail (sanitized inspect)", "containers:read"), "delete": post("Remove container (confirm=true, optional force)", "containers:manage")},
            "/api/v1/containers/{id}/stats": {"get": op("Container stats snapshot", "containers:read")},
            "/api/v1/containers/{id}/exec": {"post": post("Create container exec terminal session (containers:manage + terminal:use)", "containers:manage")},
            "/api/v1/images/pull": {"post": post("Pull container image via Job", "containers:manage")},
            "/api/v1/images/prune": {"post": post("Prune dangling images (confirm=true)", "containers:manage")},
            "/api/v1/images/{*image}": {"delete": post("Remove image (confirm=true, optional force)", "containers:manage")},
            "/api/v1/networks": {"get": op("List Docker networks", "containers:read"), "post": post("Create Docker network", "containers:manage")},
            "/api/v1/networks/{id}": {"delete": post("Remove Docker network (confirm=true)", "containers:manage")},
            "/api/v1/volumes": {"get": op("List Docker volumes", "containers:read"), "post": post("Create Docker volume", "containers:manage")},
            "/api/v1/volumes/{name}": {"delete": post("Remove Docker volume (confirm=true)", "containers:manage")},
            "/api/v1/containers": {"get": op("List containers", "containers:read")},
            "/api/v1/containers/{id}/actions": {"post": post("Container start/stop/restart action", "containers:manage")},
            "/api/v1/containers/{id}/logs": {"get": op("Container logs tail", "logs:read")},
            "/api/v1/images": {"get": op("List container images", "containers:read")},
            "/api/v1/app-stacks": {"get": op("List app stacks", "apps:read"), "post": post("Deploy a custom Compose stack (202 Job)", "apps:manage")},
            "/api/v1/app-stacks/{id}": {"get": op("Get stack detail", "apps:read"), "delete": post("Uninstall/remove a stack (optional remove_volumes confirmation)", "apps:manage")},
            "/api/v1/app-stacks/{id}/actions": {"post": post("Stack up/down/restart/reapply action (202 Job)", "apps:manage")},
            "/api/v1/app-stacks/{id}/logs": {"get": op("Query Compose stack logs", "logs:read")},
            "/api/v1/app-store/install": {"post": post("Install an app from a trusted store snapshot (202 Job)", "apps:manage")},
            "/api/v1/app-store/install/{stack_id}/upgrade": {"post": post("Upgrade an installed app stack (202 Job)", "apps:manage")},
            "/api/v1/app-store/sources": {"get": op("List app store sources", "apps:read"), "post": post("Add custom Git app source", "apps:manage")},
            "/api/v1/app-store/sources/{id}": {"patch": post("Update app source", "apps:manage"), "delete": post("Delete app source", "apps:manage")},
            "/api/v1/app-store/sources/{id}/sync": {"post": post("Queue app source sync Job", "apps:manage")},
            "/api/v1/app-store/sources/{id}/trust": {"post": post("Confirm TOFU source fingerprint", "apps:manage")},
            "/api/v1/app-store/catalog": {"get": op("Query active app catalog across sources", "apps:read")},
            "/api/v1/app-store/catalog/{source_id}/{app_id}": {"get": op("App detail with versions/readme", "apps:read")},
            "/api/v1/app-store/snapshots/{snapshot_id}/apps/{app_id}/{version}/icon": {"get": op("Fetch verified app icon from a snapshot cache (image/svg+xml|png|webp|jpeg, read-only)", "apps:read")},
            "/api/v1/hosts/{host_id}/security": {"get": op("Firewall/SSH/fail2ban/baseline overview", "security:read")},
            "/api/v1/hosts/{host_id}/security/firewall": {"get": op("Firewall backend status and structured rules", "security:read")},
            "/api/v1/hosts/{host_id}/security/firewall/apply": {"post": post("Apply desired firewall spec with snapshot/rollback", "security:manage")},
            "/api/v1/hosts/{host_id}/security/firewall/enable": {"post": post("Enable firewall (explicit confirm required)", "security:manage")},
            "/api/v1/hosts/{host_id}/security/firewall/disable": {"post": post("Disable firewall (explicit confirm required)", "security:manage")},
            "/api/v1/hosts/{host_id}/security/ssh": {"get": op("Effective SSH config summary and pending confirmation windows", "security:read")},
            "/api/v1/hosts/{host_id}/security/ssh/apply": {"post": post("Apply whitelisted SSH options with confirmation window", "security:manage")},
            "/api/v1/hosts/{host_id}/security/ssh/confirm": {"post": post("Confirm SSH change within rollback window", "security:manage")},
            "/api/v1/hosts/{host_id}/security/fail2ban": {"get": op("fail2ban status and jails", "security:read")},
            "/api/v1/hosts/{host_id}/security/fail2ban/install": {"post": post("Install fail2ban as component Job", "security:manage")},
            "/api/v1/hosts/{host_id}/security/fail2ban/jails/{jail}": {"patch": post("Enable/disable jail or update whitelist params", "security:manage")},
            "/api/v1/hosts/{host_id}/security/fail2ban/jails/{jail}/unban": {"post": post("Unban an IP address from a jail", "security:manage")},
            "/api/v1/hosts/{host_id}/security/baseline": {"get": op("Run security baseline checks", "security:read")},
            "/api/v1/audit-logs": {"get": op("List audit logs", "audit:read")},
            "/api/v1/audit-logs/export": {"post": op("Export filtered audit logs as CSV or NDJSON (max 100000 rows / 100 MiB)", "audit:read")},
            "/api/v1/alert-rules": {"get": op("List alert rules", "alerts:read"), "post": post("Create alert rule", "alerts:manage")},
            "/api/v1/alert-rules/{id}": {"patch": post("Update alert rule", "alerts:manage"), "delete": post("Delete alert rule", "alerts:manage")},
            "/api/v1/alert-channels": {"get": op("List alert channels", "alerts:read"), "post": post("Create alert channel", "alerts:manage")},
            "/api/v1/alert-channels/{id}": {"patch": post("Update alert channel", "alerts:manage"), "delete": post("Delete alert channel", "alerts:manage")},
            "/api/v1/alert-channels/{id}/test": {"post": post("Send a test notification through a channel", "alerts:manage")},
            "/api/v1/alert-events": {"get": op("List alert events with status/severity/host/time filters", "alerts:read")},
            "/api/v1/alert-events/{id}": {"get": op("Get alert event detail with deliveries", "alerts:read")},
            "/api/v1/alert-events/{id}/ack": {"post": post("Acknowledge an alert event", "alerts:manage")},
            "/api/v1/alert-events/{id}/resolve": {"post": post("Manually resolve an alert event", "alerts:manage")},
            "/api/v1/alert-deliveries": {"get": op("List alert delivery attempts", "alerts:read")},
            "/api/v1/plugins": {"get": op("List installed plugins with manifest, status, and granted permissions", "plugins:read")},
            "/api/v1/plugins/inspect": {"post": post("Validate and inspect an uploaded plugin package (no install)", "plugins:manage")},
            "/api/v1/plugins/install": {"post": post("Install an uploaded plugin package (confirm unsigned, grant declared permissions)", "plugins:manage")},
            "/api/v1/plugins/{id}/upgrade": {"post": post("Upgrade plugin to a newer package version (confirm unsigned, grant new permissions)", "plugins:manage")},
            "/api/v1/plugins/{id}/enable": {"post": post("Enable plugin (instantiate WASM component and run init within limits)", "plugins:manage")},
            "/api/v1/plugins/{id}/disable": {"post": post("Disable plugin and unload WASM instance", "plugins:manage")},
            "/api/v1/plugins/{id}/reload": {"post": post("Reload enabled plugin from disk and re-run init", "plugins:manage")},
            "/api/v1/plugins/{id}/permissions": {"patch": op("Replace granted permissions for an installed plugin", "plugins:manage")},
            "/api/v1/plugins/{id}/rpc": {"post": post("Invoke plugin handle RPC (plugin enabled; current user permissions intersect plugin grants)", "plugins:read")},
            "/api/v1/plugins/{id}/ui-ticket": {"post": post("Issue short-lived plugin UI ticket for sandboxed iframe", "plugins:read")},
            "/api/v1/plugins/{id}": {"delete": post("Uninstall plugin (confirm=true, optional purge_data=true)", "plugins:manage")},
            "/plugin-ui/{plugin_id}/{version}/{*path}": {"get": op("Serve plugin UI static file using ui_ticket (no Cookie dependency; strict CSP)", "ui_ticket")},
            "/api/v1/system/info": {"get": op("Server info", "authenticated")},
            "/api/v1/system/ops-info": {"get": op("Effective panel operations info (bind/public_url/db/logging/retention)", "settings:read")},
            "/api/v1/system/upgrade-info": {"get": op("Current version and upgrade guidance", "settings:read")},
            "/api/v1/system/backup/export": {"post": op("Download panel backup archive (SQLite DB + config; excludes master.key)", "settings:manage")},
            "/api/v1/settings": {"get": op("Get settings", "settings:read"), "patch": post("Update settings", "settings:manage")}
        },
        "components": {
            "securitySchemes": {
                "cookieAuth": {"type": "apiKey", "in": "cookie", "name": "rspanel_session"},
                "bearerAuth": {"type": "http", "scheme": "bearer"}
            },
            "responses": {
                "Problem": {"description": "RFC 9457 Problem Details", "content": {"application/problem+json": {"schema": {"$ref": "#/components/schemas/ProblemDetails"}}}}
            },
            "schemas": {
                "ProblemDetails": {
                    "type": "object",
                    "required": ["type", "title", "status", "code"],
                    "properties": {
                        "type": {"type": "string"}, "title": {"type": "string"}, "status": {"type": "integer"},
                        "detail": {"type": "string"}, "code": {"type": "string"}, "host_id": {"type": "string"},
                        "request_id": {"type": "string"},
                        "errors": {"type": "array", "items": {"type": "object", "properties": {"field": {"type": "string"}, "code": {"type": "string"}, "message": {"type": "string"}}}}
                    }
                }
            }
        }
    })
}
