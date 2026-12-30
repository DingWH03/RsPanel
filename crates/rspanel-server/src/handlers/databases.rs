//! Database instance/account API handlers.
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{DatabaseAccountRow, DatabaseInstanceRow, JobRow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

use crate::databases as dbops;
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

fn default_local() -> String {
    "local".into()
}

fn normalize_engine(engine: &str) -> Result<&'static str, ApiError> {
    match engine.trim().to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" => Ok("mysql"),
        "postgresql" | "postgres" => Ok("postgresql"),
        "redis" => Ok("redis"),
        _ => Err(ApiError::bad_request(
            "engine must be mysql/mariadb, postgresql or redis",
        )),
    }
}

fn default_port(engine: &str) -> u16 {
    match engine {
        "mysql" => 3306,
        "postgresql" => 5432,
        _ => 6379,
    }
}

fn default_admin_user(engine: &str) -> &'static str {
    dbops::default_admin_user(engine)
}

fn default_service(engine: &str) -> &'static str {
    match engine {
        "mysql" => "mariadb",
        "postgresql" => "postgresql",
        _ => "redis-server",
    }
}

fn valid_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn valid_password(pw: &str) -> bool {
    (8..=256).contains(&pw.len())
        && !pw
            .chars()
            .any(|c| c == '\n' || c == '\r' || c == '\0' || c.is_control())
}

fn valid_user_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 128
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | ':' | '-'))
}

fn validate_install_host(host: &str) -> Result<(), ApiError> {
    if matches!(host, "127.0.0.1" | "localhost" | "::1") {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "install listen_host must be loopback; existing remote instances can be adopted",
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantSpec {
    pub database: String,
    pub privileges: Vec<String>,
}

fn validate_grants(grants: &[GrantSpec]) -> Result<(), ApiError> {
    if grants.len() > 32 {
        return Err(ApiError::bad_request("too many grants"));
    }
    for g in grants {
        if !valid_identifier(&g.database) {
            return Err(ApiError::bad_request("invalid database name in grants"));
        }
        if g.privileges.is_empty() || g.privileges.len() > 32 {
            return Err(ApiError::bad_request("each grant requires 1-32 privileges"));
        }
        for p in &g.privileges {
            if p.is_empty()
                || p.len() > 64
                || !p
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
            {
                return Err(ApiError::bad_request(format!("invalid privilege: {p}")));
            }
        }
    }
    Ok(())
}

fn accepted_job(job: &JobRow) -> Response {
    let mut resp = (StatusCode::ACCEPTED, Json(job_row_to_dto(job))).into_response();
    if let Ok(v) = header::HeaderValue::from_str(&format!("/api/v1/jobs/{}", job.id)) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

async fn create_db_job(
    state: &AppState,
    auth: &AuthUser,
    kind: &str,
    row: &DatabaseInstanceRow,
    params: Value,
    message: String,
) -> Result<JobRow, ApiError> {
    let job_id = new_id();
    let ts = now_ms();
    let job = JobRow {
        id: job_id.clone(),
        host_id: row.host_id.clone(),
        kind: kind.into(),
        target_type: Some("database_instance".into()),
        target_id: Some(row.id.clone()),
        status: "queued".into(),
        progress: Some(0),
        message: Some(message),
        result_json: None,
        error_json: None,
        created_by: Some(auth.user_id.clone()),
        created_at: ts,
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
        ts,
        payload: json!({
            "job_id": job_id,
            "host_id": row.host_id,
            "kind": kind,
            "target_id": row.id,
            "status": "queued",
            "actor": auth.username
        }),
    });
    Ok(job)
}

async fn load_instance(state: &AppState, id: &str) -> Result<DatabaseInstanceRow, ApiError> {
    state
        .store
        .get_database_instance(id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("database instance not found"))
}

fn map_db_agent_error(err: rspanel_agent_client::AgentClientError, host_id: &str) -> ApiError {
    let mapped = map_agent_error(err, host_id);
    if mapped.code == "connection_failed" || mapped.code == "invalid_argument" {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "connection_failed",
            mapped.detail,
        )
    } else {
        mapped
    }
}

async fn agent_db(state: &AppState, method: &str, params: Value) -> Result<Value, ApiError> {
    state
        .agent
        .with_timeout(Duration::from_secs(60))
        .call(method, params)
        .await
        .map_err(|e| map_agent_error(e, "local"))
}

// ---------- list / global test ----------

#[derive(Debug, Deserialize, Default)]
pub struct HostFilterQuery {
    pub host_id: Option<String>,
}

pub async fn databases_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HostFilterQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    let host = q.host_id.as_deref().filter(|s| !s.is_empty());
    if let Some(h) = host {
        ensure_local(h)?;
    }
    let caps = match agent_call(&state, "databases.capabilities", json!({})).await {
        Ok(v) => v.get("engines").cloned().unwrap_or_else(|| json!([])),
        Err(_) => json!([]),
    };
    let rows = state
        .store
        .list_database_instances(host)
        .await
        .map_err(db_err)?;
    let items: Vec<Value> = rows.iter().map(dbops::instance_dto).collect();
    Ok(Json(json!({ "engines": caps, "items": items })))
}

