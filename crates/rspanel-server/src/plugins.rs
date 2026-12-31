//! Plugin runtime manager, server-side host callbacks and shared helpers.
use std::collections::HashMap;
use std::net::ToSocketAddrs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use rspanel_agent_client::AgentClient;
use rspanel_core::config::ServerConfig;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_plugin::package::load_verifying_key_file;
use rspanel_plugin::runtime::{
    HostCallbacks, HttpRequest, HttpResponse, LoadedPlugin, PluginRuntime,
};
use rspanel_plugin::{PluginError, SignatureStatus};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{AuditRow, Store};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::alerts::{forbidden_header, ip_blocked, parse_http_url};
use crate::http_util::AuthUser;
use crate::state::{AppState, EventBus};

const KV_MAX_KEYS: i64 = 10_000;
const KV_MAX_BYTES: i64 = 1024 * 1024;
const NOTIFY_PER_CALL: u32 = 20;

pub struct PluginManager {
    runtime: PluginRuntime,
    loaded: StdMutex<HashMap<String, Arc<LoadedPlugin>>>,
}

impl PluginManager {
    pub fn new(max_memory_mb: u64, max_execution_ms: u64) -> Result<Self, String> {
        let runtime =
            PluginRuntime::new(max_memory_mb, max_execution_ms).map_err(|e| e.to_string())?;
        Ok(Self {
            runtime,
            loaded: StdMutex::new(HashMap::new()),
        })
    }

    pub fn load_component(
        &self,
        wasm: &[u8],
        memory_mb: Option<u64>,
        timeout_ms: Option<u64>,
    ) -> Result<Arc<LoadedPlugin>, PluginError> {
        let loaded = self.runtime.load(wasm, memory_mb, timeout_ms)?;
        Ok(Arc::new(loaded))
    }

    pub fn store_loaded(&self, id: &str, loaded: Arc<LoadedPlugin>) {
        self.loaded.lock().unwrap().insert(id.to_string(), loaded);
    }

    pub fn get_loaded(&self, id: &str) -> Option<Arc<LoadedPlugin>> {
        self.loaded.lock().unwrap().get(id).cloned()
    }

    pub fn unload(&self, id: &str) -> Option<Arc<LoadedPlugin>> {
        self.loaded.lock().unwrap().remove(id)
    }

    pub fn is_loaded(&self, id: &str) -> bool {
        self.loaded.lock().unwrap().contains_key(id)
    }
}

pub fn plugin_root(config: &ServerConfig) -> PathBuf {
    PathBuf::from(&config.plugin.root)
}

pub fn trusted_keys(
    config: &ServerConfig,
) -> Result<Vec<rspanel_plugin::package::VerifyingKey>, String> {
    let mut keys = Vec::new();
    for path in &config.plugin.trusted_signing_keys {
        keys.push(load_verifying_key_file(std::path::Path::new(path)).map_err(|e| e.to_string())?);
    }
    Ok(keys)
}

pub fn signature_status_str(status: SignatureStatus) -> &'static str {
    match status {
        SignatureStatus::Verified => "verified",
        SignatureStatus::Unsigned => "unsigned",
        SignatureStatus::Invalid => "invalid",
    }
}

pub fn map_plugin_error(err: PluginError) -> crate::http_util::ApiError {
    use crate::http_util::ApiError;
    use axum::http::StatusCode;
    match err {
        PluginError::ResourceLimit(msg) => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "plugin_resource_limit",
            msg,
        ),
        PluginError::Runtime(msg) | PluginError::GuestError(msg) => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "plugin_error", msg)
        }
        PluginError::Signature(msg) => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "plugin_signature_invalid",
            msg,
        ),
        PluginError::Manifest(msg) | PluginError::Permission(msg) | PluginError::Package(msg) => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "plugin_invalid", msg)
        }
        PluginError::Ticket(msg) => ApiError::forbidden(msg),
    }
}

pub fn has_permission(granted: &[String], required: &str) -> bool {
    granted.iter().any(|p| p == "*" || p == required)
}

fn capability_granted(granted: &[String], capability_id: &str, host_id: &str) -> bool {
    let host_scope = format!("host:{host_id}");
    granted.iter().any(|p| {
        let Some(rest) = p.strip_prefix("capability:") else {
            return false;
        };
        let Some((cap, scope)) = rest.split_once('@') else {
            return false;
        };
        cap == capability_id && (scope == "all" || scope == host_scope)
    })
}

