use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_plugin as plugin;
use rspanel_proto::*;
use rspanel_storage::{
    AlertChannelRow, AlertEventRow, AlertRuleRow, AuditRow, CertificateRow, JobRow, SiteRow,
    SiteStateRow, SiteVersionRow,
};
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

#[derive(Debug, Deserialize, Default)]
pub struct HostFilter {
    pub host_id: Option<String>,
}

fn site_spec_json(row: &SiteRow, certificate_id: Option<&str>, options: &Value) -> Value {
    json!({
        "name": row.name,
        "kind": row.kind,
        "domains": row.domains,
        "listen_port": row.listen_port,
        "root_path": row.root_path,
        "upstream": row.upstream,
        "ssl_enabled": row.ssl_enabled,
        "certificate_id": certificate_id,
        "options": options,
    })
}

fn validate_site_options(value: &Value) -> Result<Value, ApiError> {
    let Some(obj) = value.as_object() else {
        return Err(ApiError::bad_request("options must be an object"));
    };
    const ALLOWED: &[&str] = &[
        "client_max_body_size",
        "proxy_read_timeout",
        "gzip",
        "hsts",
        "spa_fallback",
    ];
    for key in obj.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(ApiError::bad_request(format!(
                "unsupported site option: {key}"
            )));
        }
    }
    if let Some(v) = obj.get("client_max_body_size") {
        let s = v
            .as_str()
            .ok_or_else(|| ApiError::bad_request("client_max_body_size must be a string"))?;
        let digits = s.trim_end_matches(['k', 'K', 'm', 'M', 'g', 'G']);
        if s.is_empty()
            || s.len() > 16
            || digits.is_empty()
            || !digits.chars().all(|c| c.is_ascii_digit())
        {
            return Err(ApiError::bad_request(
                "invalid client_max_body_size (digits with optional k/m/g suffix)",
            ));
        }
    }
    if let Some(v) = obj.get("proxy_read_timeout") {
        let n = v
            .as_u64()
            .ok_or_else(|| ApiError::bad_request("proxy_read_timeout must be a number"))?;
        if !(1..=3600).contains(&n) {
            return Err(ApiError::bad_request(
                "proxy_read_timeout must be 1..=3600 seconds",
            ));
        }
    }
    for key in ["gzip", "hsts", "spa_fallback"] {
        if let Some(v) = obj.get(key)
            && !v.is_boolean()
        {
            return Err(ApiError::bad_request(format!("{key} must be a boolean")));
        }
    }
    Ok(value.clone())
}

fn domain_covered_by_cert(cert_domain: &str, host: &str) -> bool {
    let c = cert_domain.trim().to_ascii_lowercase();
    let h = host.trim().to_ascii_lowercase();
    if c == h {
        return true;
    }
    if h.starts_with("*.") {
        return false;
    }
    if let Some(suffix) = c.strip_prefix("*.")
        && let Some(prefix) = h.strip_suffix(suffix)
        && let Some(label) = prefix.strip_suffix('.')
        && !label.is_empty()
        && !label.contains('.')
    {
        return true;
    }
    false
}

fn cert_covers_site(cert_domains: &[String], site_domains: &[String]) -> bool {
    site_domains.iter().all(|site| {
        cert_domains
            .iter()
            .any(|cert| domain_covered_by_cert(cert, site))
    })
}

async fn validate_site_certificate(
    state: &Arc<AppState>,
    host_id: &str,
    ssl_enabled: bool,
    certificate_id: Option<&str>,
    domains: &[String],
) -> Result<(), ApiError> {
    if !ssl_enabled {
        if certificate_id.is_some_and(|c| !c.is_empty()) {
            return Err(ApiError::bad_request(
                "certificate_id requires ssl_enabled=true",
            ));
        }
        return Ok(());
    }
    let Some(cid) = certificate_id.filter(|c| !c.trim().is_empty()) else {
        return Err(ApiError::bad_request("ssl_enabled requires certificate_id"));
    };
    let cert = state
        .store
        .get_certificate(cid)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::bad_request("certificate not found"))?;
    if cert.host_id != host_id {
        return Err(ApiError::bad_request(
            "certificate belongs to a different host",
        ));
    }
    if !cert_covers_site(&cert.domains, domains) {
        return Err(ApiError::bad_request(
            "certificate domains do not cover site domains",
        ));
    }
    Ok(())
}