pub async fn databases_test_connection(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    check_csrf(&auth, &headers)?;
    let host = req
        .get("host")
        .and_then(Value::as_str)
        .unwrap_or("127.0.0.1");
    let port = req.get("port").and_then(Value::as_u64).unwrap_or(3306);
    let value = agent_call(
        &state,
        "databases.test_connection",
        json!({"host": host, "port": port}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "databases.test_connection",
        Some("local"),
        Some("database"),
        Some(&format!("{host}:{port}")),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

// ---------- install / adopt ----------

#[derive(Debug, Deserialize)]
pub struct InstallDatabaseRequest {
    #[serde(default = "default_local")]
    pub host_id: String,
    pub engine: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub listen_host: Option<String>,
    #[serde(default)]
    pub admin_user: Option<String>,
    #[serde(default)]
    pub admin_password: Option<String>,
}

pub async fn databases_install(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<InstallDatabaseRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    let engine = normalize_engine(&req.engine)?;
    let port = req.port.unwrap_or_else(|| default_port(engine));
    if port == 0 {
        return Err(ApiError::bad_request("port must be 1..65535"));
    }
    let listen_host = req
        .listen_host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1")
        .to_string();
    validate_install_host(&listen_host)?;
    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{engine}-{port}"));
    if name.len() > 128
        || name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(ApiError::bad_request("invalid instance name"));
    }
    let admin_user = req
        .admin_user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_admin_user(engine))
        .to_string();
    if engine != "redis" && !valid_identifier(&admin_user) {
        return Err(ApiError::bad_request("invalid admin_user"));
    }
    if engine == "redis" && (admin_user.len() > 128 || admin_user.contains(char::is_whitespace)) {
        return Err(ApiError::bad_request("invalid admin_user"));
    }
    let admin_password = match req.admin_password {
        Some(p) if !p.is_empty() => {
            if !valid_password(&p) {
                return Err(ApiError::bad_request(
                    "admin_password must be 8-256 printable single-line characters",
                ));
            }
            p
        }
        _ => dbops::generate_password(),
    };
    let existing = state
        .store
        .list_database_instances(Some(&req.host_id))
        .await
        .map_err(db_err)?;
    if existing.iter().any(|i| i.port == port) {
        return Err(ApiError::conflict(
            "already_exists",
            "a database instance for this port already exists",
        ));
    }
    if existing.iter().any(|i| i.name == name) {
        return Err(ApiError::conflict(
            "already_exists",
            "a database instance with this name already exists",
        ));
    }
    let id = new_id();
    let secret_id = dbops::store_secret(
        &state,
        &format!("database:{id}:admin"),
        "database_admin",
        &dbops::admin_aad(&id),
        &admin_password,
        Some(&auth.user_id),
    )
    .await?;
    let now = now_ms();
    let row = DatabaseInstanceRow {
        id: id.clone(),
        host_id: req.host_id.clone(),
        engine: engine.to_string(),
        version: None,
        name: name.clone(),
        listen_host,
        port,
        service_name: None,
        managed: "panel".into(),
        status: "installing".into(),
        admin_user: Some(admin_user),
        admin_secret_id: Some(secret_id),
        config: None,
        observed: None,
        last_checked_at: None,
        last_error: None,
        created_at: now,
        updated_at: now,
        row_version: 1,
    };
    if let Err(e) = state.store.insert_database_instance(&row).await {
        let _ = state
            .store
            .delete_secret(row.admin_secret_id.as_deref().unwrap_or(""))
            .await;
        return Err(db_err(e));
    }
    let job = create_db_job(
        &state,
        &auth,
        "databases.install",
        &row,
        json!({"instance_id": id}),
        format!("install {} database on port {}", engine, port),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "databases.install",
        Some(&req.host_id),
        Some("database_instance"),
        Some(&id),
        "success",
        None,
        Some(json!({
            "engine": engine,
            "name": name,
            "port": port,
            "admin_user": row.admin_user,
            "job_id": job.id
        })),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}

#[derive(Debug, Deserialize)]
pub struct AdoptDatabaseRequest {
    #[serde(default = "default_local")]
    pub host_id: String,
    pub engine: String,
    pub name: Option<String>,
    #[serde(default)]
    pub listen_host: Option<String>,
    pub port: u16,
    #[serde(default)]
    pub admin_user: Option<String>,
    pub admin_password: String,
    #[serde(default)]
    pub service_name: Option<String>,
}

pub async fn databases_adopt(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<AdoptDatabaseRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    let engine = normalize_engine(&req.engine)?;
    if req.port == 0 {
        return Err(ApiError::bad_request("port must be 1..65535"));
    }
    let host = req
        .listen_host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1")
        .to_string();
    if host.len() > 255
        || host.contains(char::is_whitespace)
        || host.chars().any(|c| c.is_control())
    {
        return Err(ApiError::bad_request("invalid listen_host"));
    }
    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{engine}-{}-{}", host, req.port));
    if name.len() > 128
        || name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(ApiError::bad_request("invalid instance name"));
    }
    if !valid_password(&req.admin_password) {
        return Err(ApiError::bad_request(
            "admin_password must be 8-256 printable single-line characters",
        ));
    }
    let admin_user = req
        .admin_user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_admin_user(engine))
        .to_string();
    if engine != "redis" && !valid_identifier(&admin_user) {
        return Err(ApiError::bad_request("invalid admin_user"));
    }
    let existing = state
        .store
        .list_database_instances(Some(&req.host_id))
        .await
        .map_err(db_err)?;
    if existing.iter().any(|i| i.port == req.port) {
        return Err(ApiError::conflict(
            "already_exists",
            "a database instance for this port already exists",
        ));
    }
    if existing.iter().any(|i| i.name == name) {
        return Err(ApiError::conflict(
            "already_exists",
            "a database instance with this name already exists",
        ));
    }
    let auth_result = state
        .agent
        .with_timeout(Duration::from_secs(30))
        .call(
            "databases.test_auth",
            json!({
                "engine": engine,
                "host": host,
                "port": req.port,
                "username": admin_user,
                "password": req.admin_password
            }),
        )
        .await
        .map_err(|e| map_db_agent_error(e, &req.host_id))?;
    let id = new_id();
    let secret_id = dbops::store_secret(
        &state,
        &format!("database:{id}:admin"),
        "database_admin",
        &dbops::admin_aad(&id),
        &req.admin_password,
        Some(&auth.user_id),
    )
    .await?;
    let now = now_ms();
    let service_name = req
        .service_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| match engine {
            "mysql" => Some("mariadb".into()),
            "postgresql" => Some("postgresql".into()),
            _ => Some("redis-server".into()),
        });
    let row = DatabaseInstanceRow {
        id: id.clone(),
        host_id: req.host_id.clone(),
        engine: engine.to_string(),
        version: auth_result
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_string),
        name: name.clone(),
        listen_host: host,
        port: req.port,
        service_name,
        managed: "existing".into(),
        status: "running".into(),
        admin_user: Some(admin_user),
        admin_secret_id: Some(secret_id),
        config: None,
        observed: Some(auth_result),
        last_checked_at: Some(now),
        last_error: None,
        created_at: now,
        updated_at: now,
        row_version: 1,
    };
    if let Err(e) = state.store.insert_database_instance(&row).await {
        if let Some(sid) = row.admin_secret_id.as_deref() {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(db_err(e));
    }
    audit(
        &state,
        Some(&auth),
        "databases.adopt",
        Some(&req.host_id),
        Some("database_instance"),
        Some(&id),
        "success",
        None,
        Some(json!({
            "engine": engine,
            "name": name,
            "port": req.port,
            "listen_host": row.listen_host,
            "admin_user": row.admin_user
        })),
        Some(&headers),
    )
    .await;
    Ok((StatusCode::CREATED, Json(dbops::instance_dto(&row))).into_response())
}

