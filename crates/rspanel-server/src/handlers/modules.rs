use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_plugin as plugin;
use rspanel_proto::*;
use rspanel_storage::{AlertChannelRow, AlertEventRow, AlertRuleRow, AuditRow, JobRow, SiteRow};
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

fn site_row_to_dto(s: SiteRow) -> SiteDto {
    SiteDto {
        id: s.id,
        host_id: s.host_id,
        name: s.name,
        kind: s.kind,
        domains: s.domains,
        listen_port: s.listen_port,
        root_path: s.root_path,
        upstream: s.upstream,
        ssl_enabled: s.ssl_enabled,
        status: s.status,
        last_error: s.last_error,
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct HostFilter {
    pub host_id: Option<String>,
}

pub async fn sites_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HostFilter>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:read")?;
    let sites = state
        .store
        .list_sites(q.host_id.as_deref())
        .await
        .map_err(db_err)?;
    let items: Vec<SiteDto> = sites.into_iter().map(site_row_to_dto).collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn sites_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateSiteRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    let name = req.name.trim().to_string();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::bad_request("invalid site name"));
    }
    if state
        .store
        .list_sites(Some(&req.host_id))
        .await
        .map_err(db_err)?
        .iter()
        .any(|s| s.name == name)
    {
        return Err(ApiError::conflict(
            "already_exists",
            "site name already exists",
        ));
    }
    let spec = json!({
        "name": name, "kind": req.kind, "domains": req.domains, "listen_port": req.listen_port,
        "root_path": req.root_path, "upstream": req.upstream, "ssl_enabled": req.ssl_enabled
    });
    let apply = agent_call(&state, "sites.apply", json!({"site": spec})).await;
    let value = match apply {
        Ok(v) => v,
        Err(e) => {
            audit(
                &state,
                Some(&auth),
                "sites.apply",
                Some(&req.host_id),
                Some("site"),
                Some(&name),
                "failure",
                Some(&e.code),
                Some(json!({"detail": e.detail})),
                Some(&headers),
            )
            .await;
            return Err(e);
        }
    };
    let now = now_ms();
    let row = SiteRow {
        id: new_id(),
        host_id: req.host_id.clone(),
        name: name.clone(),
        kind: req.kind.clone(),
        domains: req.domains.clone(),
        listen_port: req.listen_port,
        root_path: req.root_path.clone(),
        upstream: req.upstream.clone(),
        ssl_enabled: req.ssl_enabled,
        status: "synced".into(),
        last_error: None,
        created_at: now,
        updated_at: now,
    };
    state.store.insert_site(&row).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "sites.apply",
        Some(&req.host_id),
        Some("site"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": name, "result": value})),
        Some(&headers),
    )
    .await;
    Ok(created(site_row_to_dto(row)))
}

pub async fn sites_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    let site = state
        .store
        .list_sites(None)
        .await
        .map_err(db_err)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::not_found("site not found"))?;
    let _ = agent_call(&state, "sites.remove", json!({"name": site.name})).await?;
    state.store.delete_site(&id).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "sites.remove",
        Some(&site.host_id),
        Some("site"),
        Some(&id),
        "success",
        None,
        Some(json!({"name": site.name})),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn databases_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "databases:read")?;
    let value = agent_call(&state, "databases.capabilities", json!({})).await?;
    Ok(Json(
        json!({ "engines": value.get("engines").cloned().unwrap_or_else(|| json!([])), "items": [] }),
    ))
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
        _ => return Err(ApiError::bad_request("component must be nginx or docker")),
    };
    require_perm(&auth, required_perm)?;
    check_csrf(&auth, &headers)?;
    let job_id = new_id();
    let op_id = new_id();
    let fencing = uuid::Uuid::now_v7().to_string();
    let now = now_ms();
    let row = JobRow {
        id: job_id.clone(),
        host_id: host_id.clone(),
        kind: "components.install".into(),
        target_type: Some("component".into()),
        target_id: Some(component.clone()),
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
        &state,
        Some(&auth),
        "components.install",
        Some(&host_id),
        Some("component"),
        Some(&component),
        "success",
        None,
        Some(json!({"component": component, "job_id": job_id})),
        Some(&headers),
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

pub async fn app_stacks_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    Ok(Json(json!({ "items": [] })))
}

pub async fn app_store_catalog(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    let items = vec![
        json!({"id": "nginx", "name": "Nginx", "version": "1.27", "description": "High performance web server and reverse proxy (built-in template preview)", "category": "Web"}),
        json!({"id": "redis", "name": "Redis", "version": "7.4", "description": "In-memory data store (built-in template preview)", "category": "Database"}),
        json!({"id": "postgresql", "name": "PostgreSQL", "version": "17", "description": "Relational database (built-in template preview)", "category": "Database"}),
    ];
    Ok(Json(json!({"items": items})))
}