fn site_dto_with(s: SiteRow, state: Option<&SiteStateRow>, version: i64) -> SiteDto {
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
        certificate_id: state.and_then(|st| st.certificate_id.clone()),
        options: state
            .map(|st| st.options.clone())
            .unwrap_or_else(|| json!({})),
        config_hash: state.and_then(|st| st.desired_config_hash.clone()),
        observed_hash: state.and_then(|st| st.observed_config_hash.clone()),
        drift: state.is_some_and(|st| st.drift),
        desired_version: version,
        status: s.status,
        last_error: s.last_error,
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

async fn enrich_site_dto(state: &Arc<AppState>, row: SiteRow) -> Result<SiteDto, ApiError> {
    let st = state.store.get_site_state(&row.id).await.map_err(db_err)?;
    let version = state
        .store
        .list_site_versions(&row.id, 1)
        .await
        .map_err(db_err)?
        .first()
        .map(|v| v.version)
        .unwrap_or(0);
    Ok(site_dto_with(row, st.as_ref(), version))
}

async fn next_site_version(state: &Arc<AppState>, site_id: &str) -> Result<i64, ApiError> {
    let latest = state
        .store
        .list_site_versions(site_id, 1)
        .await
        .map_err(db_err)?;
    Ok(latest.first().map(|v| v.version).unwrap_or(0) + 1)
}

async fn record_site_version(
    state: &Arc<AppState>,
    site_id: &str,
    version: i64,
    config_hash: &str,
    spec: &Value,
    action: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    state
        .store
        .insert_site_version(&SiteVersionRow {
            id: new_id(),
            site_id: site_id.to_string(),
            version,
            config_hash: config_hash.to_string(),
            spec: spec.clone(),
            action: action.to_string(),
            created_by: Some(user_id.to_string()),
            created_at: now_ms(),
        })
        .await
        .map_err(db_err)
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
    let mut items = Vec::with_capacity(sites.len());
    for s in sites {
        items.push(enrich_site_dto(&state, s).await?);
    }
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
    let options = validate_site_options(req.options.as_ref().unwrap_or(&json!({})))?;
    let cert_id = req
        .certificate_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    validate_site_certificate(
        &state,
        &req.host_id,
        req.ssl_enabled,
        cert_id.as_deref(),
        &req.domains,
    )
    .await?;
    let now = now_ms();
    let id = new_id();
    let row = SiteRow {
        id: id.clone(),
        host_id: req.host_id.clone(),
        name: name.clone(),
        kind: req.kind.clone(),
        domains: req.domains.clone(),
        listen_port: req.listen_port,
        root_path: req.root_path.clone(),
        upstream: req.upstream.clone(),
        ssl_enabled: req.ssl_enabled,
        status: "pending".into(),
        last_error: None,
        created_at: now,
        updated_at: now,
    };
    let spec = site_spec_json(&row, cert_id.as_deref(), &options);
    let value = match state
        .agent
        .call("sites.apply", json!({"site": spec, "version": 1}))
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let e = map_agent_error(err, &req.host_id);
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
    let config_hash = value
        .get("config_hash")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut row = row;
    row.status = "synced".into();
    state.store.insert_site(&row).await.map_err(db_err)?;
    record_site_version(&state, &id, 1, &config_hash, &spec, "create", &auth.user_id).await?;
    state
        .store
        .upsert_site_state(&SiteStateRow {
            site_id: id.clone(),
            certificate_id: cert_id.clone(),
            options: options.clone(),
            desired_config_hash: Some(config_hash.clone()),
            observed_config_hash: Some(config_hash.clone()),
            drift: false,
            updated_at: now,
        })
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "sites.apply",
        Some(&req.host_id),
        Some("site"),
        Some(&id),
        "success",
        None,
        Some(json!({
            "name": name,
            "version": 1,
            "config_hash": config_hash,
            "backup_path": value.get("backup_path"),
            "ssl_enabled": row.ssl_enabled
        })),
        Some(&headers),
    )
    .await;
    let dto = enrich_site_dto(&state, row).await?;
    Ok(created(dto))
}

pub async fn sites_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<SiteDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:read")?;
    let site = state
        .store
        .get_site(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("site not found"))?;
    Ok(Json(enrich_site_dto(&state, site).await?))
}

struct SiteTransition<'a> {
    state: &'a Arc<AppState>,
    auth: &'a AuthUser,
    headers: &'a HeaderMap,
    row: &'a SiteRow,
    cert_id: Option<&'a str>,
    options: &'a Value,
    version: i64,
    action: &'a str,
    audit_action: &'a str,
    detail: Value,
}

