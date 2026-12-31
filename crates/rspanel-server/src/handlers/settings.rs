//! System info, settings and panel operations handlers.
use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use rspanel_proto::*;
use serde_json::json;
use std::sync::Arc;

use crate::http_util::*;
use crate::state::AppState;

pub async fn system_info(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<SystemInfo>, ApiError> {
    let _auth = authenticate(&state, &headers).await?;
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_else(|_| "unknown".into())
        .trim()
        .to_string();
    let initialized = state.store.count_users().await.map_err(db_err)? > 0;
    let connected = state.agent.health().await.is_ok();
    Ok(Json(SystemInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        build: format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        server_hostname: hostname,
        initialized,
        agent_connected: connected,
        host_id: "local".into(),
    }))
}

async fn load_settings(state: &AppState) -> SettingsDto {
    let site_name = match state
        .store
        .get_setting("site_name")
        .await
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::to_string))
    {
        Some(v) => v,
        None => "RsPanel".into(),
    };
    let language = match state
        .store
        .get_setting("language")
        .await
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::to_string))
    {
        Some(v) => v,
        None => "zh-CN".into(),
    };
    let get_u64 = |key: &'static str, default: u64| async move {
        state
            .store
            .get_setting(key)
            .await
            .ok()
            .flatten()
            .and_then(|v| v.as_u64())
            .unwrap_or(default)
    };
    let security_entrance = match state
        .store
        .get_setting("security_entrance")
        .await
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::to_string))
    {
        Some(v) => v,
        None => state
            .security_entrance
            .read()
            .map(|v| v.clone())
            .unwrap_or_default(),
    };
    SettingsDto {
        site_name,
        language,
        security_entrance,
        audit_days: get_u64("audit_days", state.config.retention.audit_days).await,
        job_days: get_u64("job_days", state.config.retention.job_days).await,
        job_log_days: get_u64("job_log_days", state.config.retention.job_log_days).await,
        metric_1m_days: get_u64("metric_1m_days", state.config.retention.metric_1m_days).await,
        metric_5m_days: get_u64("metric_5m_days", state.config.retention.metric_5m_days).await,
    }
}

pub async fn settings_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<SettingsDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "settings:read")?;
    Ok(Json(load_settings(&state).await))
}

pub async fn settings_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<UpdateSettingsRequest>,
) -> Result<Json<SettingsDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "settings:manage")?;
    check_csrf(&auth, &headers)?;
    if let Some(v) = req.site_name {
        if v.trim().is_empty() || v.len() > 64 {
            return Err(ApiError::bad_request("invalid site_name"));
        }
        state
            .store
            .set_setting("site_name", &json!(v), Some(&auth.user_id))
            .await
            .map_err(db_err)?;
    }
    if let Some(v) = req.language {
        if v != "zh-CN" && v != "en" {
            return Err(ApiError::bad_request("language must be zh-CN or en"));
        }
        state
            .store
            .set_setting("language", &json!(v), Some(&auth.user_id))
            .await
            .map_err(db_err)?;
    }
    if let Some(v) = req.security_entrance {
        let normalized = v.trim().trim_matches('/').to_string();
        if !normalized.is_empty()
            && (normalized.len() < 4
                || normalized.len() > 64
                || !normalized
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        {
            return Err(ApiError::bad_request(
                "security_entrance must be empty or 4-64 chars of letters, digits, _ or -",
            ));
        }
        if matches!(
            normalized.as_str(),
            "api" | "assets" | "healthz" | "readyz" | "login" | "setup" | "plugin-ui"
        ) {
            return Err(ApiError::bad_request("reserved security_entrance"));
        }
        state
            .store
            .set_setting("security_entrance", &json!(normalized), Some(&auth.user_id))
            .await
            .map_err(db_err)?;
        *state.security_entrance.write().unwrap() = normalized;
    }
    for (key, val) in [
        ("audit_days", req.audit_days),
        ("job_days", req.job_days),
        ("job_log_days", req.job_log_days),
        ("metric_1m_days", req.metric_1m_days),
        ("metric_5m_days", req.metric_5m_days),
    ] {
        if let Some(v) = val {
            if !(1..=3650).contains(&v) {
                return Err(ApiError::bad_request(format!("{key} out of range")));
            }
            state
                .store
                .set_setting(key, &json!(v), Some(&auth.user_id))
                .await
                .map_err(db_err)?;
        }
    }
    audit(
        &state,
        Some(&auth),
        "settings.update",
        None,
        Some("settings"),
        None,
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(Json(load_settings(&state).await))
}
