//! Extended container/image/network/volume/daemon-config API handlers.
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::{EventEnvelope, TerminalSessionDto};
use rspanel_storage::JobRow;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::AtomicI64;
use std::time::Duration;

use crate::handlers::job_row_to_dto;
use crate::http_util::*;
use crate::state::{AppState, TerminalSession};

fn default_local() -> String {
    "local".into()
}

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

use rspanel_proto::container_contract::{
    valid_container_ref, valid_image_ref, valid_resource_name,
};

fn accepted_job(job: &JobRow) -> Response {
    let mut resp = (StatusCode::ACCEPTED, Json(job_row_to_dto(job))).into_response();
    if let Ok(v) = header::HeaderValue::from_str(&format!("/api/v1/jobs/{}", job.id)) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

// ---------- container detail / stats / delete / exec ----------

pub async fn container_detail(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    if !valid_container_ref(&id) {
        return Err(ApiError::bad_request("invalid container id/name"));
    }
    let value = agent_call(&state, "containers.inspect", json!({"id": id})).await?;
    Ok(Json(value))
}

pub async fn container_stats(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    if !valid_container_ref(&id) {
        return Err(ApiError::bad_request("invalid container id/name"));
    }
    let value = agent_call(&state, "containers.stats", json!({"id": id})).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize, Default)]
pub struct DeleteContainerQuery {
    pub force: Option<bool>,
    pub confirm: Option<bool>,
}

pub async fn container_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<DeleteContainerQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    if !valid_container_ref(&id) {
        return Err(ApiError::bad_request("invalid container id/name"));
    }
    let force = q.force.unwrap_or(false);
    if q.confirm != Some(true) {
        return Err(ApiError::bad_request(
            "confirm=true is required to remove a container",
        ));
    }
    agent_call(
        &state,
        "containers.remove",
        json!({"id": id, "force": force}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "containers.remove",
        Some("local"),
        Some("container"),
        Some(&id),
        "success",
        None,
        Some(json!({"force": force})),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Deserialize)]
pub struct ContainerExecRequest {
    #[serde(default = "default_local")]
    pub host_id: String,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
}
fn default_cols() -> u16 {
    120
}
fn default_rows() -> u16 {
    32
}

pub async fn container_exec(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ContainerExecRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    require_perm(&auth, "terminal:use")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    if !valid_container_ref(&id) {
        return Err(ApiError::bad_request("invalid container id/name"));
    }
    let shell = req.shell.as_deref().unwrap_or("/bin/sh").trim();
    if !matches!(shell, "" | "sh" | "bash" | "/bin/sh" | "/bin/bash") {
        return Err(ApiError::bad_request(
            "shell must be sh, bash, /bin/sh or /bin/bash",
        ));
    }
    let shell = if shell.is_empty() { "/bin/sh" } else { shell };
    if req.cols == 0 || req.rows == 0 || req.cols > 500 || req.rows > 500 {
        return Err(ApiError::bad_request("invalid terminal size"));
    }
    let max_sessions = state.config.terminal.max_sessions_per_user.max(1) as usize;
    {
        let terminals = state.terminals.lock().await;
        let active = terminals
            .values()
            .filter(|s| s.user_id == auth.user_id)
            .count();
        if active >= max_sessions {
            return Err(ApiError::conflict(
                "session_limit",
                format!("maximum {max_sessions} active terminal sessions per user"),
            ));
        }
    }
    let value = match state
        .agent
        .call(
            "terminal.open",
            json!({
                "container_id": id,
                "shell": shell,
                "cols": req.cols,
                "rows": req.rows
            }),
        )
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &req.host_id);
            audit(
                &state,
                Some(&auth),
                "containers.exec",
                Some(&req.host_id),
                Some("container"),
                Some(&id),
                "failure",
                Some(&api_err.code),
                Some(json!({"shell": shell, "cols": req.cols, "rows": req.rows})),
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    let stream_id = value
        .get("stream_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("agent did not return stream_id"))?
        .to_string();
    let socket_path = value
        .get("socket_path")
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| ApiError::internal("agent did not return socket_path"))?;
    let session_id = new_id();
    let now = now_ms();
    state.terminals.lock().await.insert(
        session_id.clone(),
        TerminalSession {
            session_id: session_id.clone(),
            stream_id,
            user_id: auth.user_id.clone(),
            host_id: req.host_id.clone(),
            socket_path,
            created_at: now,
            last_activity: Arc::new(AtomicI64::new(now)),
        },
    );
    audit(
        &state,
        Some(&auth),
        "containers.exec",
        Some(&req.host_id),
        Some("container"),
        Some(&id),
        "success",
        None,
        Some(json!({
            "shell": shell,
            "cols": req.cols,
            "rows": req.rows,
            "session_id": session_id
        })),
        Some(&headers),
    )
    .await;
    let dto = TerminalSessionDto {
        session_id: session_id.clone(),
        host_id: req.host_id,
        ws_url: format!("/api/v1/ws/terminal/{session_id}"),
    };
    Ok((StatusCode::CREATED, Json(dto)).into_response())
}