async fn apply_site_transition(t: SiteTransition<'_>) -> Result<Value, ApiError> {
    let SiteTransition {
        state,
        auth,
        headers,
        row,
        cert_id,
        options,
        version,
        action,
        audit_action,
        mut detail,
    } = t;
    let spec = site_spec_json(row, cert_id, options);
    let value = match state
        .agent
        .call("sites.apply", json!({"site": spec, "version": version}))
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let e = map_agent_error(err, &row.host_id);
            let _ = state
                .store
                .set_site_status(&row.id, "error", Some(&e.detail))
                .await;
            audit(
                state,
                Some(auth),
                audit_action,
                Some(&row.host_id),
                Some("site"),
                Some(&row.id),
                "failure",
                Some(&e.code),
                Some(json!({"detail": e.detail, "version": version})),
                Some(headers),
            )
            .await;
            return Err(e);
        }
    };
    let config_hash = value
        .get("config_hash")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut updated = row.clone();
    updated.status = "synced".into();
    updated.last_error = None;
    updated.updated_at = now_ms();
    state.store.update_site(&updated).await.map_err(db_err)?;
    record_site_version(
        state,
        &row.id,
        version,
        &config_hash,
        &spec,
        action,
        &auth.user_id,
    )
    .await?;
    state
        .store
        .upsert_site_state(&SiteStateRow {
            site_id: row.id.clone(),
            certificate_id: cert_id.map(str::to_string),
            options: options.clone(),
            desired_config_hash: Some(config_hash.clone()),
            observed_config_hash: Some(config_hash.clone()),
            drift: false,
            updated_at: now_ms(),
        })
        .await
        .map_err(db_err)?;
    if let Some(obj) = detail.as_object_mut() {
        obj.insert("name".into(), json!(row.name));
        obj.insert("version".into(), json!(version));
        obj.insert("config_hash".into(), json!(config_hash));
        obj.insert(
            "backup_path".into(),
            value.get("backup_path").cloned().unwrap_or(Value::Null),
        );
        obj.insert("ssl_enabled".into(), json!(row.ssl_enabled));
    }
    audit(
        state,
        Some(auth),
        audit_action,
        Some(&row.host_id),
        Some("site"),
        Some(&row.id),
        "success",
        None,
        Some(detail),
        Some(headers),
    )
    .await;
    Ok(value)
}

pub async fn sites_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateSiteRequest>,
) -> Result<Json<SiteDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_site(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("site not found"))?;
    ensure_local(&row.host_id)?;
    let st = state.store.get_site_state(&id).await.map_err(db_err)?;
    if let Some(v) = req.kind {
        row.kind = v;
    }
    if let Some(v) = req.domains {
        row.domains = v;
    }
    if let Some(v) = req.listen_port {
        row.listen_port = v;
    }
    if let Some(v) = req.root_path {
        row.root_path = if v.trim().is_empty() { None } else { Some(v) };
    }
    if let Some(v) = req.upstream {
        row.upstream = if v.trim().is_empty() { None } else { Some(v) };
    }
    if let Some(v) = req.ssl_enabled {
        row.ssl_enabled = v;
    }
    let options = match req.options {
        Some(v) => validate_site_options(&v)?,
        None => st
            .as_ref()
            .map(|s| s.options.clone())
            .unwrap_or_else(|| json!({})),
    };
    let cert_id = match req.certificate_id {
        Some(v) => {
            let v = v.trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        }
        None => st.as_ref().and_then(|s| s.certificate_id.clone()),
    };
    let cert_id = if row.ssl_enabled { cert_id } else { None };
    validate_site_certificate(
        &state,
        &row.host_id,
        row.ssl_enabled,
        cert_id.as_deref(),
        &row.domains,
    )
    .await?;
    let version = next_site_version(&state, &id).await?;
    apply_site_transition(SiteTransition {
        state: &state,
        auth: &auth,
        headers: &headers,
        row: &row,
        cert_id: cert_id.as_deref(),
        options: &options,
        version,
        action: "update",
        audit_action: "sites.update",
        detail: json!({}),
    })
    .await?;
    let dto = enrich_site_dto(&state, row).await?;
    Ok(Json(dto))
}

pub async fn sites_reapply(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<SiteDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_site(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("site not found"))?;
    ensure_local(&row.host_id)?;
    let st = state.store.get_site_state(&id).await.map_err(db_err)?;
    let options = st
        .as_ref()
        .map(|s| s.options.clone())
        .unwrap_or_else(|| json!({}));
    let cert_id = st.as_ref().and_then(|s| s.certificate_id.clone());
    let cert_id = if row.ssl_enabled { cert_id } else { None };
    validate_site_certificate(
        &state,
        &row.host_id,
        row.ssl_enabled,
        cert_id.as_deref(),
        &row.domains,
    )
    .await?;
    let version = next_site_version(&state, &id).await?;
    apply_site_transition(SiteTransition {
        state: &state,
        auth: &auth,
        headers: &headers,
        row: &row,
        cert_id: cert_id.as_deref(),
        options: &options,
        version,
        action: "reapply",
        audit_action: "sites.reapply",
        detail: json!({}),
    })
    .await?;
    let dto = enrich_site_dto(&state, row).await?;
    Ok(Json(dto))
}

