//! Security mutation/inspection endpoints: firewall, SSH confirmation window and fail2ban.
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::now_ms;
use rspanel_proto::*;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;

use crate::http_util::*;
use crate::state::AppState;

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

fn publish_security(state: &AppState, event_type: &str, host_id: &str, mut payload: Value) {
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("host_id".into(), json!(host_id));
        obj.insert("ts".into(), json!(now_ms()));
    }
    state.events.publish(EventEnvelope {
        topic: "resources".into(),
        event_type: event_type.into(),
        ts: now_ms(),
        payload,
    });
}

fn rule_covers_ssh(rule: &Value, ssh_port: u16) -> Option<bool> {
    let action = rule.get("action").and_then(Value::as_str)?;
    if !matches!(action, "allow" | "deny" | "reject") {
        return None;
    }
    let protocol = rule
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("any");
    if !matches!(protocol.to_ascii_lowercase().as_str(), "tcp" | "any") {
        return None;
    }
    let covers = match rule.get("port").and_then(Value::as_str).map(str::trim) {
        None | Some("") => true,
        Some(raw) => {
            let parts: Vec<&str> = raw.split(&[':', '-'][..]).collect();
            match parts.as_slice() {
                [p] => p.parse::<u16>().map(|n| n == ssh_port).unwrap_or(false),
                [a, b] => match (a.parse::<u16>(), b.parse::<u16>()) {
                    (Ok(start), Ok(end)) => start <= ssh_port && ssh_port <= end,
                    _ => false,
                },
                _ => false,
            }
        }
    };
    covers.then_some(action == "allow")
}

fn desired_allows_ssh(rules: &[Value], default_inbound: &str, ssh_port: u16) -> bool {
    let mut allowed = default_inbound == "allow";
    for rule in rules {
        if let Some(is_allow) = rule_covers_ssh(rule, ssh_port) {
            allowed = is_allow;
        }
    }
    allowed
}

pub async fn firewall_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "security.firewall.status", json!({})).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct FirewallApplyRequest {
    #[serde(default)]
    pub default_inbound: Option<String>,
    #[serde(default)]
    pub rules: Value,
    #[serde(default)]
    pub expected_version: Option<String>,
    #[serde(default)]
    pub confirm: bool,
}

pub async fn firewall_apply(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<FirewallApplyRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    let rules = req
        .rules
        .as_array()
        .cloned()
        .ok_or_else(|| ApiError::bad_request("rules must be an array"))?;
    if rules.len() > 200 {
        return Err(ApiError::bad_request("too many firewall rules (max 200)"));
    }
    let default_inbound = req
        .default_inbound
        .unwrap_or_else(|| "deny".into())
        .trim()
        .to_ascii_lowercase();
    if !matches!(default_inbound.as_str(), "allow" | "deny" | "reject") {
        return Err(ApiError::bad_request(
            "default_inbound must be allow, deny or reject",
        ));
    }
    let ssh_port = match state.agent.call("security.ssh.status", json!({})).await {
        Ok(v) => v
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(22),
        Err(_) => 22,
    };
    if !req.confirm && !desired_allows_ssh(&rules, &default_inbound, ssh_port) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "confirmation_required",
            format!(
                "desired firewall rules do not allow SSH port {ssh_port}; set confirm=true after verifying access"
            ),
        ));
    }
    let mut params = json!({
        "default_inbound": default_inbound,
        "rules": rules,
    });
    if let Some(version) = req.expected_version.filter(|v| !v.is_empty()) {
        params["version"] = json!(version);
    }
    let result = match state.agent.call("security.firewall.apply", params).await {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &host_id);
            audit(
                &state,
                Some(&auth),
                "security.firewall.apply",
                Some(&host_id),
                Some("firewall"),
                Some(&host_id),
                "failure",
                Some(&api_err.code),
                Some(json!({"default_inbound": default_inbound, "rules": rules.len()})),
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    audit(
        &state,
        Some(&auth),
        "security.firewall.apply",
        Some(&host_id),
        Some("firewall"),
        Some(&host_id),
        "success",
        None,
        Some(json!({
            "default_inbound": default_inbound,
            "rules": rules.len(),
            "version": result.get("status").and_then(|s| s.get("version")),
            "snapshot": result.get("snapshot"),
            "rolled_back": false
        })),
        Some(&headers),
    )
    .await;
    publish_security(
        &state,
        "security.firewall.applied",
        &host_id,
        json!({
            "default_inbound": default_inbound,
            "rules": rules.len(),
            "version": result.get("status").and_then(|s| s.get("version"))
        }),
    );
    Ok(Json(result))
}