fn http_granted(granted: &[String], parsed: &crate::alerts::ParsedHttpUrl) -> bool {
    if granted.iter().any(|p| p == "http:*") {
        return true;
    }
    let host = if parsed.host.contains(':') {
        format!("[{}]", parsed.host)
    } else {
        parsed.host.clone()
    };
    let origin = if parsed.port == 443 {
        format!("https://{host}")
    } else {
        format!("https://{host}:{}", parsed.port)
    };
    granted.iter().any(|p| {
        if let Some(perm) = p.strip_prefix("http:")
            && let Ok(perm_url) = parse_http_url(perm)
        {
            return perm_url.scheme == "https"
                && perm_url.path == "/"
                && perm_url.port == parsed.port
                && perm_url.host.eq_ignore_ascii_case(&parsed.host);
        }
        p == &format!("http:{origin}")
    })
}

fn valid_plugin_http_header(key: &str, value: &str) -> bool {
    let key_ok = !key.is_empty()
        && key.len() <= 128
        && key.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '!' | '#'
                        | '$'
                        | '%'
                        | '&'
                        | '\''
                        | '*'
                        | '+'
                        | '-'
                        | '.'
                        | '^'
                        | '_'
                        | '`'
                        | '|'
                        | '~'
                )
        });
    let value_ok = value.len() <= 1024
        && !value
            .chars()
            .any(|c| c.is_control() || c == '\r' || c == '\n');
    key_ok
        && value_ok
        && !forbidden_header(&key.to_ascii_lowercase())
        && !key.eq_ignore_ascii_case("authorization")
}

pub fn build_callbacks(
    state: &AppState,
    plugin_id: &str,
    granted: Vec<String>,
    user_id: String,
    username: String,
    user_permissions: Vec<String>,
) -> Arc<dyn HostCallbacks> {
    Arc::new(ServerHostCallbacks {
        handle: Handle::current(),
        store: state.store.clone(),
        agent: state.agent.clone(),
        events: state.events.clone(),
        plugin_id: plugin_id.to_string(),
        granted,
        user_id,
        username,
        user_permissions,
        notify_count: AtomicU32::new(0),
    })
}

pub fn build_callbacks_for_auth(
    state: &AppState,
    plugin_id: &str,
    granted: Vec<String>,
    auth: &AuthUser,
) -> Arc<dyn HostCallbacks> {
    build_callbacks(
        state,
        plugin_id,
        granted,
        auth.user_id.clone(),
        auth.username.clone(),
        auth.permissions.clone(),
    )
}

struct ServerHostCallbacks {
    handle: Handle,
    store: Store,
    agent: AgentClient,
    events: Arc<EventBus>,
    plugin_id: String,
    granted: Vec<String>,
    user_id: String,
    username: String,
    user_permissions: Vec<String>,
    notify_count: AtomicU32,
}

impl ServerHostCallbacks {
    fn audit_capability(
        &self,
        host_id: &str,
        capability_id: &str,
        method: &str,
        result: &str,
        error_code: Option<&str>,
    ) {
        let row = AuditRow {
            id: new_id(),
            ts: now_ms(),
            host_id: Some(host_id.to_string()),
            actor_type: "plugin".into(),
            actor_id: Some(self.plugin_id.clone()),
            actor_name: self.plugin_id.clone(),
            action: "plugins.capability_call".into(),
            resource_type: Some("capability".into()),
            resource_id: Some(capability_id.to_string()),
            result: result.into(),
            error_code: error_code.map(str::to_string),
            source_ip: None,
            request_id: None,
            job_id: None,
            detail: Some(json!({
                "plugin_id": self.plugin_id,
                "method": method,
                "capability_id": capability_id,
                "caller_user": self.username,
                "caller_user_id": self.user_id,
            })),
        };
        if let Err(e) = self.handle.block_on(self.store.insert_audit(&row)) {
            tracing::warn!("failed to write plugin capability audit: {e}");
        }
    }
}

impl HostCallbacks for ServerHostCallbacks {
    fn kv_get(&self, key: &str) -> Result<Option<String>, String> {
        if !has_permission(&self.granted, "kv") {
            return Err("kv permission not granted".into());
        }
        self.handle
            .block_on(self.store.get_plugin_kv(&self.plugin_id, key))
            .map_err(|e| format!("kv get failed: {e}"))
    }

