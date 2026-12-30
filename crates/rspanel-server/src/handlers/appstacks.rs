//! HTTP handlers for Compose stacks and app-store install/upgrade/uninstall.
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{AppStackRow, JobRow};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;

use crate::appstacks;
use crate::handlers::job_row_to_dto;
use crate::http_util::*;
use crate::state::AppState;

fn accepted_job(job: &JobRow) -> Response {
    let mut resp = (StatusCode::ACCEPTED, Json(job_row_to_dto(job))).into_response();
    if let Ok(v) = header::HeaderValue::from_str(&format!("/api/v1/jobs/{}", job.id)) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

async fn create_stack_job(
    state: &AppState,
    auth: &AuthUser,
    kind: &str,
    stack: &AppStackRow,
    params: Value,
    message: String,
) -> Result<JobRow, ApiError> {
    let job_id = new_id();
    let now = now_ms();
    let job = JobRow {
        id: job_id.clone(),
        host_id: stack.host_id.clone(),
        kind: kind.into(),
        target_type: Some("app_stack".into()),
        target_id: Some(stack.id.clone()),
        status: "queued".into(),
        progress: Some(0),
        message: Some(message),
        result_json: None,
        error_json: None,
        created_by: Some(auth.user_id.clone()),
        created_at: now,
        started_at: None,
        finished_at: None,
        params,
        operation_id: Some(new_id()),
        fencing_token: Some(uuid::Uuid::now_v7().to_string()),
        attempt: 1,
        cancel_requested_at: None,
        lease_expires_at: None,
    };
    state.store.create_job(&job).await.map_err(db_err)?;
    state.events.publish(EventEnvelope {
        topic: "job".into(),
        event_type: "job.created".into(),
        ts: now,
        payload: json!({
            "job_id": job_id,
            "host_id": stack.host_id,
            "kind": kind,
            "target_id": stack.id,
            "status": "queued",
            "actor": auth.username
        }),
    });
    Ok(job)
}

#[derive(Debug, Deserialize, Default)]
pub struct StackListQuery {
    pub host_id: Option<String>,
}

pub async fn stacks_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<StackListQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    let host = q.host_id.as_deref().filter(|s| !s.is_empty());
    if let Some(h) = host
        && h != "local"
    {
        return Err(ApiError::not_found("host not found"));
    }
    let stacks = state.store.list_app_stacks(host).await.map_err(db_err)?;
    let mut items = Vec::new();
    for stack in &stacks {
        items.push(appstacks::stack_dto(&state, stack).await);
    }
    Ok(Json(json!({ "items": items })))
}

pub async fn stacks_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    let stack = state
        .store
        .get_app_stack(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app stack not found"))?;
    Ok(Json(appstacks::stack_dto(&state, &stack).await))
}

#[derive(Debug, Deserialize)]
pub struct CreateStackRequest {
    #[serde(default = "default_local")]
    pub host_id: String,
    pub name: String,
    pub compose_yaml: String,
}

fn default_local() -> String {
    "local".into()
}

pub async fn stacks_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateStackRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let stack = appstacks::plan_custom(
        &state,
        Some(&auth.user_id),
        &req.host_id,
        &req.name,
        &req.compose_yaml,
    )
    .await?;
    let job = create_stack_job(
        &state,
        &auth,
        "app-stack.apply",
        &stack,
        json!({"stack_id": stack.id, "action": "custom-install"}),
        format!("deploy stack {}", stack.name),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "stacks.apply",
        Some(&stack.host_id),
        Some("app_stack"),
        Some(&stack.id),
        "success",
        None,
        Some(json!({"name": stack.name, "job_id": job.id, "source": "custom"})),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}

#[derive(Debug, Deserialize)]
pub struct StackActionRequest {
    pub action: String,
}