pub async fn sites_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:read")?;
    let row = state
        .store
        .get_site(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("site not found"))?;
    ensure_local(&row.host_id)?;
    let st = state.store.get_site_state(&id).await.map_err(db_err)?;
    let value = agent_call(&state, "sites.status", json!({"names": [row.name]})).await?;
    let item = value
        .get("items")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or_else(|| json!({"exists": false, "config_hash": null}));
    let exists = item.get("exists").and_then(Value::as_bool).unwrap_or(false);
    let observed = item
        .get("config_hash")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let desired = st.as_ref().and_then(|s| s.desired_config_hash.clone());
    let drift = !exists || desired.as_deref() != observed.as_deref();
    let status = if !exists {
        "missing"
    } else if drift {
        "drifted"
    } else {
        "synced"
    };
    let now = now_ms();
    if let Some(existing) = &st {
        let mut updated = existing.clone();
        updated.observed_config_hash = observed.clone();
        updated.drift = drift;
        updated.updated_at = now;
        state
            .store
            .upsert_site_state(&updated)
            .await
            .map_err(db_err)?;
    }
    state
        .store
        .set_site_status(&id, status, None)
        .await
        .map_err(db_err)?;
    let version = state
        .store
        .list_site_versions(&id, 1)
        .await
        .map_err(db_err)?
        .first()
        .map(|v| v.version)
        .unwrap_or(0);
    Ok(Json(json!({
        "site_id": id,
        "name": row.name,
        "status": status,
        "exists": exists,
        "desired_hash": desired,
        "observed_hash": observed,
        "drift": drift,
        "desired_version": version,
        "ts": now
    })))
}

pub async fn sites_versions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:read")?;
    if state.store.get_site(&id).await.map_err(db_err)?.is_none() {
        return Err(ApiError::not_found("site not found"));
    }
    let rows = state
        .store
        .list_site_versions(&id, 100)
        .await
        .map_err(db_err)?;
    let items: Vec<SiteVersionDto> = rows
        .into_iter()
        .map(|v| SiteVersionDto {
            id: v.id,
            site_id: v.site_id,
            version: v.version,
            config_hash: v.config_hash,
            action: v.action,
            created_by: v.created_by,
            created_at: v.created_at,
        })
        .collect();
    Ok(Json(json!({"items": items})))
}

#[derive(Debug, Deserialize)]
pub struct SiteRollbackRequest {
    pub version: i64,
}