// ---------- instance detail / actions / delete ----------

pub async fn database_instance_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    let row = load_instance(&state, &id).await?;
    let accounts = state
        .store
        .list_database_accounts(&id)
        .await
        .map_err(db_err)?;
    let mut dto = dbops::instance_dto(&row);
    if let Some(obj) = dto.as_object_mut() {
        obj.insert(
            "accounts".into(),
            Value::Array(accounts.iter().map(dbops::account_dto).collect()),
        );
    }
    Ok(Json(dto))
}

#[derive(Debug, Deserialize)]
pub struct InstanceActionRequest {
    pub action: String,
}

pub async fn database_instance_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<InstanceActionRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    let action = req.action.trim();
    if !matches!(action, "start" | "stop" | "restart") {
        return Err(ApiError::bad_request(
            "action must be start, stop or restart",
        ));
    }
    let mut row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let service = row
        .service_name
        .clone()
        .unwrap_or_else(|| default_service(&row.engine).to_string());
    let result = state
        .agent
        .with_timeout(Duration::from_secs(60))
        .call(
            "databases.instance_action",
            json!({"service_name": service, "action": action}),
        )
        .await;
    match result {
        Ok(v) => {
            let active = v.get("active").and_then(Value::as_bool).unwrap_or(false);
            let svc_state = v
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            row.status = if active {
                "running".into()
            } else if svc_state == "inactive" || action == "stop" {
                "stopped".into()
            } else {
                "error".into()
            };
            row.last_error = if row.status == "error" {
                Some(format!("service state: {svc_state}"))
            } else {
                None
            };
            row.last_checked_at = Some(now_ms());
            row.updated_at = now_ms();
            let mut observed = row.observed.clone().unwrap_or_else(|| json!({}));
            if let Some(obj) = observed.as_object_mut() {
                obj.insert("service_state".into(), json!(svc_state));
            }
            row.observed = Some(observed);
            state
                .store
                .update_database_instance(&row)
                .await
                .map_err(db_err)?;
            state.events.publish(EventEnvelope {
                topic: "resources".into(),
                event_type: "database.status".into(),
                ts: now_ms(),
                payload: json!({
                    "host_id": row.host_id,
                    "instance_id": row.id,
                    "status": row.status
                }),
            });
            audit(
                &state,
                Some(&auth),
                "databases.action",
                Some(&row.host_id),
                Some("database_instance"),
                Some(&row.id),
                "success",
                None,
                Some(json!({"action": action, "status": row.status})),
                Some(&headers),
            )
            .await;
            Ok(Json(dbops::instance_dto(&row)))
        }
        Err(err) => {
            let e = map_agent_error(err, &row.host_id);
            row.last_error = Some(e.detail.chars().take(500).collect());
            row.updated_at = now_ms();
            let _ = state.store.update_database_instance(&row).await;
            Err(e)
        }
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct ForgetQuery {
    pub forget: Option<bool>,
}

pub async fn database_instance_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ForgetQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    if q.forget != Some(true) {
        return Err(ApiError::bad_request(
            "only forgetting the panel registration is supported; pass forget=true (data is not deleted)",
        ));
    }
    let row = load_instance(&state, &id).await?;
    dbops::cleanup_instance_secrets(&state, &id).await;
    state
        .store
        .delete_database_instance(&id)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "databases.forget",
        Some(&row.host_id),
        Some("database_instance"),
        Some(&id),
        "success",
        None,
        Some(json!({"name": row.name, "engine": row.engine, "port": row.port})),
        Some(&headers),
    )
    .await;
    state.events.publish(EventEnvelope {
        topic: "resources".into(),
        event_type: "database.status".into(),
        ts: now_ms(),
        payload: json!({
            "host_id": row.host_id,
            "instance_id": id,
            "status": "removed"
        }),
    });
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------- databases ----------