pub async fn stacks_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<StackActionRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let mut stack = state
        .store
        .get_app_stack(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app stack not found"))?;
    let action = req.action.trim();
    if !matches!(action, "up" | "down" | "restart" | "reapply") {
        return Err(ApiError::bad_request(
            "action must be up, down, restart or reapply",
        ));
    }
    if matches!(
        stack.status.as_str(),
        "installing" | "upgrading" | "applying" | "stopping"
    ) {
        return Err(ApiError::conflict(
            "stack_busy",
            "stack already has an operation in progress",
        ));
    }
    stack.status = if action == "down" {
        "stopping".into()
    } else {
        "applying".into()
    };
    stack.last_error = None;
    stack.updated_at = now_ms();
    state.store.update_app_stack(&stack).await.map_err(db_err)?;
    let (kind, params, message) = if action == "reapply" {
        (
            "app-stack.apply",
            json!({"stack_id": stack.id, "action": "reapply"}),
            format!("reapply stack {}", stack.name),
        )
    } else {
        (
            "app-stack.action",
            json!({"stack_id": stack.id, "action": action}),
            format!("{action} stack {}", stack.name),
        )
    };
    let job = create_stack_job(&state, &auth, kind, &stack, params, message).await?;
    let audit_action = match action {
        "down" => "stacks.down",
        "restart" => "stacks.restart",
        _ => "stacks.apply",
    };
    audit(
        &state,
        Some(&auth),
        audit_action,
        Some(&stack.host_id),
        Some("app_stack"),
        Some(&stack.id),
        "success",
        None,
        Some(json!({"name": stack.name, "action": action, "job_id": job.id})),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}

#[derive(Debug, Deserialize, Default)]
pub struct DeleteStackQuery {
    pub remove_volumes: Option<bool>,
    pub confirm: Option<String>,
}

pub async fn stacks_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<DeleteStackQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let stack = state
        .store
        .get_app_stack(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app stack not found"))?;
    if matches!(
        stack.status.as_str(),
        "installing" | "upgrading" | "applying" | "stopping"
    ) {
        return Err(ApiError::conflict(
            "stack_busy",
            "stack already has an operation in progress",
        ));
    }
    let remove_volumes = q.remove_volumes.unwrap_or(false);
    if remove_volumes {
        let confirm = q.confirm.as_deref().unwrap_or("");
        if confirm != stack.name {
            return Err(ApiError::bad_request(
                "confirm must match the stack name when remove_volumes=true",
            ));
        }
    }
    let result = state
        .agent
        .with_timeout(Duration::from_secs(900))
        .call(
            "containers.stacks.remove",
            json!({"stack_id": stack.id, "remove_volumes": remove_volumes}),
        )
        .await
        .map_err(|e| map_agent_error(e, &stack.host_id))?;
    appstacks::delete_stack_record(&state, &stack).await;
    let audit_action = if stack.source == "template" {
        "apps.uninstall"
    } else {
        "stacks.remove"
    };
    audit(
        &state,
        Some(&auth),
        audit_action,
        Some(&stack.host_id),
        Some("app_stack"),
        Some(&stack.id),
        "success",
        None,
        Some(json!({
            "name": stack.name,
            "remove_volumes": remove_volumes,
            "result": result
        })),
        Some(&headers),
    )
    .await;
    state.events.publish(EventEnvelope {
        topic: "resources".into(),
        event_type: "app_stack.status".into(),
        ts: now_ms(),
        payload: json!({
            "host_id": stack.host_id,
            "stack_id": stack.id,
            "name": stack.name,
            "status": "removed"
        }),
    });
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Deserialize, Default)]
pub struct StackLogQuery {
    pub service: Option<String>,
    pub tail: Option<u32>,
    pub q: Option<String>,
}

pub async fn stacks_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<StackLogQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    let stack = state
        .store
        .get_app_stack(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app stack not found"))?;
    let value = agent_call(
        &state,
        "containers.stacks.logs",
        json!({
            "stack_id": stack.id,
            "service": q.service.as_deref().filter(|s| !s.trim().is_empty()),
            "tail": q.tail.unwrap_or(200).clamp(1, 2000),
            "q": q.q
        }),
    )
    .await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct InstallRequest {
    #[serde(default = "default_local")]
    pub host_id: String,
    pub source_id: String,
    pub app_id: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub variables: Option<Map<String, Value>>,
}

pub async fn appstore_install(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<InstallRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let stack = appstacks::plan_install(
        &state,
        Some(&auth.user_id),
        appstacks::InstallParams {
            host_id: req.host_id,
            source_id: req.source_id.clone(),
            app_id: req.app_id.clone(),
            version: req.version.clone(),
            name: req.name.clone(),
            variables: req.variables.unwrap_or_default(),
        },
    )
    .await?;
    let job = create_stack_job(
        &state,
        &auth,
        "app-stack.apply",
        &stack,
        json!({"stack_id": stack.id, "action": "install"}),
        format!("install app {}", stack.name),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "apps.install",
        Some(&stack.host_id),
        Some("app_stack"),
        Some(&stack.id),
        "success",
        None,
        Some(json!({
            "name": stack.name,
            "source_id": req.source_id,
            "app_id": req.app_id,
            "version": stack.app_template_version,
            "job_id": job.id
        })),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}

#[derive(Debug, Deserialize, Default)]
pub struct UpgradeRequest {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub variables: Option<Map<String, Value>>,
}

pub async fn appstore_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(stack_id): Path<String>,
    Json(req): Json<UpgradeRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let plan = appstacks::plan_upgrade(
        &state,
        Some(&auth.user_id),
        &stack_id,
        req.version.clone(),
        &req.variables.unwrap_or_default(),
    )
    .await?;
    let job = create_stack_job(
        &state,
        &auth,
        "app-stack.apply",
        &plan.stack,
        json!({
            "stack_id": plan.stack.id,
            "action": "upgrade",
            "rollback": plan.rollback
        }),
        format!("upgrade app {}", plan.stack.name),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "apps.upgrade",
        Some(&plan.stack.host_id),
        Some("app_stack"),
        Some(&plan.stack.id),
        "success",
        None,
        Some(json!({
            "name": plan.stack.name,
            "version": plan.stack.app_template_version,
            "job_id": job.id
        })),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}
