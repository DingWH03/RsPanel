//! Sites, reverse proxy and certificate handlers.
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::*;
use rspanel_storage::{CertificateRow, SiteRow, SiteStateRow, SiteVersionRow};
use serde::Deserialize;
use serde_json::{Value, json};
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

pub async fn sites_health(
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
    let mut value = state
        .agent
        .with_timeout(std::time::Duration::from_secs(60))
        .call(
            "sites.health_check",
            json!({
                "domains": row.domains,
                "listen_port": row.listen_port,
                "ssl_enabled": row.ssl_enabled
            }),
        )
        .await
        .map_err(|e| map_agent_error(e, &row.host_id))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("site_id".into(), json!(id));
        obj.insert("name".into(), json!(row.name));
    }
    Ok(Json(value))
}