pub async fn audit_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "audit:read")?;
    let rows = state
        .store
        .list_audit_filtered(
            q.limit.unwrap_or(100).min(500) as i64,
            q.host_id.as_deref().filter(|s| !s.is_empty()),
            q.action.as_deref().filter(|s| !s.is_empty()),
            q.actor.as_deref().filter(|s| !s.is_empty()),
            q.result.as_deref().filter(|s| !s.is_empty()),
            q.from_ms,
            q.to_ms,
        )
        .await
        .map_err(db_err)?;
    let items: Vec<AuditLogDto> = rows.into_iter().map(audit_row_to_dto).collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize, Default)]
pub struct AuditQuery {
    pub limit: Option<u32>,
    pub host_id: Option<String>,
    pub action: Option<String>,
    pub actor: Option<String>,
    pub result: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct AuditExportRequest {
    pub format: Option<String>,
    pub host_id: Option<String>,
    pub action: Option<String>,
    pub actor: Option<String>,
    pub result: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub limit: Option<u32>,
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

pub async fn audit_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<AuditExportRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "audit:read")?;
    check_csrf(&auth, &headers)?;
    let format = req.format.as_deref().unwrap_or("csv");
    if !matches!(format, "csv" | "ndjson") {
        return Err(ApiError::bad_request("format must be csv or ndjson"));
    }
    let limit = req.limit.unwrap_or(10_000).clamp(1, 100_000) as i64;
    let rows = state
        .store
        .list_audit_filtered(
            limit,
            req.host_id.as_deref().filter(|s| !s.is_empty()),
            req.action.as_deref().filter(|s| !s.is_empty()),
            req.actor.as_deref().filter(|s| !s.is_empty()),
            req.result.as_deref().filter(|s| !s.is_empty()),
            req.from_ms,
            req.to_ms,
        )
        .await
        .map_err(db_err)?;
    let count = rows.len();
    let (body, content_type, filename) = if format == "csv" {
        let mut out = String::from(
            "id,ts,host_id,actor_type,actor_id,actor_name,action,resource_type,resource_id,result,error_code,source_ip,request_id,job_id,detail_json\n",
        );
        for r in &rows {
            let ts = r.ts.to_string();
            let detail = r.detail.as_ref().map(|v| v.to_string()).unwrap_or_default();
            let cols = [
                r.id.as_str(),
                ts.as_str(),
                r.host_id.as_deref().unwrap_or(""),
                r.actor_type.as_str(),
                r.actor_id.as_deref().unwrap_or(""),
                r.actor_name.as_str(),
                r.action.as_str(),
                r.resource_type.as_deref().unwrap_or(""),
                r.resource_id.as_deref().unwrap_or(""),
                r.result.as_str(),
                r.error_code.as_deref().unwrap_or(""),
                r.source_ip.as_deref().unwrap_or(""),
                r.request_id.as_deref().unwrap_or(""),
                r.job_id.as_deref().unwrap_or(""),
                detail.as_str(),
            ];
            let line: Vec<String> = cols.iter().map(|v| csv_escape(v)).collect();
            out.push_str(&line.join(","));
            out.push('\n');
        }
        (out, "text/csv; charset=utf-8", "rspanel-audit.csv")
    } else {
        let mut out = String::new();
        for r in &rows {
            out.push_str(&serde_json::to_string(r).map_err(|e| ApiError::internal(e.to_string()))?);
            out.push('\n');
        }
        (
            out,
            "application/x-ndjson; charset=utf-8",
            "rspanel-audit.ndjson",
        )
    };
    if body.len() > 100 * 1024 * 1024 {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "audit export exceeds 100 MiB; narrow the filter",
        ));
    }
    audit(
        &state,
        Some(&auth),
        "audit.export",
        req.host_id.as_deref(),
        Some("audit_logs"),
        None,
        "success",
        None,
        Some(json!({"format": format, "count": count})),
        Some(&headers),
    )
    .await;
    let mut resp = Response::new(axum::body::Body::from(body));
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    if let Ok(v) =
        axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
    {
        resp.headers_mut()
            .insert(axum::http::header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

fn audit_row_to_dto(a: AuditRow) -> AuditLogDto {
    AuditLogDto {
        id: a.id,
        ts: a.ts,
        host_id: a.host_id,
        actor_type: a.actor_type,
        actor_id: a.actor_id,
        actor_name: a.actor_name,
        action: a.action,
        resource_type: a.resource_type,
        resource_id: a.resource_id,
        result: a.result,
        error_code: a.error_code,
        source_ip: a.source_ip,
        request_id: a.request_id,
        job_id: a.job_id,
        detail: a.detail,
    }
}

pub async fn alert_rules_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = state.store.list_alert_rules().await.map_err(db_err)?;
    let items: Vec<AlertRuleDto> = rows
        .into_iter()
        .map(|r| AlertRuleDto {
            id: r.id,
            name: r.name,
            kind: r.kind,
            host_selector: r.host_selector,
            target: r.target,
            severity: r.severity,
            channel_ids: r.channel_ids,
            cooldown_secs: r.cooldown_secs,
            enabled: r.enabled,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

pub async fn alert_rules_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateAlertRuleRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    if !rspanel_alerts::valid_kind(&req.kind) {
        return Err(ApiError::bad_request("unsupported alert rule kind"));
    }
    if !rspanel_alerts::valid_severity(&req.severity) {
        return Err(ApiError::bad_request(
            "severity must be info, warning or critical",
        ));
    }
    if req.name.trim().is_empty() || req.name.len() > 128 {
        return Err(ApiError::bad_request("invalid rule name"));
    }
    if !req.target.is_object() {
        return Err(ApiError::bad_request("target must be an object"));
    }
    let now = now_ms();
    let row = AlertRuleRow {
        id: new_id(),
        name: req.name.clone(),
        kind: req.kind.clone(),
        host_selector: req
            .host_selector
            .unwrap_or_else(|| json!({"type":"host","id":"local"})),
        target: req.target.clone(),
        severity: req.severity.clone(),
        channel_ids: req.channel_ids.clone(),
        cooldown_secs: req.cooldown_secs.unwrap_or(300),
        enabled: true,
        created_at: now,
        updated_at: now,
    };
    state.store.insert_alert_rule(&row).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_rules.create",
        Some("local"),
        Some("alert_rule"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind})),
        Some(&headers),
    )
    .await;
    Ok(created(AlertRuleDto {
        id: row.id,
        name: row.name,
        kind: row.kind,
        host_selector: row.host_selector,
        target: row.target,
        severity: row.severity,
        channel_ids: row.channel_ids,
        cooldown_secs: row.cooldown_secs,
        enabled: row.enabled,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }))
}