#[derive(Debug, Deserialize, Default)]
pub struct FirewallToggleRequest {
    #[serde(default)]
    pub confirm: bool,
}

async fn firewall_toggle(
    state: Arc<AppState>,
    headers: HeaderMap,
    host_id: String,
    req: FirewallToggleRequest,
    enabled: bool,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    if !req.confirm {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "confirmation_required",
            "enabling/disabling the firewall requires explicit confirm=true",
        ));
    }
    let action = if enabled {
        "security.firewall.enable"
    } else {
        "security.firewall.disable"
    };
    let result = match state
        .agent
        .call(
            "security.firewall.set_enabled",
            json!({"enabled": enabled, "confirm": true}),
        )
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &host_id);
            audit(
                &state,
                Some(&auth),
                action,
                Some(&host_id),
                Some("firewall"),
                Some(&host_id),
                "failure",
                Some(&api_err.code),
                None,
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    audit(
        &state,
        Some(&auth),
        action,
        Some(&host_id),
        Some("firewall"),
        Some(&host_id),
        "success",
        None,
        Some(json!({"enabled": enabled, "changed": result.get("changed")})),
        Some(&headers),
    )
    .await;
    publish_security(
        &state,
        if enabled {
            "security.firewall.enabled"
        } else {
            "security.firewall.disabled"
        },
        &host_id,
        json!({"enabled": enabled}),
    );
    Ok(Json(result))
}

pub async fn firewall_enable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<FirewallToggleRequest>,
) -> Result<Json<Value>, ApiError> {
    firewall_toggle(state, headers, host_id, req, true).await
}

pub async fn firewall_disable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<FirewallToggleRequest>,
) -> Result<Json<Value>, ApiError> {
    firewall_toggle(state, headers, host_id, req, false).await
}

