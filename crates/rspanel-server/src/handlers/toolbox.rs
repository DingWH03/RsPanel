//! Controlled host toolbox: timezone, journald vacuum, Docker prune and update check.
use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use rspanel_proto::system_contract::{valid_journal_days, valid_prune_kind, valid_timezone_syntax};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

use crate::http_util::*;
use crate::state::AppState;

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

pub async fn toolbox_info(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let mut value = agent_call(&state, "host.toolbox.info", json!({})).await?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("host_id".into(), json!(host_id));
    }
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct TimezoneSetRequest {
    pub timezone: String,
    #[serde(default)]
    pub confirm: bool,
}

pub async fn toolbox_timezone_set(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<TimezoneSetRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    let tz = req.timezone.trim().to_string();
    if !valid_timezone_syntax(&tz) {
        return Err(ApiError::bad_request(
            "invalid timezone; use an IANA zone such as UTC or Asia/Shanghai",
        ));
    }
    if !req.confirm {
        return Err(ApiError::bad_request(
            "confirm=true is required to change the host timezone",
        ));
    }
    let value = state
        .agent
        .with_timeout(Duration::from_secs(30))
        .call("host.timezone.set", json!({"timezone": tz}))
        .await
        .map_err(|e| map_agent_error(e, &host_id))?;
    audit(
        &state,
        Some(&auth),
        "system.timezone.set",
        Some(&host_id),
        Some("host"),
        Some(&host_id),
        "success",
        None,
        Some(json!({"timezone": tz})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct JournalVacuumRequest {
    pub days: u32,
    #[serde(default)]
    pub confirm: bool,
}

pub async fn toolbox_journal_vacuum(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<JournalVacuumRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    if !valid_journal_days(req.days) {
        return Err(ApiError::bad_request("days must be 1..=365"));
    }
    if !req.confirm {
        return Err(ApiError::bad_request(
            "confirm=true is required to vacuum journald logs",
        ));
    }
    let value = state
        .agent
        .with_timeout(Duration::from_secs(120))
        .call("host.journal.vacuum", json!({"days": req.days}))
        .await
        .map_err(|e| map_agent_error(e, &host_id))?;
    audit(
        &state,
        Some(&auth),
        "system.journal_vacuum",
        Some(&host_id),
        Some("host"),
        Some(&host_id),
        "success",
        None,
        Some(json!({"days": req.days})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct DockerPruneRequest {
    pub kind: String,
    #[serde(default)]
    pub confirm: bool,
}

pub async fn toolbox_docker_prune(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<DockerPruneRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    let kind = req.kind.trim().to_ascii_lowercase();
    if !valid_prune_kind(&kind) {
        return Err(ApiError::bad_request(
            "kind must be containers, images, volumes or networks",
        ));
    }
    if !req.confirm {
        return Err(ApiError::bad_request(
            "confirm=true is required to prune Docker resources",
        ));
    }
    let value = state
        .agent
        .with_timeout(Duration::from_secs(120))
        .call("host.docker.prune", json!({"kind": kind}))
        .await
        .map_err(|e| map_agent_error(e, &host_id))?;
    audit(
        &state,
        Some(&auth),
        "system.docker_prune",
        Some(&host_id),
        Some("host"),
        Some(&host_id),
        "success",
        None,
        Some(json!({"kind": kind})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

pub async fn toolbox_updates(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let value = state
        .agent
        .with_timeout(Duration::from_secs(60))
        .call("host.updates.check", json!({}))
        .await
        .map_err(|e| map_agent_error(e, &host_id))?;
    Ok(Json(value))
}