pub async fn database_databases_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    let value = agent_db(
        &state,
        "databases.list_databases",
        json!({
            "engine": row.engine,
            "host": row.listen_host,
            "port": row.port,
            "admin_user": admin_user,
            "admin_password": admin_password
        }),
    )
    .await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct CreateDatabaseRequest {
    pub name: String,
    #[serde(default)]
    pub charset: Option<String>,
    #[serde(default)]
    pub collation: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
}

pub async fn database_database_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<CreateDatabaseRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    let name = req.name.trim().to_string();
    if !valid_identifier(&name) {
        return Err(ApiError::bad_request(
            "database name must be 1-64 chars of letters, digits and underscore",
        ));
    }
    for (label, val) in [
        ("charset", req.charset.as_deref()),
        ("collation", req.collation.as_deref()),
        ("owner", req.owner.as_deref()),
    ] {
        if let Some(v) = val.filter(|s| !s.trim().is_empty())
            && !valid_identifier(v.trim())
        {
            return Err(ApiError::bad_request(format!("invalid {label}")));
        }
    }
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let accounts = state
        .store
        .list_database_accounts(&id)
        .await
        .map_err(db_err)?;
    if accounts
        .iter()
        .any(|a| a.kind == "database" && a.database_name.as_deref() == Some(name.as_str()))
    {
        return Err(ApiError::conflict(
            "already_exists",
            "database is already registered",
        ));
    }
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    let result = agent_db(
        &state,
        "databases.create_database",
        json!({
            "engine": row.engine,
            "host": row.listen_host,
            "port": row.port,
            "admin_user": admin_user,
            "admin_password": admin_password,
            "name": name,
            "charset": req.charset.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            "collation": req.collation.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            "owner": req.owner.as_deref().map(str::trim).filter(|s| !s.is_empty())
        }),
    )
    .await?;
    let account = DatabaseAccountRow {
        id: new_id(),
        instance_id: id.clone(),
        username: name.clone(),
        kind: "database".into(),
        database_name: Some(name.clone()),
        privileges: None,
        secret_id: None,
        created_at: now_ms(),
    };
    state
        .store
        .insert_database_account(&account)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "databases.create_database",
        Some(&row.host_id),
        Some("database"),
        Some(&format!("{}:{name}", row.id)),
        "success",
        None,
        Some(json!({"instance_id": row.id, "name": name, "charset": req.charset, "collation": req.collation, "owner": req.owner})),
        Some(&headers),
    )
    .await;
    Ok((StatusCode::CREATED, Json(result)).into_response())
}