pub async fn sites_rollback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<SiteRollbackRequest>,
) -> Result<Json<SiteDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_site(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("site not found"))?;
    ensure_local(&row.host_id)?;
    let target = state
        .store
        .get_site_version(&id, req.version)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("site version not found"))?;
    let spec = target.spec.clone();
    let kind = spec
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("invalid stored site version"))?
        .to_string();
    let domains: Vec<String> = spec
        .get("domains")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let listen_port = spec
        .get("listen_port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| ApiError::internal("invalid stored site port"))?;
    let root_path = spec
        .get("root_path")
        .and_then(Value::as_str)
        .map(str::to_string);
    let upstream = spec
        .get("upstream")
        .and_then(Value::as_str)
        .map(str::to_string);
    let ssl_enabled = spec
        .get("ssl_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let options = validate_site_options(spec.get("options").unwrap_or(&json!({})))?;
    let cert_id = spec
        .get("certificate_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    row.kind = kind;
    row.domains = domains;
    row.listen_port = listen_port;
    row.root_path = root_path;
    row.upstream = upstream;
    row.ssl_enabled = ssl_enabled;
    validate_site_certificate(
        &state,
        &row.host_id,
        row.ssl_enabled,
        cert_id.as_deref(),
        &row.domains,
    )
    .await?;
    let version = next_site_version(&state, &id).await?;
    apply_site_transition(SiteTransition {
        state: &state,
        auth: &auth,
        headers: &headers,
        row: &row,
        cert_id: cert_id.as_deref(),
        options: &options,
        version,
        action: "rollback",
        audit_action: "sites.rollback",
        detail: json!({"rollback_to": req.version}),
    })
    .await?;
    let dto = enrich_site_dto(&state, row).await?;
    Ok(Json(dto))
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

fn certificate_status(not_after: Option<i64>) -> &'static str {
    match not_after {
        Some(t) if t <= now_ms() => "expired",
        Some(t) if t <= now_ms() + 30 * 86_400_000 => "expiring",
        _ => "valid",
    }
}

fn certificate_dto(c: CertificateRow) -> CertificateDto {
    let fingerprint = c
        .observed
        .as_ref()
        .and_then(|v| v.get("fingerprint"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let has_private_key = c.source == "upload"
        || c.source == "acme"
        || c.observed
            .as_ref()
            .and_then(|v| v.get("has_private_key"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    CertificateDto {
        id: c.id,
        host_id: c.host_id,
        name: c.name,
        domains: c.domains,
        source: c.source,
        issuer: c.issuer,
        not_before: c.not_before,
        not_after: c.not_after,
        auto_renew: c.auto_renew,
        status: c.status,
        fingerprint,
        has_private_key,
        created_at: c.created_at,
        updated_at: c.updated_at,
    }
}

pub async fn certificates_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HostFilter>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:read")?;
    let rows = state
        .store
        .list_certificates(q.host_id.as_deref())
        .await
        .map_err(db_err)?;
    let items: Vec<CertificateDto> = rows.into_iter().map(certificate_dto).collect();
    Ok(Json(json!({"items": items})))
}

pub async fn certificates_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateCertificateRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    let name = req.name.trim().to_string();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::bad_request("invalid certificate name"));
    }
    if state
        .store
        .list_certificates(Some(&req.host_id))
        .await
        .map_err(db_err)?
        .iter()
        .any(|c| c.name == name)
    {
        return Err(ApiError::conflict(
            "already_exists",
            "certificate name already exists",
        ));
    }
    let cert_id = new_id();
    let value = match state
        .agent
        .call(
            "sites.cert_upload",
            json!({
                "cert_id": cert_id,
                "cert_pem": req.cert_pem,
                "key_pem": req.key_pem
            }),
        )
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let e = map_agent_error(err, &req.host_id);
            audit(
                &state,
                Some(&auth),
                "certificates.upload",
                Some(&req.host_id),
                Some("certificate"),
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
    let domains: Vec<String> = value
        .get("domains")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if domains.is_empty() {
        let _ = state
            .agent
            .call("sites.cert_delete", json!({"cert_id": cert_id}))
            .await;
        return Err(ApiError::internal("agent returned no certificate domains"));
    }
    let not_before = value.get("not_before").and_then(Value::as_i64);
    let not_after = value.get("not_after").and_then(Value::as_i64);
    let issuer = value
        .get("issuer")
        .and_then(Value::as_str)
        .map(str::to_string);
    let fingerprint = value
        .get("fingerprint")
        .and_then(Value::as_str)
        .map(str::to_string);
    let now = now_ms();
    let row = CertificateRow {
        id: cert_id.clone(),
        host_id: req.host_id.clone(),
        name: name.clone(),
        domains,
        source: "upload".into(),
        issuer,
        not_before,
        not_after,
        key_secret_id: None,
        acme_config: None,
        auto_renew: false,
        status: certificate_status(not_after).into(),
        observed: Some(json!({"fingerprint": fingerprint, "has_private_key": true})),
        created_at: now,
        updated_at: now,
    };
    if let Err(e) = state.store.insert_certificate(&row).await {
        let _ = state
            .agent
            .call("sites.cert_delete", json!({"cert_id": cert_id}))
            .await;
        return Err(db_err(e));
    }
    audit(
        &state,
        Some(&auth),
        "certificates.upload",
        Some(&req.host_id),
        Some("certificate"),
        Some(&row.id),
        "success",
        None,
        Some(json!({
            "name": row.name,
            "domains": row.domains,
            "not_after": row.not_after,
            "fingerprint": row.observed.as_ref().and_then(|v| v.get("fingerprint"))
        })),
        Some(&headers),
    )
    .await;
    Ok(created(certificate_dto(row)))
}

pub async fn certificates_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateCertificateRequest>,
) -> Result<Json<CertificateDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_certificate(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("certificate not found"))?;
    if let Some(name) = req.name {
        let name = name.trim().to_string();
        if name.is_empty() || name.len() > 100 {
            return Err(ApiError::bad_request("invalid certificate name"));
        }
        if state
            .store
            .list_certificates(Some(&row.host_id))
            .await
            .map_err(db_err)?
            .iter()
            .any(|c| c.id != id && c.name == name)
        {
            return Err(ApiError::conflict(
                "already_exists",
                "certificate name already exists",
            ));
        }
        row.name = name;
    }
    if let Some(auto) = req.auto_renew {
        row.auto_renew = auto;
    }
    row.status = certificate_status(row.not_after).into();
    row.updated_at = now_ms();
    state.store.update_certificate(&row).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "certificates.update",
        Some(&row.host_id),
        Some("certificate"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "auto_renew": row.auto_renew})),
        Some(&headers),
    )
    .await;
    Ok(Json(certificate_dto(row)))
}