pub async fn alert_channels_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = state.store.list_alert_channels().await.map_err(db_err)?;
    let items: Vec<AlertChannelDto> = rows
        .into_iter()
        .map(|c| AlertChannelDto {
            id: c.id,
            name: c.name,
            kind: c.kind,
            config: c.config,
            enabled: c.enabled,
            created_at: c.created_at,
            updated_at: c.updated_at,
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

pub async fn alert_channels_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateAlertChannelRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    if !matches!(req.kind.as_str(), "smtp" | "webhook") {
        return Err(ApiError::bad_request(
            "channel kind must be smtp or webhook",
        ));
    }
    if req.name.trim().is_empty() || req.name.len() > 100 {
        return Err(ApiError::bad_request("invalid channel name"));
    }
    if !req.config.is_object() {
        return Err(ApiError::bad_request("channel config must be an object"));
    }
    let now = now_ms();
    let row = AlertChannelRow {
        id: new_id(),
        name: req.name.clone(),
        kind: req.kind.clone(),
        config: req.config.clone(),
        enabled: req.enabled,
        created_at: now,
        updated_at: now,
    };
    state
        .store
        .insert_alert_channel(&row)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_channels.create",
        None,
        Some("alert_channel"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind})),
        Some(&headers),
    )
    .await;
    Ok(created(AlertChannelDto {
        id: row.id,
        name: row.name,
        kind: row.kind,
        config: row.config,
        enabled: row.enabled,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }))
}

pub async fn alert_events_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = state.store.list_alert_events().await.map_err(db_err)?;
    let items: Vec<AlertEventDto> = rows
        .into_iter()
        .map(|e: AlertEventRow| AlertEventDto {
            id: e.id,
            rule_id: e.rule_id,
            host_id: e.host_id,
            fingerprint: e.fingerprint,
            severity: e.severity,
            status: e.status,
            title: e.title,
            summary: e.summary,
            started_at: e.started_at,
            resolved_at: e.resolved_at,
            notify_count: e.notify_count,
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

pub async fn plugins_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:read")?;
    let rows = state.store.list_plugins().await.map_err(db_err)?;
    let items: Vec<PluginDto> = rows
        .into_iter()
        .map(|p| PluginDto {
            id: p.id,
            name: p.name,
            version: p.version,
            status: p.status,
            signature_status: p.signature_status,
            permissions: p.permissions,
            installed_at: p.installed_at,
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

pub async fn plugin_ui_ticket(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:read")?;
    check_csrf(&auth, &headers)?;
    let plugin = state
        .store
        .list_plugins()
        .await
        .map_err(db_err)?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    let expires_at = now_ms() + 5 * 60_000;
    let ticket = plugin::issue_ui_ticket(
        &state.master_key,
        &auth.user_id,
        &plugin.id,
        &plugin.version,
        "local",
        expires_at,
    );
    Ok(Json(json!({"ticket": ticket, "expires_at": expires_at})))
}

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