#[derive(Debug, Deserialize, Default)]
pub struct DeleteDatabaseQuery {
    pub confirm_name: Option<String>,
}

pub async fn database_database_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
    Query(q): Query<DeleteDatabaseQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    if q.confirm_name.as_deref() != Some(name.as_str()) {
        return Err(ApiError::bad_request(
            "confirm_name must match the database name",
        ));
    }
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    agent_db(
        &state,
        "databases.drop_database",
        json!({
            "engine": row.engine,
            "host": row.listen_host,
            "port": row.port,
            "admin_user": admin_user,
            "admin_password": admin_password,
            "name": name
        }),
    )
    .await?;
    let accounts = state
        .store
        .list_database_accounts(&id)
        .await
        .map_err(db_err)?;
    for a in accounts {
        if a.kind == "database" && a.database_name.as_deref() == Some(name.as_str()) {
            let _ = state.store.delete_database_account(&a.id).await;
            if let Some(sid) = a.secret_id {
                let _ = state.store.delete_secret(&sid).await;
            }
        }
    }
    audit(
        &state,
        Some(&auth),
        "databases.delete_database",
        Some(&row.host_id),
        Some("database"),
        Some(&format!("{}:{name}", row.id)),
        "success",
        None,
        Some(json!({"instance_id": row.id, "name": name})),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------- users ----------

fn account_user_host(a: &DatabaseAccountRow) -> String {
    a.privileges
        .as_ref()
        .and_then(|v| v.get("host"))
        .and_then(Value::as_str)
        .unwrap_or("localhost")
        .to_string()
}

fn account_grants(a: &DatabaseAccountRow) -> Vec<Value> {
    a.privileges
        .as_ref()
        .and_then(|v| v.get("grants"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub async fn database_users_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    let mut value = agent_db(
        &state,
        "databases.list_users",
        json!({
            "engine": row.engine,
            "host": row.listen_host,
            "port": row.port,
            "admin_user": admin_user,
            "admin_password": admin_password
        }),
    )
    .await?;
    let accounts = state
        .store
        .list_database_accounts(&id)
        .await
        .map_err(db_err)?;
    let user_accounts: Vec<&DatabaseAccountRow> =
        accounts.iter().filter(|a| a.kind == "user").collect();
    if let Some(items) = value.get_mut("items").and_then(Value::as_array_mut) {
        for item in items {
            let uname = item.get("username").and_then(Value::as_str).unwrap_or("");
            let host = item
                .get("host")
                .and_then(Value::as_str)
                .unwrap_or("localhost");
            if let Some(acc) = user_accounts.iter().find(|a| {
                a.username == uname && (row.engine == "postgresql" || account_user_host(a) == host)
            }) && let Some(obj) = item.as_object_mut()
            {
                obj.insert("managed_id".into(), json!(acc.id));
                obj.insert("has_password".into(), json!(acc.secret_id.is_some()));
                obj.insert("host".into(), json!(account_user_host(acc)));
                obj.insert("grants".into(), json!(account_grants(acc)));
            }
        }
    }
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub user_host: Option<String>,
    #[serde(default)]
    pub grants: Option<Vec<GrantSpec>>,
}

pub async fn database_user_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<CreateUserRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    let username = req.username.trim().to_string();
    if !valid_identifier(&username) {
        return Err(ApiError::bad_request(
            "username must be 1-64 chars of letters, digits and underscore",
        ));
    }
    if !valid_password(&req.password) {
        return Err(ApiError::bad_request(
            "password must be 8-256 printable single-line characters",
        ));
    }
    let user_host = req
        .user_host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("localhost")
        .to_string();
    if !valid_user_host(&user_host) {
        return Err(ApiError::bad_request("invalid user_host"));
    }
    let grants = req.grants.unwrap_or_default();
    validate_grants(&grants)?;
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    let result = agent_db(
        &state,
        "databases.create_user",
        json!({
            "engine": row.engine,
            "host": row.listen_host,
            "port": row.port,
            "admin_user": admin_user,
            "admin_password": admin_password,
            "username": username,
            "password": req.password,
            "user_host": user_host,
            "grants": grants
        }),
    )
    .await?;
    let account_id = new_id();
    let secret_id = dbops::store_secret(
        &state,
        &format!("database_account:{id}:{username}"),
        "database_account",
        &dbops::account_aad(&id, &account_id),
        &req.password,
        Some(&auth.user_id),
    )
    .await?;
    let account = DatabaseAccountRow {
        id: account_id.clone(),
        instance_id: id.clone(),
        username: username.clone(),
        kind: "user".into(),
        database_name: grants.first().map(|g| g.database.clone()),
        privileges: Some(json!({"host": user_host, "grants": grants})),
        secret_id: Some(secret_id),
        created_at: now_ms(),
    };
    if let Err(e) = state.store.insert_database_account(&account).await {
        if let Some(sid) = account.secret_id.as_deref() {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(db_err(e));
    }
    audit(
        &state,
        Some(&auth),
        "databases.create_user",
        Some(&row.host_id),
        Some("database_user"),
        Some(&format!("{id}:{username}@{user_host}")),
        "success",
        None,
        Some(json!({
            "instance_id": id,
            "username": username,
            "host": user_host,
            "grant_databases": grants.iter().map(|g| g.database.clone()).collect::<Vec<_>>()
        })),
        Some(&headers),
    )
    .await;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "account_id": account_id,
            "username": username,
            "host": user_host,
            "grants": grants,
            "result": result
        })),
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
pub struct UpdateUserRequest {
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub user_host: Option<String>,
    #[serde(default)]
    pub grants: Option<Vec<GrantSpec>>,
    #[serde(default)]
    pub revoke: Option<Vec<GrantSpec>>,
}

pub async fn database_user_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, username)): Path<(String, String)>,
    Json(req): Json<UpdateUserRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    let user_host = req
        .user_host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("localhost")
        .to_string();
    if !valid_user_host(&user_host) {
        return Err(ApiError::bad_request("invalid user_host"));
    }
    if req.password.is_none() && req.grants.is_none() && req.revoke.is_none() {
        return Err(ApiError::bad_request("provide password, grants or revoke"));
    }
    if let Some(p) = &req.password
        && !valid_password(p)
    {
        return Err(ApiError::bad_request(
            "password must be 8-256 printable single-line characters",
        ));
    }
    if let Some(g) = &req.grants {
        validate_grants(g)?;
    }
    if let Some(g) = &req.revoke {
        validate_grants(g)?;
    }
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    let accounts = state
        .store
        .list_database_accounts(&id)
        .await
        .map_err(db_err)?;
    let mut account = accounts
        .iter()
        .find(|a| {
            a.kind == "user"
                && a.username == username
                && (row.engine == "postgresql" || account_user_host(a) == user_host)
        })
        .cloned();
    let mut changed_password = false;
    let mut changed_grants = false;
    if let Some(p) = &req.password {
        agent_db(
            &state,
            "databases.change_password",
            json!({
                "engine": row.engine,
                "host": row.listen_host,
                "port": row.port,
                "admin_user": admin_user,
                "admin_password": admin_password,
                "username": username,
                "user_host": user_host,
                "new_password": p
            }),
        )
        .await?;
        changed_password = true;
    }
    if let Some(grants) = &req.grants {
        for g in grants {
            agent_db(
                &state,
                "databases.grant",
                json!({
                    "engine": row.engine,
                    "host": row.listen_host,
                    "port": row.port,
                    "admin_user": admin_user,
                    "admin_password": admin_password,
                    "username": username,
                    "user_host": user_host,
                    "database": g.database,
                    "privileges": g.privileges,
                    "revoke": false
                }),
            )
            .await?;
        }
        changed_grants = true;
        audit(
            &state,
            Some(&auth),
            "databases.grant",
            Some(&row.host_id),
            Some("database_user"),
            Some(&format!("{id}:{username}@{user_host}")),
            "success",
            None,
            Some(json!({"instance_id": id, "username": username, "host": user_host, "grants": grants, "revoke": false})),
            Some(&headers),
        )
        .await;
    }
    if let Some(revokes) = &req.revoke {
        for g in revokes {
            agent_db(
                &state,
                "databases.grant",
                json!({
                    "engine": row.engine,
                    "host": row.listen_host,
                    "port": row.port,
                    "admin_user": admin_user,
                    "admin_password": admin_password,
                    "username": username,
                    "user_host": user_host,
                    "database": g.database,
                    "privileges": g.privileges,
                    "revoke": true
                }),
            )
            .await?;
        }
        changed_grants = true;
        audit(
            &state,
            Some(&auth),
            "databases.grant",
            Some(&row.host_id),
            Some("database_user"),
            Some(&format!("{id}:{username}@{user_host}")),
            "success",
            None,
            Some(json!({"instance_id": id, "username": username, "host": user_host, "grants": revokes, "revoke": true})),
            Some(&headers),
        )
        .await;
    }
    if changed_password {
        audit(
            &state,
            Some(&auth),
            "databases.change_password",
            Some(&row.host_id),
            Some("database_user"),
            Some(&format!("{id}:{username}@{user_host}")),
            "success",
            None,
            Some(json!({"instance_id": id, "username": username, "host": user_host})),
            Some(&headers),
        )
        .await;
    }
    if changed_password || changed_grants {
        if account.is_none() {
            account = Some(DatabaseAccountRow {
                id: new_id(),
                instance_id: id.clone(),
                username: username.clone(),
                kind: "user".into(),
                database_name: None,
                privileges: Some(json!({"host": user_host, "grants": []})),
                secret_id: None,
                created_at: now_ms(),
            });
        }
        let acc = account.as_mut().unwrap();
        let mut stored_grants: Vec<GrantSpec> = acc
            .privileges
            .as_ref()
            .and_then(|v| v.get("grants"))
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        if let Some(new_grants) = &req.grants {
            for g in new_grants {
                stored_grants.retain(|x| x.database != g.database);
                stored_grants.push(g.clone());
            }
        }
        if let Some(revokes) = &req.revoke {
            for g in revokes {
                stored_grants.retain(|x| x.database != g.database);
            }
        }
        acc.database_name = stored_grants.first().map(|g| g.database.clone());
        acc.privileges = Some(json!({"host": user_host, "grants": stored_grants}));
        if changed_password {
            let new_secret = dbops::store_secret(
                &state,
                &format!("database_account:{id}:{username}"),
                "database_account",
                &dbops::account_aad(&id, &acc.id),
                req.password.as_deref().unwrap_or(""),
                Some(&auth.user_id),
            )
            .await?;
            if let Some(old) = acc.secret_id.replace(new_secret) {
                let _ = state.store.delete_secret(&old).await;
            }
        }
        let exists = accounts.iter().any(|a| a.id == acc.id);
        if exists {
            state
                .store
                .update_database_account(acc)
                .await
                .map_err(db_err)?;
        } else {
            state
                .store
                .insert_database_account(acc)
                .await
                .map_err(db_err)?;
        }
    }
    Ok(Json(json!({
        "username": username,
        "host": user_host,
        "password_changed": changed_password,
        "grants_changed": changed_grants
    })))
}