// ---------- images ----------

#[derive(Debug, Deserialize)]
pub struct ImagePullRequest {
    #[serde(default = "default_local")]
    pub host_id: String,
    pub image: String,
}

pub async fn image_pull(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ImagePullRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    let image = req.image.trim().to_string();
    if !valid_image_ref(&image) {
        return Err(ApiError::bad_request("invalid image reference"));
    }
    let job_id = new_id();
    let ts = now_ms();
    let job = JobRow {
        id: job_id.clone(),
        host_id: req.host_id.clone(),
        kind: "containers.image.pull".into(),
        target_type: Some("image".into()),
        target_id: Some(image.clone()),
        status: "queued".into(),
        progress: Some(0),
        message: Some(format!("pull image {image}")),
        result_json: None,
        error_json: None,
        created_by: Some(auth.user_id.clone()),
        created_at: ts,
        started_at: None,
        finished_at: None,
        params: json!({"image": image}),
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
        ts,
        payload: json!({
            "job_id": job_id,
            "host_id": req.host_id,
            "kind": "containers.image.pull",
            "target_id": image,
            "status": "queued",
            "actor": auth.username
        }),
    });
    audit(
        &state,
        Some(&auth),
        "containers.images.pull",
        Some(&req.host_id),
        Some("image"),
        Some(&image),
        "success",
        None,
        Some(json!({"image": image, "job_id": job_id})),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}

#[derive(Debug, Deserialize, Default)]
pub struct ConfirmQuery {
    pub confirm: Option<bool>,
    pub force: Option<bool>,
}

pub async fn image_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(image): Path<String>,
    Query(q): Query<ConfirmQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    let image = image.trim().trim_start_matches('/').to_string();
    if !valid_image_ref(&image) {
        return Err(ApiError::bad_request("invalid image reference"));
    }
    if q.confirm != Some(true) {
        return Err(ApiError::bad_request(
            "confirm=true is required to remove an image",
        ));
    }
    let force = q.force.unwrap_or(false);
    agent_call(
        &state,
        "containers.images.remove",
        json!({"image": image, "force": force}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "containers.images.remove",
        Some("local"),
        Some("image"),
        Some(&image),
        "success",
        None,
        Some(json!({"image": image, "force": force})),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Deserialize)]
pub struct ConfirmRequest {
    #[serde(default)]
    pub confirm: bool,
}