    fn kv_set(&self, key: &str, value: &str) -> Result<(), String> {
        if !has_permission(&self.granted, "kv") {
            return Err("kv permission not granted".into());
        }
        let existing = self
            .handle
            .block_on(self.store.get_plugin_kv(&self.plugin_id, key))
            .map_err(|e| format!("kv lookup failed: {e}"))?;
        let (count, bytes) = self
            .handle
            .block_on(self.store.plugin_kv_stats(&self.plugin_id))
            .map_err(|e| format!("kv stats failed: {e}"))?;
        let old_len = existing.as_ref().map(|v| v.len() as i64).unwrap_or(0);
        let new_count = if existing.is_some() { count } else { count + 1 };
        let new_bytes = bytes - old_len + value.len() as i64;
        if new_count > KV_MAX_KEYS || new_bytes > KV_MAX_BYTES {
            return Err("plugin kv quota exceeded (10k keys / 1 MiB)".into());
        }
        self.handle
            .block_on(self.store.set_plugin_kv(&self.plugin_id, key, value))
            .map_err(|e| format!("kv set failed: {e}"))
    }

    fn kv_delete(&self, key: &str) -> Result<bool, String> {
        if !has_permission(&self.granted, "kv") {
            return Err("kv permission not granted".into());
        }
        self.handle
            .block_on(self.store.delete_plugin_kv(&self.plugin_id, key))
            .map_err(|e| format!("kv delete failed: {e}"))
    }

    fn kv_list_prefix(&self, prefix: &str, limit: u32) -> Result<Vec<String>, String> {
        if !has_permission(&self.granted, "kv") {
            return Err("kv permission not granted".into());
        }
        self.handle
            .block_on(self.store.list_plugin_kv_keys(
                &self.plugin_id,
                prefix,
                limit.min(1000) as i64,
            ))
            .map_err(|e| format!("kv list failed: {e}"))
    }

    fn log(&self, level: &str, message: &str) {
        match level {
            "error" => tracing::error!(plugin = %self.plugin_id, "{message}"),
            "warn" => tracing::warn!(plugin = %self.plugin_id, "{message}"),
            _ => tracing::info!(plugin = %self.plugin_id, "{message}"),
        }
    }