#[derive(Debug, Deserialize, Default)]
pub struct DeleteUserQuery {
    pub host: Option<String>,
    pub confirm: Option<bool>,
}

pub async fn database_user_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((id, username)): Path<(String, String)>,
    Query(q): Query<DeleteUserQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:manage")?;
    check_csrf(&auth, &headers)?;
    if q.confirm != Some(true) {
        return Err(ApiError::bad_request(
            "confirm=true is required to delete a database user",
        ));
    }
    let user_host = q
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("localhost")
        .to_string();
    if !valid_user_host(&user_host) {
        return Err(ApiError::bad_request("invalid host"));
    }
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    agent_db(
        &state,
        "databases.drop_user",
        json!({
            "engine": row.engine,
            "host": row.listen_host,
            "port": row.port,
            "admin_user": admin_user,
            "admin_password": admin_password,
            "username": username,
            "user_host": user_host
        }),
    )
    .await?;
    let accounts = state
        .store
        .list_database_accounts(&id)
        .await
        .map_err(db_err)?;
    for a in accounts {
        if a.kind == "user"
            && a.username == username
            && (row.engine == "postgresql" || account_user_host(&a) == user_host)
        {
            let _ = state.store.delete_database_account(&a.id).await;
            if let Some(sid) = a.secret_id {
                let _ = state.store.delete_secret(&sid).await;
            }
        }
    }
    audit(
        &state,
        Some(&auth),
        "databases.delete_user",
        Some(&row.host_id),
        Some("database_user"),
        Some(&format!("{id}:{username}@{user_host}")),
        "success",
        None,
        Some(json!({"instance_id": id, "username": username, "host": user_host})),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------- reveal / per-instance test ----------

#[derive(Debug, Deserialize, Default)]
pub struct RevealRequest {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default, rename = "user_host")]
    pub user_host: Option<String>,
}

