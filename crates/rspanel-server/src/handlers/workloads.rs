//! Component install and basic container/image actions.
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::*;
use rspanel_storage::JobRow;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::handlers::job_row_to_dto;
use crate::http_util::*;
use crate::state::AppState;

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

pub async fn containers_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<ContainerStatusDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    let value = agent_call(&state, "containers.status", json!({})).await?;
    let dto: ContainerStatusDto =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(dto))
}

pub async fn containers_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    match agent_call(&state, "containers.list", json!({})).await {
        Ok(v) => Ok(Json(v)),
        Err(e) if e.code == "dependency_missing" => {
            Ok(Json(json!({"items": [], "message": e.detail})))
        }
        Err(e) => Err(e),
    }
}

pub async fn images_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    match agent_call(&state, "containers.images.list", json!({})).await {
        Ok(v) => Ok(Json(v)),
        Err(e) if e.code == "dependency_missing" => {
            Ok(Json(json!({"items": [], "message": e.detail})))
        }
        Err(e) => Err(e),
    }
}

pub async fn components_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "components.status", json!({})).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct InstallComponentRequest {
    pub component: String,
}

pub async fn components_install(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<InstallComponentRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    ensure_local(&host_id)?;
    let component = req.component.trim().to_ascii_lowercase();
    let required_perm = match component.as_str() {
        "nginx" => "sites:manage",
        "docker" => "containers:manage",
        "fail2ban" => "security:manage",
        _ => {
            return Err(ApiError::bad_request(
                "component must be nginx, docker or fail2ban",
            ));
        }
    };
    require_perm(&auth, required_perm)?;
    check_csrf(&auth, &headers)?;
    create_component_install_job(
        &state,
        &auth,
        &headers,
        &host_id,
        &component,
        "components.install",
    )
    .await
}

pub(crate) async fn create_component_install_job(
    state: &Arc<AppState>,
    auth: &AuthUser,
    headers: &HeaderMap,
    host_id: &str,
    component: &str,
    audit_action: &str,
) -> Result<Response, ApiError> {
    let job_id = new_id();
    let op_id = new_id();
    let fencing = uuid::Uuid::now_v7().to_string();
    let now = now_ms();
    let row = JobRow {
        id: job_id.clone(),
        host_id: host_id.to_string(),
        kind: "components.install".into(),
        target_type: Some("component".into()),
        target_id: Some(component.to_string()),
        status: "queued".into(),
        progress: Some(0),
        message: Some(format!("install component {component}")),
        result_json: None,
        error_json: None,
        created_by: Some(auth.user_id.clone()),
        created_at: now,
        started_at: None,
        finished_at: None,
        params: json!({"component": component}),
        operation_id: Some(op_id),
        fencing_token: Some(fencing),
        attempt: 1,
        cancel_requested_at: None,
        lease_expires_at: None,
    };
    state.store.create_job(&row).await.map_err(db_err)?;
    state.events.publish(EventEnvelope {
        topic: "job".into(),
        event_type: "job.created".into(),
        ts: now,
        payload: json!({
            "job_id": job_id,
            "host_id": host_id,
            "kind": "components.install",
            "component": component,
            "status": "queued",
            "actor": auth.username
        }),
    });
    audit(
        state,
        Some(auth),
        audit_action,
        Some(host_id),
        Some("component"),
        Some(component),
        "success",
        None,
        Some(json!({"component": component, "job_id": job_id})),
        Some(headers),
    )
    .await;
    let dto = job_row_to_dto(&row);
    let mut resp = (StatusCode::ACCEPTED, Json(dto)).into_response();
    if let Ok(v) = axum::http::header::HeaderValue::from_str(&format!("/api/v1/jobs/{job_id}")) {
        resp.headers_mut().insert(axum::http::header::LOCATION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
pub struct ContainerAction {
    pub action: String,
}

pub async fn containers_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ContainerAction>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    if !rspanel_proto::container_contract::valid_container_ref(&id) {
        return Err(ApiError::bad_request("invalid container id/name"));
    }
    if !matches!(
        req.action.as_str(),
        "start" | "stop" | "restart" | "pause" | "unpause" | "kill"
    ) {
        return Err(ApiError::bad_request(
            "unsupported action; use DELETE /api/v1/containers/{id}?confirm=true to remove a container",
        ));
    }
    let value = agent_call(
        &state,
        "containers.action",
        json!({"id": id, "action": req.action}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "containers.action",
        Some("local"),
        Some("container"),
        Some(&id),
        "success",
        None,
        Some(json!({"action": req.action})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}