pub async fn certificates_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_certificate(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("certificate not found"))?;
    for site in state
        .store
        .list_sites(Some(&row.host_id))
        .await
        .map_err(db_err)?
    {
        if let Some(st) = state.store.get_site_state(&site.id).await.map_err(db_err)?
            && st.certificate_id.as_deref() == Some(id.as_str())
        {
            return Err(ApiError::conflict(
                "certificate_in_use",
                "certificate is referenced by a site",
            ));
        }
    }
    agent_call(&state, "sites.cert_delete", json!({"cert_id": id})).await?;
    state.store.delete_certificate(&id).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "certificates.delete",
        Some(&row.host_id),
        Some("certificate"),
        Some(&id),
        "success",
        None,
        Some(json!({"name": row.name})),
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

fn alert_rule_dto(r: AlertRuleRow) -> AlertRuleDto {
    AlertRuleDto {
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
    }
}

fn alert_channel_dto(c: &AlertChannelRow) -> AlertChannelDto {
    let has_secret = c.config_secret_id.is_some();
    AlertChannelDto {
        id: c.id.clone(),
        name: c.name.clone(),
        kind: c.kind.clone(),
        config: c.config.clone(),
        has_password: has_secret && c.kind == "smtp",
        has_secret: has_secret && c.kind == "webhook",
        enabled: c.enabled,
        created_at: c.created_at,
        updated_at: c.updated_at,
    }
}

fn alert_event_dto(e: AlertEventRow) -> AlertEventDto {
    AlertEventDto {
        id: e.id,
        rule_id: e.rule_id,
        host_id: e.host_id,
        fingerprint: e.fingerprint,
        severity: e.severity,
        status: e.status,
        title: e.title,
        summary: e.summary,
        detail: e.detail,
        started_at: e.started_at,
        resolved_at: e.resolved_at,
        last_notified_at: e.last_notified_at,
        notify_count: e.notify_count,
    }
}

fn alert_delivery_dto(d: rspanel_storage::AlertDeliveryRow) -> AlertDeliveryDto {
    AlertDeliveryDto {
        id: d.id,
        event_id: d.event_id,
        channel_id: d.channel_id,
        status: d.status,
        attempt: d.attempt,
        response_code: d.response_code,
        error_message: d.error_message,
        created_at: d.created_at,
        finished_at: d.finished_at,
    }
}

fn validate_rule_fields(
    kind: &str,
    name: &str,
    severity: &str,
    target: &Value,
    host_selector: &Value,
    cooldown_secs: i64,
) -> Result<(), ApiError> {
    if !rspanel_alerts::valid_kind(kind) {
        return Err(ApiError::bad_request("unsupported alert rule kind"));
    }
    if !rspanel_alerts::valid_severity(severity) {
        return Err(ApiError::bad_request(
            "severity must be info, warning or critical",
        ));
    }
    if name.trim().is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("invalid rule name"));
    }
    rspanel_alerts::validate_target(kind, target)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if !host_selector.is_object() {
        return Err(ApiError::bad_request("host_selector must be an object"));
    }
    if !(0..=2_592_000).contains(&cooldown_secs) {
        return Err(ApiError::bad_request(
            "cooldown_secs must be between 0 and 2592000",
        ));
    }
    Ok(())
}

pub async fn alert_rules_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = state.store.list_alert_rules().await.map_err(db_err)?;
    let items: Vec<AlertRuleDto> = rows.into_iter().map(alert_rule_dto).collect();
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
    let host_selector = req
        .host_selector
        .unwrap_or_else(|| json!({"type":"host","id":"local"}));
    let cooldown_secs = req.cooldown_secs.unwrap_or(300);
    validate_rule_fields(
        &req.kind,
        &req.name,
        &req.severity,
        &req.target,
        &host_selector,
        cooldown_secs,
    )?;
    let now = now_ms();
    let row = AlertRuleRow {
        id: new_id(),
        name: req.name.clone(),
        kind: req.kind.clone(),
        host_selector,
        target: req.target.clone(),
        severity: req.severity.clone(),
        channel_ids: req.channel_ids.clone(),
        cooldown_secs,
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
    Ok(created(alert_rule_dto(row)))
}