pub async fn database_reveal_credential(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<RevealRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    require_perm(&auth, "secrets:reveal")?;
    check_csrf(&auth, &headers)?;
    let row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let kind = req.kind.as_deref().unwrap_or("admin");
    let (username, password, account_db) = if kind == "user" {
        let username = req
            .username
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("username is required for user credentials"))?;
        let host = req
            .user_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("localhost");
        let accounts = state
            .store
            .list_database_accounts(&id)
            .await
            .map_err(db_err)?;
        let acc = accounts
            .iter()
            .find(|a| {
                a.kind == "user"
                    && a.username == username
                    && (row.engine == "postgresql" || account_user_host(a) == host)
            })
            .ok_or_else(|| ApiError::not_found("managed user credential not found"))?;
        let sid = acc
            .secret_id
            .as_deref()
            .ok_or_else(|| ApiError::not_found("user credential is not stored"))?;
        let pw = dbops::decrypt_secret(&state, sid, &dbops::account_aad(&id, &acc.id)).await?;
        (username.to_string(), pw, acc.database_name.clone())
    } else {
        let (u, p) = dbops::admin_credentials(&state, &row).await?;
        (u, p, None)
    };
    audit(
        &state,
        Some(&auth),
        "databases.reveal_credential",
        Some(&row.host_id),
        Some("database_instance"),
        Some(&id),
        "success",
        None,
        Some(
            json!({"kind": kind, "username": username, "host": row.listen_host, "port": row.port}),
        ),
        Some(&headers),
    )
    .await;
    let mut body = json!({
        "engine": row.engine,
        "host": row.listen_host,
        "port": row.port,
        "username": username,
        "password": password,
        "kind": kind,
        "instance_id": row.id
    });
    if let Some(db) = account_db {
        body["database"] = json!(db);
    }
    let mut resp = Json(body).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    Ok(resp)
}

pub async fn database_instance_test_connection(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    let mut row = load_instance(&state, &id).await?;
    ensure_local(&row.host_id)?;
    let (admin_user, admin_password) = dbops::admin_credentials(&state, &row).await?;
    let result = state
        .agent
        .with_timeout(Duration::from_secs(30))
        .call(
            "databases.test_auth",
            json!({
                "engine": row.engine,
                "host": row.listen_host,
                "port": row.port,
                "username": admin_user,
                "password": admin_password
            }),
        )
        .await
        .map_err(|e| map_db_agent_error(e, &row.host_id))?;
    row.last_checked_at = Some(now_ms());
    row.updated_at = now_ms();
    state
        .store
        .update_database_instance(&row)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "databases.test_connection",
        Some(&row.host_id),
        Some("database_instance"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"engine": row.engine, "host": row.listen_host, "port": row.port})),
        Some(&headers),
    )
    .await;
    Ok(Json(result))
}