    fn http(&self, req: HttpRequest) -> Result<HttpResponse, String> {
        if !matches!(
            req.method.as_str(),
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
        ) {
            return Err("http method not allowed".into());
        }
        if let Some((authority, _)) = req.url.split_once("://").map(|(_, rest)| {
            let authority = rest.split('/').next().unwrap_or(rest);
            (authority, ())
        }) && authority.contains('@')
        {
            return Err("userinfo is not allowed in plugin http URLs".into());
        }
        let parsed = parse_http_url(&req.url)?;
        if parsed.scheme != "https" {
            return Err("plugin http only allows https URLs".into());
        }
        if !http_granted(&self.granted, &parsed) {
            return Err(format!(
                "http origin not granted: https://{}:{}",
                parsed.host, parsed.port
            ));
        }
        let addrs: Vec<_> = (parsed.host.as_str(), parsed.port)
            .to_socket_addrs()
            .map_err(|e| format!("resolve host failed: {e}"))?
            .collect();
        if addrs.is_empty() {
            return Err("host resolved to no addresses".into());
        }
        for addr in &addrs {
            if ip_blocked(addr.ip(), false) {
                return Err(format!(
                    "target IP blocked by outbound policy: {}",
                    addr.ip()
                ));
            }
        }
        let pin = &addrs[0];
        let ip = if pin.is_ipv6() {
            format!("[{}]", pin.ip())
        } else {
            pin.ip().to_string()
        };
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "--proto",
            "=https",
            "--max-time",
            "5",
            "--connect-timeout",
            "3",
            "--max-filesize",
            "524288",
            "--max-redirs",
            "0",
            "-X",
            &req.method,
            "-H",
            "Expect:",
            "--resolve",
            &format!("{}:{}:{ip}", parsed.host, parsed.port),
            "-D",
            "-",
            "--write-out",
            "\n__RSPANEL_STATUS__%{http_code}",
            "--url",
            &req.url,
        ]);
        for (key, value) in &req.headers {
            if !valid_plugin_http_header(key, value) {
                return Err(format!("http header not allowed: {key}"));
            }
            cmd.arg("-H").arg(format!("{key}: {value}"));
        }
        if !req.body.is_empty() {
            cmd.arg("--data-binary").arg("@-");
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn curl: {e}"))?;
        if !req.body.is_empty()
            && let Some(mut stdin) = child.stdin.take()
        {
            use std::io::Write as _;
            stdin
                .write_all(req.body.as_bytes())
                .map_err(|e| format!("write http body: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("curl wait failed: {e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!("http request failed: {}", stderr.trim()));
        }
        if out.stdout.len() > 1024 * 1024 {
            return Err("http response too large".into());
        }
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let Some(marker) = text.rfind("__RSPANEL_STATUS__") else {
            return Err("invalid curl response".into());
        };
        let status: u16 = text[marker + "__RSPANEL_STATUS__".len()..]
            .trim()
            .parse()
            .map_err(|_| "invalid http status".to_string())?;
        let mut head_body = text[..marker].trim_end_matches('\n').to_string();
        if head_body.ends_with('\r') {
            head_body.pop();
        }
        let (head, body) = match head_body.find("\r\n\r\n") {
            Some(i) => (head_body[..i].to_string(), head_body[i + 4..].to_string()),
            None => match head_body.find("\n\n") {
                Some(i) => (head_body[..i].to_string(), head_body[i + 2..].to_string()),
                None => (String::new(), head_body),
            },
        };
        let mut headers = Vec::new();
        for line in head.lines().skip(1).take(64) {
            if let Some((k, v)) = line.trim_end_matches('\r').split_once(':') {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        if body.len() > 512 * 1024 {
            return Err("http response body exceeds 512 KiB".into());
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }

    fn notify(&self, title: &str, message: &str, host_id: Option<&str>) -> Result<(), String> {
        if !has_permission(&self.granted, "notify") {
            return Err("notify permission not granted".into());
        }
        let count = self.notify_count.fetch_add(1, Ordering::SeqCst);
        if count >= NOTIFY_PER_CALL {
            return Err("notification rate limit exceeded".into());
        }
        if let Some(h) = host_id
            && h != "local"
        {
            return Err("host not found".into());
        }
        self.events.publish(EventEnvelope {
            topic: "plugins".into(),
            event_type: "plugin.notification".into(),
            ts: now_ms(),
            payload: json!({
                "plugin_id": self.plugin_id,
                "title": title,
                "message": message,
                "host_id": host_id.unwrap_or("local"),
            }),
        });
        Ok(())
    }

    fn capability(
        &self,
        capability_id: &str,
        method: &str,
        params_json: &str,
        host_id: Option<&str>,
    ) -> Result<String, String> {
        let Some(host_id) = host_id.filter(|h| !h.is_empty()) else {
            return Err("capability call requires host_id".into());
        };
        let deny = |msg: &str, result: &str, code: &str| {
            self.audit_capability(host_id, capability_id, method, result, Some(code));
            Err(msg.to_string())
        };
        if host_id != "local" {
            return deny("host not found", "denied", "host_not_found");
        }
        let Some(spec) = rspanel_proto::capability::get(capability_id) else {
            return deny("unknown capability id", "denied", "unknown_capability");
        };
        let Some(agent_method) = rspanel_proto::capability::resolve_method(capability_id, method)
        else {
            return deny(
                "capability method not allowed",
                "denied",
                "method_not_allowed",
            );
        };
        if !capability_granted(&self.granted, capability_id, host_id) {
            return deny(
                "capability not granted to plugin",
                "denied",
                "plugin_permission_denied",
            );
        }
        if !has_permission(&self.user_permissions, spec.user_permission) {
            return deny(
                "calling user lacks capability permission",
                "denied",
                "user_permission_denied",
            );
        }
        let params: Value = if params_json.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(params_json) {
                Ok(v @ Value::Object(_)) => v,
                _ => return Err("capability params must be a JSON object".into()),
            }
        };
        if params.to_string().len() > 64 * 1024 {
            return Err("capability params exceed 64 KiB".into());
        }
        match self.handle.block_on(self.agent.call(agent_method, params)) {
            Ok(value) => {
                let text = serde_json::to_string(&value)
                    .map_err(|e| format!("serialize capability result: {e}"))?;
                self.audit_capability(host_id, capability_id, method, "success", None);
                Ok(text)
            }
            Err(err) => {
                let code = err.code().to_string();
                self.audit_capability(host_id, capability_id, method, "failure", Some(&code));
                Err(format!("agent capability failed: {err}"))
            }
        }
    }
}

/// Load every enabled plugin at server startup so enabled plugins survive a
/// server restart. Failures mark the plugin `error` without affecting others.
pub async fn reload_enabled_on_startup(state: Arc<AppState>) {
    if !state.config.plugin.enabled {
        return;
    }
    let Ok(plugins) = state.store.list_plugins().await else {
        return;
    };
    for row in plugins {
        if row.status != "enabled" {
            continue;
        }
        let Ok(manifest) =
            serde_json::from_str::<rspanel_plugin::PluginManifest>(&row.manifest_json)
        else {
            let _ = state
                .store
                .update_plugin_status(&row.id, "error", Some("invalid stored manifest"), None)
                .await;
            continue;
        };
        let root = plugin_root(&state.config);
        let wasm_path = root.join(&row.id).join(&row.version).join("plugin.wasm");
        let Ok(wasm) = std::fs::read(&wasm_path) else {
            let _ = state
                .store
                .update_plugin_status(&row.id, "error", Some("plugin.wasm missing"), None)
                .await;
            continue;
        };
        let memory = manifest.limits.memory_mb;
        let timeout = manifest.limits.timeout_ms;
        let manager = state.plugins.clone();
        let loaded =
            tokio::task::spawn_blocking(move || manager.load_component(&wasm, memory, timeout))
                .await;
        let loaded = match loaded {
            Ok(Ok(l)) => l,
            Ok(Err(e)) => {
                let _ = state
                    .store
                    .update_plugin_status(&row.id, "error", Some(&e.to_string()), None)
                    .await;
                continue;
            }
            Err(e) => {
                let _ = state
                    .store
                    .update_plugin_status(&row.id, "error", Some(&e.to_string()), None)
                    .await;
                continue;
            }
        };
        let callbacks = build_callbacks(
            &state,
            &row.id,
            row.permissions.clone(),
            "system".into(),
            "system".into(),
            vec!["*".into()],
        );
        let config_json = json!({
            "plugin_id": &row.id,
            "version": &row.version,
            "permissions": &row.permissions,
        })
        .to_string();
        let loaded_clone = loaded.clone();
        let init =
            tokio::task::spawn_blocking(move || loaded_clone.call_init(callbacks, &config_json))
                .await;
        match init {
            Ok(Ok(())) => {
                state.plugins.store_loaded(&row.id, loaded);
            }
            Ok(Err(e)) => {
                let msg = e.to_string();
                let _ = state
                    .store
                    .update_plugin_status(&row.id, "error", Some(&msg), None)
                    .await;
            }
            Err(e) => {
                let msg = e.to_string();
                let _ = state
                    .store
                    .update_plugin_status(&row.id, "error", Some(&msg), None)
                    .await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_and_http_grants_are_scoped() {
        let grants = vec![
            "capability:containers.read@host:local".to_string(),
            "capability:sites.read@all".to_string(),
            "http:https://api.example.com".to_string(),
        ];
        assert!(capability_granted(&grants, "containers.read", "local"));
        assert!(!capability_granted(&grants, "containers.read", "remote"));
        assert!(capability_granted(&grants, "sites.read", "local"));
        assert!(!capability_granted(&grants, "host.metrics.read", "local"));
        let allowed = parse_http_url("https://api.example.com/v1").unwrap();
        assert!(http_granted(&grants, &allowed));
        let denied = parse_http_url("https://evil.example.com/v1").unwrap();
        assert!(!http_granted(&grants, &denied));
        let wildcard = vec!["http:*".to_string()];
        assert!(http_granted(&wildcard, &denied));
        assert!(valid_plugin_http_header("X-Trace-Id", "abc-123"));
        assert!(!valid_plugin_http_header("Bad Header", "x"));
        assert!(!valid_plugin_http_header("X-Test", "line1\r\nline2"));
        assert!(!valid_plugin_http_header("Authorization", "Bearer x"));
        assert!(!valid_plugin_http_header("Host", "evil"));
    }

    #[test]
    fn plugin_http_rejects_private_and_insecure_urls() {
        assert!(crate::alerts::ip_blocked(
            "127.0.0.1".parse().unwrap(),
            false
        ));
        assert!(crate::alerts::ip_blocked(
            "169.254.169.254".parse().unwrap(),
            false
        ));
        assert!(parse_http_url("http://api.example.com").unwrap().scheme == "http");
        assert!(parse_http_url("https://api.example.com").unwrap().scheme == "https");
    }
}