pub async fn alert_rules_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateAlertRuleRequest>,
) -> Result<Json<AlertRuleDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_alert_rule(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert rule not found"))?;
    if let Some(v) = req.name {
        row.name = v;
    }
    if let Some(v) = req.kind {
        row.kind = v;
    }
    if let Some(v) = req.host_selector {
        row.host_selector = v;
    }
    if let Some(v) = req.target {
        row.target = v;
    }
    if let Some(v) = req.severity {
        row.severity = v;
    }
    if let Some(v) = req.channel_ids {
        row.channel_ids = v;
    }
    if let Some(v) = req.cooldown_secs {
        row.cooldown_secs = v;
    }
    if let Some(v) = req.enabled {
        row.enabled = v;
    }
    validate_rule_fields(
        &row.kind,
        &row.name,
        &row.severity,
        &row.target,
        &row.host_selector,
        row.cooldown_secs,
    )?;
    row.updated_at = now_ms();
    state.store.update_alert_rule(&row).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_rules.update",
        Some("local"),
        Some("alert_rule"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind, "enabled": row.enabled})),
        Some(&headers),
    )
    .await;
    Ok(Json(alert_rule_dto(row)))
}

pub async fn alert_rules_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let deleted = state.store.delete_alert_rule(&id).await.map_err(db_err)?;
    if !deleted {
        return Err(ApiError::not_found("alert rule not found"));
    }
    audit(
        &state,
        Some(&auth),
        "alert_rules.delete",
        Some("local"),
        Some("alert_rule"),
        Some(&id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn alert_channels_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = state.store.list_alert_channels().await.map_err(db_err)?;
    let items: Vec<AlertChannelDto> = rows.iter().map(alert_channel_dto).collect();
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
    if req.name.trim().is_empty() || req.name.len() > 100 {
        return Err(ApiError::bad_request("invalid channel name"));
    }
    let (clean_config, secret_change) =
        crate::alerts::validate_channel_config(&req.kind, &req.config)
            .map_err(|e| ApiError::bad_request(&e))?;
    let id = new_id();
    let config_secret_id =
        crate::alerts::apply_channel_secret(&state, &id, secret_change, None, Some(&auth.user_id))
            .await
            .map_err(|e| ApiError::internal(format!("store channel secret failed: {e}")))?;
    let now = now_ms();
    let row = AlertChannelRow {
        id,
        name: req.name.clone(),
        kind: req.kind.clone(),
        config: clean_config,
        config_secret_id,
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
    Ok(created(alert_channel_dto(&row)))
}

pub async fn alert_channels_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateAlertChannelRequest>,
) -> Result<Json<AlertChannelDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_alert_channel(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert channel not found"))?;
    if let Some(v) = req.name {
        if v.trim().is_empty() || v.len() > 100 {
            return Err(ApiError::bad_request("invalid channel name"));
        }
        row.name = v;
    }
    if let Some(v) = req.kind {
        if !matches!(v.as_str(), "smtp" | "webhook") {
            return Err(ApiError::bad_request(
                "channel kind must be smtp or webhook",
            ));
        }
        if v != row.kind && req.config.is_none() {
            return Err(ApiError::bad_request(
                "config is required when changing channel kind",
            ));
        }
        row.kind = v;
    }
    let change = if let Some(config) = &req.config {
        let (clean, change) = crate::alerts::validate_channel_config(&row.kind, config)
            .map_err(|e| ApiError::bad_request(&e))?;
        row.config = clean;
        change
    } else {
        // Re-validate the stored non-secret config for safety.
        let (clean, _) = crate::alerts::validate_channel_config(&row.kind, &row.config)
            .map_err(|e| ApiError::bad_request(&e))?;
        row.config = clean;
        crate::alerts::SecretChange::Keep
    };
    // Need to validate with new config secret fields? Config clean already has no secret;
    // validate_channel_config on update with req.config was applied above.
    row.config_secret_id = crate::alerts::apply_channel_secret(
        &state,
        &row.id,
        change,
        row.config_secret_id.as_deref(),
        Some(&auth.user_id),
    )
    .await
    .map_err(|e| ApiError::internal(format!("store channel secret failed: {e}")))?;
    if let Some(v) = req.enabled {
        row.enabled = v;
    }
    row.updated_at = now_ms();
    state
        .store
        .update_alert_channel(&row)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_channels.update",
        None,
        Some("alert_channel"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind, "enabled": row.enabled})),
        Some(&headers),
    )
    .await;
    Ok(Json(alert_channel_dto(&row)))
}