pub async fn images_prune(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ConfirmRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    if !req.confirm {
        return Err(ApiError::bad_request(
            "confirm=true is required to prune images",
        ));
    }
    let value = agent_call(&state, "containers.images.prune", json!({})).await?;
    audit(
        &state,
        Some(&auth),
        "containers.images.prune",
        Some("local"),
        Some("image"),
        None,
        "success",
        None,
        Some(json!({"result": value})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

// ---------- networks ----------

pub async fn networks_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    match agent_call(&state, "containers.networks.list", json!({})).await {
        Ok(v) => Ok(Json(v)),
        Err(e) if e.code == "dependency_missing" => {
            Ok(Json(json!({"items": [], "message": e.detail})))
        }
        Err(e) => Err(e),
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateNetworkRequest {
    pub name: String,
    #[serde(default)]
    pub driver: Option<String>,
}

pub async fn networks_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateNetworkRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    let name = req.name.trim().to_string();
    if !valid_resource_name(&name) {
        return Err(ApiError::bad_request("invalid network name"));
    }
    let value = agent_call(
        &state,
        "containers.networks.create",
        json!({"name": name, "driver": req.driver}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "containers.networks.create",
        Some("local"),
        Some("network"),
        Some(&name),
        "success",
        None,
        Some(json!({"driver": req.driver})),
        Some(&headers),
    )
    .await;
    Ok((StatusCode::CREATED, Json(value)).into_response())
}

pub async fn networks_remove(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Query(q): Query<ConfirmQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    if q.confirm != Some(true) {
        return Err(ApiError::bad_request(
            "confirm=true is required to remove a network",
        ));
    }
    if !valid_resource_name(&name) {
        return Err(ApiError::bad_request("invalid network name/id"));
    }
    agent_call(&state, "containers.networks.remove", json!({"name": name})).await?;
    audit(
        &state,
        Some(&auth),
        "containers.networks.remove",
        Some("local"),
        Some("network"),
        Some(&name),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------- volumes ----------

pub async fn volumes_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    match agent_call(&state, "containers.volumes.list", json!({})).await {
        Ok(v) => Ok(Json(v)),
        Err(e) if e.code == "dependency_missing" => {
            Ok(Json(json!({"items": [], "message": e.detail})))
        }
        Err(e) => Err(e),
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateVolumeRequest {
    pub name: String,
}

pub async fn volumes_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateVolumeRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    let name = req.name.trim().to_string();
    if !valid_resource_name(&name) {
        return Err(ApiError::bad_request("invalid volume name"));
    }
    let value = agent_call(&state, "containers.volumes.create", json!({"name": name})).await?;
    audit(
        &state,
        Some(&auth),
        "containers.volumes.create",
        Some("local"),
        Some("volume"),
        Some(&name),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok((StatusCode::CREATED, Json(value)).into_response())
}

pub async fn volumes_remove(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Query(q): Query<ConfirmQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    if q.confirm != Some(true) {
        return Err(ApiError::bad_request(
            "confirm=true is required to remove a volume",
        ));
    }
    if !valid_resource_name(&name) {
        return Err(ApiError::bad_request("invalid volume name"));
    }
    agent_call(&state, "containers.volumes.remove", json!({"name": name})).await?;
    audit(
        &state,
        Some(&auth),
        "containers.volumes.remove",
        Some("local"),
        Some("volume"),
        Some(&name),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------- daemon config / registry credentials ----------

pub async fn daemon_config_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:read")?;
    let value = agent_call(&state, "containers.daemon_config.get", json!({})).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct DaemonConfigRequest {
    #[serde(default)]
    pub confirm: bool,
    #[serde(default)]
    pub registry_mirrors: Option<Vec<String>>,
    #[serde(default)]
    pub log_max_size: Option<String>,
    #[serde(default)]
    pub log_max_file: Option<u64>,
    #[serde(default)]
    pub live_restore: Option<bool>,
}

pub async fn daemon_config_apply(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<DaemonConfigRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    if !req.confirm {
        return Err(ApiError::bad_request(
            "confirm=true is required because applying Docker config restarts the daemon",
        ));
    }
    let mut patch = serde_json::Map::new();
    if let Some(m) = &req.registry_mirrors {
        patch.insert("registry_mirrors".into(), json!(m));
    }
    if let Some(s) = &req.log_max_size {
        patch.insert("log_max_size".into(), json!(s));
    }
    if let Some(c) = req.log_max_file {
        patch.insert("log_max_file".into(), json!(c));
    }
    if let Some(b) = req.live_restore {
        patch.insert("live_restore".into(), json!(b));
    }
    if patch.is_empty() {
        return Err(ApiError::bad_request("no daemon config fields provided"));
    }
    let value = state
        .agent
        .with_timeout(Duration::from_secs(120))
        .call(
            "containers.daemon_config.apply",
            json!({"patch": Value::Object(patch)}),
        )
        .await
        .map_err(|e| map_agent_error(e, "local"))?;
    audit(
        &state,
        Some(&auth),
        "containers.daemon_config.apply",
        Some("local"),
        Some("docker"),
        Some("daemon.json"),
        "success",
        None,
        Some(json!({
            "registry_mirrors": req.registry_mirrors,
            "log_max_size": req.log_max_size,
            "log_max_file": req.log_max_file,
            "live_restore": req.live_restore
        })),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct RegistryLoginRequest {
    pub registry: String,
    pub username: String,
    pub password: String,
}

pub async fn registry_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<RegistryLoginRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    let value = state
        .agent
        .with_timeout(Duration::from_secs(60))
        .call(
            "containers.registry_login",
            json!({
                "registry": req.registry.trim(),
                "username": req.username.trim(),
                "password": req.password
            }),
        )
        .await
        .map_err(|e| map_agent_error(e, "local"))?;
    audit(
        &state,
        Some(&auth),
        "containers.registry_login",
        Some("local"),
        Some("registry"),
        Some(req.registry.trim()),
        "success",
        None,
        Some(json!({"registry": req.registry.trim(), "username": req.username.trim()})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct RegistryLogoutRequest {
    pub registry: String,
}

pub async fn registry_logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<RegistryLogoutRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "containers:manage")?;
    check_csrf(&auth, &headers)?;
    let value = agent_call(
        &state,
        "containers.registry_logout",
        json!({"registry": req.registry.trim()}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "containers.registry_logout",
        Some("local"),
        Some("registry"),
        Some(req.registry.trim()),
        "success",
        None,
        Some(json!({"registry": req.registry.trim()})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}