pub async fn ssh_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "security.ssh.status", json!({})).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct SshApplyRequest {
    pub options: Value,
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

pub async fn ssh_apply(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<SshApplyRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    if !req.options.is_object() {
        return Err(ApiError::bad_request("options must be an object"));
    }
    let ttl_secs = req.ttl_secs.unwrap_or(60);
    if !(10..=600).contains(&ttl_secs) {
        return Err(ApiError::bad_request(
            "ttl_secs must be between 10 and 600 seconds",
        ));
    }
    let result = match state
        .agent
        .call(
            "security.ssh.apply",
            json!({"options": req.options, "ttl_secs": ttl_secs}),
        )
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &host_id);
            audit(
                &state,
                Some(&auth),
                "security.ssh.apply",
                Some(&host_id),
                Some("ssh"),
                Some(&host_id),
                "failure",
                Some(&api_err.code),
                Some(json!({"options": req.options})),
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    let operation_id = result
        .get("operation_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let expires_at = result.get("expires_at").and_then(Value::as_i64);
    audit(
        &state,
        Some(&auth),
        "security.ssh.apply",
        Some(&host_id),
        Some("ssh"),
        Some(&host_id),
        "success",
        None,
        Some(json!({
            "operation_id": operation_id,
            "expires_at": expires_at,
            "options": result.get("options")
        })),
        Some(&headers),
    )
    .await;
    // Never publish the confirmation token over SSE; only metadata.
    publish_security(
        &state,
        "ssh.pending_confirm",
        &host_id,
        json!({
            "operation_id": operation_id,
            "expires_at": expires_at,
            "ttl_secs": ttl_secs
        }),
    );
    let mut resp = (StatusCode::ACCEPTED, Json(result)).into_response();
    if let Ok(v) =
        axum::http::header::HeaderValue::from_str(&format!("/api/v1/hosts/{host_id}/security/ssh"))
    {
        resp.headers_mut().insert(axum::http::header::LOCATION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
pub struct SshConfirmRequest {
    pub confirm_token: String,
}

pub async fn ssh_confirm(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<SshConfirmRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    let token = req.confirm_token.trim().to_string();
    if token.is_empty() || token.len() > 256 {
        return Err(ApiError::bad_request("invalid confirmation token"));
    }
    let result = match state
        .agent
        .call("security.ssh.confirm", json!({"confirm_token": token}))
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &host_id);
            audit(
                &state,
                Some(&auth),
                "security.ssh.confirm",
                Some(&host_id),
                Some("ssh"),
                Some(&host_id),
                "failure",
                Some(&api_err.code),
                None,
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    audit(
        &state,
        Some(&auth),
        "security.ssh.confirm",
        Some(&host_id),
        Some("ssh"),
        Some(&host_id),
        "success",
        None,
        Some(json!({"operation_id": result.get("operation_id")})),
        Some(&headers),
    )
    .await;
    publish_security(
        &state,
        "ssh.confirmed",
        &host_id,
        json!({"operation_id": result.get("operation_id")}),
    );
    Ok(Json(result))
}

pub async fn fail2ban_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "security.fail2ban.status", json!({})).await?;
    Ok(Json(value))
}

pub async fn fail2ban_install(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    crate::handlers::create_component_install_job(
        &state,
        &auth,
        &headers,
        &host_id,
        "fail2ban",
        "security.fail2ban.install",
    )
    .await
}

#[derive(Debug, Deserialize, Default)]
pub struct Fail2banJailRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub params: Option<Value>,
}

pub async fn fail2ban_jail_set(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((host_id, jail)): Path<(String, String)>,
    Json(req): Json<Fail2banJailRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    if req.enabled.is_none() && req.params.is_none() {
        return Err(ApiError::bad_request("enabled or params must be provided"));
    }
    if let Some(params) = &req.params {
        if !params.is_object() {
            return Err(ApiError::bad_request("params must be an object"));
        }
        if params.as_object().is_some_and(|m| m.len() > 16) {
            return Err(ApiError::bad_request("too many jail parameters"));
        }
    }
    let has_params = req.params.is_some();
    let mut payload = Map::new();
    payload.insert("jail".into(), json!(jail));
    if let Some(enabled) = req.enabled {
        payload.insert("enabled".into(), json!(enabled));
    }
    if let Some(params) = req.params {
        payload.insert("params".into(), params);
    }
    let result = match state
        .agent
        .call("security.fail2ban.jail_set", Value::Object(payload))
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &host_id);
            audit(
                &state,
                Some(&auth),
                "security.fail2ban.jail_set",
                Some(&host_id),
                Some("fail2ban_jail"),
                Some(&jail),
                "failure",
                Some(&api_err.code),
                Some(json!({"jail": jail, "enabled": req.enabled})),
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    audit(
        &state,
        Some(&auth),
        "security.fail2ban.jail_set",
        Some(&host_id),
        Some("fail2ban_jail"),
        Some(&jail),
        "success",
        None,
        Some(json!({"jail": jail, "enabled": req.enabled, "has_params": has_params})),
        Some(&headers),
    )
    .await;
    publish_security(
        &state,
        "security.fail2ban.jail_set",
        &host_id,
        json!({"jail": jail, "enabled": req.enabled}),
    );
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
pub struct Fail2banUnbanRequest {
    pub ip: String,
}

pub async fn fail2ban_unban(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((host_id, jail)): Path<(String, String)>,
    Json(req): Json<Fail2banUnbanRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    let ip = req.ip.trim();
    if ip.is_empty() || ip.len() > 64 {
        return Err(ApiError::bad_request("invalid IP address"));
    }
    let result = match state
        .agent
        .call("security.fail2ban.unban", json!({"jail": jail, "ip": ip}))
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &host_id);
            audit(
                &state,
                Some(&auth),
                "security.fail2ban.unban",
                Some(&host_id),
                Some("fail2ban_jail"),
                Some(&jail),
                "failure",
                Some(&api_err.code),
                Some(json!({"jail": jail, "ip": ip})),
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    audit(
        &state,
        Some(&auth),
        "security.fail2ban.unban",
        Some(&host_id),
        Some("fail2ban_jail"),
        Some(&jail),
        "success",
        None,
        Some(json!({"jail": jail, "ip": ip})),
        Some(&headers),
    )
    .await;
    publish_security(
        &state,
        "security.fail2ban.unban",
        &host_id,
        json!({"jail": jail, "ip": ip}),
    );
    Ok(Json(result))
}

pub async fn baseline_check(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:read")?;
    ensure_local(&host_id)?;
    let mut value = agent_call(&state, "security.baseline.check", json!({})).await?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("host_id".into(), json!(host_id));
        obj.insert("ts".into(), json!(now_ms()));
    }
    Ok(Json(value))
}