pub async fn alert_channels_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let existing = state.store.get_alert_channel(&id).await.map_err(db_err)?;
    let deleted = state
        .store
        .delete_alert_channel(&id)
        .await
        .map_err(db_err)?;
    if !deleted {
        return Err(ApiError::not_found("alert channel not found"));
    }
    if let Some(old) = existing.and_then(|c| c.config_secret_id) {
        let _ = state.store.delete_secret(&old).await;
    }
    audit(
        &state,
        Some(&auth),
        "alert_channels.delete",
        None,
        Some("alert_channel"),
        Some(&id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn alert_channel_test(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertTestResult>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let channel = state
        .store
        .get_alert_channel(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert channel not found"))?;
    let result = crate::alerts::test_channel(&state, &channel).await;
    let (ok, response_code, error) = match result {
        Ok(code) => (true, Some(code), None),
        Err(e) => {
            let truncated: String = e.chars().take(300).collect();
            (false, None, Some(truncated))
        }
    };
    audit(
        &state,
        Some(&auth),
        "alert_channels.test",
        None,
        Some("alert_channel"),
        Some(&channel.id),
        if ok { "success" } else { "failure" },
        if ok { None } else { Some("delivery_failed") },
        Some(json!({"kind": channel.kind, "ok": ok, "response_code": response_code})),
        Some(&headers),
    )
    .await;
    Ok(Json(AlertTestResult {
        ok,
        response_code,
        error,
    }))
}

#[derive(Debug, Deserialize, Default)]
pub struct AlertEventsQuery {
    pub status: Option<String>,
    pub severity: Option<String>,
    pub host_id: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub limit: Option<u32>,
}

pub async fn alert_events_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AlertEventsQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500) as i64;
    let rows = state
        .store
        .list_alert_events_filtered(
            q.status.as_deref(),
            q.severity.as_deref(),
            q.host_id.as_deref(),
            q.from,
            q.to,
            limit,
        )
        .await
        .map_err(db_err)?;
    let items: Vec<AlertEventDto> = rows.into_iter().map(alert_event_dto).collect();
    Ok(Json(json!({"items": items})))
}

pub async fn alert_event_detail(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertEventDetailDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let event = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    let deliveries = state
        .store
        .list_alert_deliveries(&id)
        .await
        .map_err(db_err)?;
    Ok(Json(AlertEventDetailDto {
        event: alert_event_dto(event),
        deliveries: deliveries.into_iter().map(alert_delivery_dto).collect(),
    }))
}

pub async fn alert_event_ack(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertEventDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let event = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    if event.status == "resolved" {
        return Err(ApiError::conflict(
            "alert_resolved",
            "resolved alert event cannot be acknowledged",
        ));
    }
    if event.status == "active" {
        let changed = state.store.ack_alert_event(&id).await.map_err(db_err)?;
        if changed {
            state.events.publish(EventEnvelope {
                topic: "alerts".into(),
                event_type: "alert.acknowledged".into(),
                ts: now_ms(),
                payload: json!({
                    "event_id": event.id,
                    "rule_id": event.rule_id,
                    "host_id": event.host_id,
                    "severity": event.severity,
                    "status": "acknowledged",
                    "title": event.title,
                    "ts": now_ms()
                }),
            });
            audit(
                &state,
                Some(&auth),
                "alert_events.ack",
                event.host_id.as_deref(),
                Some("alert_event"),
                Some(&event.id),
                "success",
                None,
                None,
                Some(&headers),
            )
            .await;
        }
    }
    let updated = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    Ok(Json(alert_event_dto(updated)))
}

pub async fn alert_event_resolve(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertEventDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let event = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    if event.status != "resolved" {
        let now = now_ms();
        state
            .store
            .resolve_alert_event(&id, now)
            .await
            .map_err(db_err)?;
        state.events.publish(EventEnvelope {
            topic: "alerts".into(),
            event_type: "alert.resolved".into(),
            ts: now,
            payload: json!({
                "event_id": event.id,
                "rule_id": event.rule_id,
                "host_id": event.host_id,
                "severity": event.severity,
                "status": "resolved",
                "title": event.title,
                "manual": true,
                "ts": now
            }),
        });
        audit(
            &state,
            Some(&auth),
            "alert_events.resolve",
            event.host_id.as_deref(),
            Some("alert_event"),
            Some(&event.id),
            "success",
            None,
            Some(json!({"manual": true})),
            Some(&headers),
        )
        .await;
    }
    let updated = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    Ok(Json(alert_event_dto(updated)))
}

#[derive(Debug, Deserialize, Default)]
pub struct AlertDeliveriesQuery {
    pub event_id: Option<String>,
    pub limit: Option<u32>,
}

pub async fn alert_deliveries_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AlertDeliveriesQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = if let Some(event_id) = q.event_id.as_deref() {
        state
            .store
            .list_alert_deliveries(event_id)
            .await
            .map_err(db_err)?
    } else {
        let limit = q.limit.unwrap_or(200).clamp(1, 1000) as i64;
        state
            .store
            .list_all_alert_deliveries(limit)
            .await
            .map_err(db_err)?
    };
    let items: Vec<AlertDeliveryDto> = rows.into_iter().map(alert_delivery_dto).collect();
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
