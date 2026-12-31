//! App store source management, sync jobs, trust confirmation and catalog APIs.
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::*;
use rspanel_storage::{AppSourceRow, JobRow};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::appstore::{self, valid_fingerprint, valid_source_url, valid_trust_mode};
use crate::handlers::job_row_to_dto;
use crate::http_util::*;
use crate::state::AppState;

fn ensure_official_update_allowed(
    existing: &AppSourceRow,
    req: &UpdateSourceRequest,
    trust_mode: &str,
    pinned: Option<&str>,
) -> Result<(), ApiError> {
    if existing.kind == "official" {
        if let Some(url) = &req.url
            && url != &existing.url
        {
            return Err(ApiError::bad_request(
                "official source URL is managed by server configuration",
            ));
        }
        if req.git_ref.is_some() && req.git_ref != existing.git_ref {
            return Err(ApiError::bad_request(
                "official source ref is managed by server configuration",
            ));
        }
        if trust_mode != existing.trust_mode || pinned != existing.pinned_fingerprint.as_deref() {
            return Err(ApiError::bad_request(
                "official source trust settings are managed by server configuration",
            ));
        }
        if req.auth_username.is_some() || req.auth_password.is_some() || req.clear_auth {
            return Err(ApiError::bad_request(
                "official source auth settings are managed by server configuration",
            ));
        }
    }
    Ok(())
}

fn parse_auth_request(
    username: Option<String>,
    password: Option<String>,
) -> Result<Option<(String, String)>, ApiError> {
    let username = username
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let password = password.filter(|s| !s.is_empty());
    match (username, password) {
        (None, None) => Ok(None),
        (Some(u), Some(p)) => {
            if !appstore::valid_source_auth(&u, &p) {
                return Err(ApiError::bad_request(
                    "invalid source auth username/password",
                ));
            }
            Ok(Some((u, p)))
        }
        _ => Err(ApiError::bad_request(
            "auth_username and auth_password must be provided together",
        )),
    }
}

pub async fn sources_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    let sources = state.store.list_app_sources().await.map_err(db_err)?;
    let mut items = Vec::new();
    for src in sources {
        let snaps = state
            .store
            .list_app_snapshots(&src.id)
            .await
            .map_err(db_err)?;
        let current = snaps
            .iter()
            .find(|s| s.status == "active")
            .or_else(|| snaps.iter().find(|s| s.status == "awaiting_trust"));
        items.push(appstore::source_to_dto(&src, current));
    }
    Ok(Json(json!({"items": items})))
}

#[derive(Debug, Deserialize)]
pub struct CreateSourceRequest {
    pub name: String,
    pub url: String,
    #[serde(rename = "ref", alias = "git_ref", default)]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub trust_mode: Option<String>,
    #[serde(default)]
    pub pinned_fingerprint: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub auto_sync: Option<bool>,
    #[serde(default)]
    pub sync_interval_hours: Option<i64>,
    #[serde(default)]
    pub auth_username: Option<String>,
    #[serde(default)]
    pub auth_password: Option<String>,
}

pub async fn sources_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateSourceRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let name = req.name.trim().to_string();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("invalid source name"));
    }
    let url = req.url.trim().to_string();
    if !valid_source_url(&url) {
        return Err(ApiError::bad_request(
            "source url must be an https:// git repository",
        ));
    }
    let git_ref = req
        .git_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if git_ref
        .as_ref()
        .is_some_and(|r| !appstore::valid_git_ref(r))
    {
        return Err(ApiError::bad_request("invalid source ref"));
    }
    let auth_pair = parse_auth_request(req.auth_username, req.auth_password)?;
    let trust_mode = req.trust_mode.unwrap_or_else(|| "tofu".into());
    if !valid_trust_mode(&trust_mode) {
        return Err(ApiError::bad_request(
            "trust_mode must be pinned_key, tofu or allow_unsigned",
        ));
    }
    let pinned = req
        .pinned_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if trust_mode == "pinned_key" && pinned.is_none() {
        return Err(ApiError::bad_request(
            "pinned_key mode requires pinned_fingerprint",
        ));
    }
    if let Some(fp) = &pinned
        && !valid_fingerprint(fp)
    {
        return Err(ApiError::bad_request(
            "pinned_fingerprint must be sha256:<64 hex>",
        ));
    }
    let existing = state.store.list_app_sources().await.map_err(db_err)?;
    if existing.len() >= 20 {
        return Err(ApiError::conflict(
            "source_limit",
            "maximum 20 app sources allowed",
        ));
    }
    if existing
        .iter()
        .any(|s| s.url == url && s.git_ref.as_deref() == git_ref.as_deref() && s.kind == "custom")
    {
        return Err(ApiError::conflict(
            "already_exists",
            "app source with this URL/ref already exists",
        ));
    }
    let now = now_ms();
    let source_id = new_id();
    let auth_secret_id = match &auth_pair {
        Some((u, p)) => {
            Some(appstore::store_source_auth(&state, &source_id, u, p, Some(&auth.user_id)).await?)
        }
        None => None,
    };
    let row = AppSourceRow {
        id: source_id,
        name,
        kind: "custom".into(),
        url,
        git_ref,
        trust_mode,
        pinned_fingerprint: pinned,
        pending_fingerprint: None,
        auth_secret_id: auth_secret_id.clone(),
        enabled: req.enabled.unwrap_or(true),
        auto_sync: req.auto_sync.unwrap_or(false),
        sync_interval_hours: req.sync_interval_hours.unwrap_or(24).clamp(1, 720),
        last_sync_at: None,
        last_commit: None,
        last_index_sha256: None,
        last_error: None,
        created_by: Some(auth.user_id.clone()),
        created_at: now,
        updated_at: now,
    };
    if let Err(e) = state.store.insert_app_source(&row).await {
        if let Some(sid) = &auth_secret_id {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(db_err(e));
    }
    audit(
        &state,
        Some(&auth),
        "app_sources.create",
        Some("local"),
        Some("app_source"),
        Some(&row.id),
        "success",
        None,
        Some(json!({
            "name": row.name,
            "url": row.url,
            "trust_mode": row.trust_mode,
            "has_auth": row.auth_secret_id.is_some()
        })),
        Some(&headers),
    )
    .await;
    Ok(created(appstore::source_to_dto(&row, None)))
}

#[derive(Debug, Deserialize)]
pub struct UpdateSourceRequest {
    pub name: Option<String>,
    pub url: Option<String>,
    #[serde(rename = "ref", default)]
    pub git_ref: Option<String>,
    pub trust_mode: Option<String>,
    pub pinned_fingerprint: Option<String>,
    pub enabled: Option<bool>,
    pub auto_sync: Option<bool>,
    pub sync_interval_hours: Option<i64>,
    #[serde(default)]
    pub auth_username: Option<String>,
    #[serde(default)]
    pub auth_password: Option<String>,
    #[serde(default)]
    pub clear_auth: bool,
}

pub async fn sources_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateSourceRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_app_source(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app source not found"))?;
    let trust_mode = req
        .trust_mode
        .clone()
        .unwrap_or_else(|| row.trust_mode.clone());
    if !valid_trust_mode(&trust_mode) {
        return Err(ApiError::bad_request(
            "trust_mode must be pinned_key, tofu or allow_unsigned",
        ));
    }
    let pinned = match &req.pinned_fingerprint {
        Some(v) => Some(v.trim().to_string()).filter(|s| !s.is_empty()),
        None => row.pinned_fingerprint.clone(),
    };
    if let Some(fp) = &pinned
        && !valid_fingerprint(fp)
    {
        return Err(ApiError::bad_request(
            "pinned_fingerprint must be sha256:<64 hex>",
        ));
    }
    if trust_mode == "pinned_key" && pinned.is_none() {
        return Err(ApiError::bad_request(
            "pinned_key mode requires pinned_fingerprint",
        ));
    }
    ensure_official_update_allowed(&row, &req, &trust_mode, pinned.as_deref())?;
    if let Some(name) = req.name {
        let name = name.trim().to_string();
        if name.is_empty() || name.len() > 128 {
            return Err(ApiError::bad_request("invalid source name"));
        }
        row.name = name;
    }
    if let Some(url) = req.url {
        let url = url.trim().to_string();
        if !valid_source_url(&url) {
            return Err(ApiError::bad_request(
                "source url must be an https:// git repository",
            ));
        }
        if url != row.url {
            row.url = url;
            row.pending_fingerprint = None;
        }
    }
    if let Some(r) = req.git_ref {
        let r = r.trim().to_string();
        if !r.is_empty() && !appstore::valid_git_ref(&r) {
            return Err(ApiError::bad_request("invalid source ref"));
        }
        row.git_ref = if r.is_empty() { None } else { Some(r) };
    }
    let auth_pair = parse_auth_request(req.auth_username.clone(), req.auth_password.clone())?;
    if req.clear_auth && auth_pair.is_some() {
        return Err(ApiError::bad_request(
            "clear_auth cannot be combined with new credentials",
        ));
    }
    let old_secret = row.auth_secret_id.clone();
    let mut new_secret = None;
    if let Some((u, p)) = &auth_pair {
        let sid = appstore::store_source_auth(&state, &row.id, u, p, Some(&auth.user_id)).await?;
        new_secret = Some(sid.clone());
        row.auth_secret_id = Some(sid);
    } else if req.clear_auth {
        row.auth_secret_id = None;
    }
    if trust_mode != row.trust_mode {
        row.pending_fingerprint = None;
    }
    row.trust_mode = trust_mode;
    row.pinned_fingerprint = pinned;
    if let Some(v) = req.enabled {
        row.enabled = v;
    }
    if let Some(v) = req.auto_sync {
        row.auto_sync = v;
    }
    if let Some(v) = req.sync_interval_hours {
        row.sync_interval_hours = v.clamp(1, 720);
    }
    row.updated_at = now_ms();
    if let Err(e) = state.store.update_app_source(&row).await {
        if let Some(sid) = &new_secret {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(db_err(e));
    }
    if old_secret != row.auth_secret_id
        && let Some(old) = old_secret
    {
        let _ = state.store.delete_secret(&old).await;
    }
    audit(
        &state,
        Some(&auth),
        "app_sources.update",
        Some("local"),
        Some("app_source"),
        Some(&row.id),
        "success",
        None,
        Some(json!({
            "name": row.name,
            "enabled": row.enabled,
            "trust_mode": row.trust_mode,
            "has_auth": row.auth_secret_id.is_some()
        })),
        Some(&headers),
    )
    .await;
    let snaps = state
        .store
        .list_app_snapshots(&row.id)
        .await
        .map_err(db_err)?;
    let current = snaps
        .iter()
        .find(|s| s.status == "active")
        .or_else(|| snaps.iter().find(|s| s.status == "awaiting_trust"));
    Ok(Json(appstore::source_to_dto(&row, current)))
}

pub async fn sources_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_app_source(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app source not found"))?;
    if row.kind == "official" {
        return Err(ApiError::conflict(
            "official_source",
            "official source cannot be deleted; disable it instead",
        ));
    }
    let snaps = state.store.list_app_snapshots(&id).await.map_err(db_err)?;
    state.store.delete_app_source(&id).await.map_err(db_err)?;
    if let Some(secret_id) = &row.auth_secret_id {
        let _ = state.store.delete_secret(secret_id).await;
    }
    let root = PathBuf::from(&state.config.app_store.cache_dir).join("snapshots");
    for snap in snaps {
        let _ = std::fs::remove_dir_all(root.join(&snap.id));
    }
    audit(
        &state,
        Some(&auth),
        "app_sources.delete",
        Some("local"),
        Some("app_source"),
        Some(&id),
        "success",
        None,
        Some(json!({"name": row.name})),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn sources_sync(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_app_source(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app source not found"))?;
    if !row.enabled {
        return Err(ApiError::conflict("source_disabled", "source is disabled"));
    }
    let job_id = new_id();
    let now = now_ms();
    let job = JobRow {
        id: job_id.clone(),
        host_id: "local".into(),
        kind: "app-store.sync".into(),
        target_type: Some("app_source".into()),
        target_id: Some(id.clone()),
        status: "queued".into(),
        progress: Some(0),
        message: Some(format!("sync app source {}", row.name)),
        result_json: None,
        error_json: None,
        created_by: Some(auth.user_id.clone()),
        created_at: now,
        started_at: None,
        finished_at: None,
        params: json!({"source_id": id}),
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
        payload: json!({"job_id": job_id, "host_id": "local", "kind": "app-store.sync", "source_id": id, "status": "queued", "actor": auth.username}),
    });
    audit(
        &state,
        Some(&auth),
        "app_sources.sync",
        Some("local"),
        Some("app_source"),
        Some(&id),
        "success",
        None,
        Some(json!({"job_id": job_id})),
        Some(&headers),
    )
    .await;
    let mut resp = (StatusCode::ACCEPTED, Json(job_row_to_dto(&job))).into_response();
    if let Ok(v) = axum::http::header::HeaderValue::from_str(&format!("/api/v1/jobs/{job_id}")) {
        resp.headers_mut().insert(axum::http::header::LOCATION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
pub struct TrustRequest {
    pub fingerprint: String,
}

pub async fn sources_trust(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<TrustRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:manage")?;
    check_csrf(&auth, &headers)?;
    let fp = req.fingerprint.trim().to_string();
    if !valid_fingerprint(&fp) {
        return Err(ApiError::bad_request("fingerprint must be sha256:<64 hex>"));
    }
    let mut row = state
        .store
        .get_app_source(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app source not found"))?;
    if row.trust_mode != "tofu" {
        return Err(ApiError::conflict(
            "trust_mode",
            "fingerprint confirmation is only for tofu sources",
        ));
    }
    if row.pending_fingerprint.as_deref() != Some(fp.as_str()) {
        return Err(ApiError::bad_request(
            "fingerprint does not match the pending source fingerprint",
        ));
    }
    let snaps = state.store.list_app_snapshots(&id).await.map_err(db_err)?;
    let awaiting = snaps
        .iter()
        .find(|s| s.status == "awaiting_trust")
        .ok_or_else(|| ApiError::conflict("no_pending_snapshot", "no snapshot awaiting trust"))?;
    let now = now_ms();
    state
        .store
        .activate_app_snapshot(&id, &awaiting.id, now)
        .await
        .map_err(db_err)?;
    row.pinned_fingerprint = Some(fp);
    row.pending_fingerprint = None;
    row.last_error = None;
    row.last_sync_at = Some(now);
    row.updated_at = now;
    state.store.update_app_source(&row).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "app_sources.trust",
        Some("local"),
        Some("app_source"),
        Some(&id),
        "success",
        None,
        Some(json!({"fingerprint": row.pinned_fingerprint, "snapshot_id": awaiting.id})),
        Some(&headers),
    )
    .await;
    let current = state
        .store
        .list_app_snapshots(&id)
        .await
        .map_err(db_err)?
        .into_iter()
        .find(|s| s.status == "active");
    Ok(Json(appstore::source_to_dto(&row, current.as_ref())))
}

#[derive(Debug, Deserialize, Default)]
pub struct CatalogQuery {
    pub source_id: Option<String>,
    pub q: Option<String>,
    pub category: Option<String>,
}

pub async fn catalog_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<CatalogQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    let rows = state
        .store
        .list_catalog_cache_active(query.source_id.as_deref().filter(|s| !s.is_empty()))
        .await
        .map_err(db_err)?;
    let sources = state.store.list_app_sources().await.map_err(db_err)?;
    let source_map: BTreeMap<String, AppSourceRow> =
        sources.into_iter().map(|s| (s.id.clone(), s)).collect();
    let needle = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let category = query
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let grouped = appstore::catalog_key(&rows);
    let mut items = Vec::new();
    for ((source_id, app_id), versions) in grouped {
        let latest = versions.first();
        let Some(latest) = latest else { continue };
        if let Some(cat) = &category
            && !latest.categories.iter().any(|c| c == cat)
        {
            continue;
        }
        if let Some(n) = &needle {
            let hay = format!(
                "{} {} {}",
                latest.name,
                app_id,
                latest.summary.clone().unwrap_or_default()
            )
            .to_ascii_lowercase();
            if !hay.contains(n) {
                continue;
            }
        }
        let src = source_map.get(&source_id);
        items.push(json!({
            "source_id": source_id,
            "source_name": src.map(|s| s.name.clone()),
            "source_kind": src.map(|s| s.kind.clone()),
            "id": app_id,
            "name": latest.name,
            "summary": latest.summary,
            "categories": latest.categories,
            "latest_version": latest.version,
            "versions": versions.iter().map(|v| json!({
                "version": v.version,
                "deprecated": v.deprecated,
                "min_rspanel_version": v.min_rspanel_version,
                "signature_status": v.signature_status
            })).collect::<Vec<_>>(),
            "signature_status": latest.signature_status,
            "icon_path": latest.icon_path,
            "latest_snapshot_id": latest.snapshot_id,
            "deprecated": latest.deprecated
        }));
    }
    Ok(Json(json!({
        "items": items,
        "sources": source_map.values().map(|s| json!({
            "id": s.id, "name": s.name, "kind": s.kind, "trust_mode": s.trust_mode,
            "pinned_fingerprint": s.pinned_fingerprint, "pending_fingerprint": s.pending_fingerprint,
            "enabled": s.enabled, "last_error": s.last_error, "last_sync_at": s.last_sync_at
        })).collect::<Vec<_>>()
    })))
}

pub async fn catalog_detail(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((source_id, app_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    let rows = state
        .store
        .list_catalog_cache_active(Some(&source_id))
        .await
        .map_err(db_err)?;
    let versions: Vec<_> = rows.into_iter().filter(|r| r.app_id == app_id).collect();
    let Some(latest) = versions.first() else {
        return Err(ApiError::not_found("app not found in active catalog"));
    };
    let cache_root = PathBuf::from(&state.config.app_store.cache_dir).join("snapshots");
    let mut version_items = Vec::new();
    for row in &versions {
        let snap_dir = cache_root.join(&row.snapshot_id);
        let readme = std::fs::read_to_string(
            snap_dir
                .join("templates")
                .join(&row.app_id)
                .join(&row.version)
                .join("README.md"),
        )
        .ok();
        version_items.push(json!({
            "version": row.version,
            "deprecated": row.deprecated,
            "min_rspanel_version": row.min_rspanel_version,
            "manifest": row.manifest,
            "readme": readme,
            "manifest_sha256": row.manifest_sha256,
            "compose_sha256": row.compose_sha256,
            "signature_status": row.signature_status,
            "snapshot_id": row.snapshot_id
        }));
    }
    Ok(Json(json!({
        "source_id": source_id,
        "id": latest.app_id,
        "name": latest.name,
        "summary": latest.summary,
        "categories": latest.categories,
        "icon_path": latest.icon_path,
        "latest_version": latest.version,
        "versions": version_items
    })))
}

pub async fn catalog_icon(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((snapshot_id, app_id, version)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "apps:read")?;
    let safe_id = |v: &str| {
        !v.is_empty()
            && v.len() <= 128
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !safe_id(&snapshot_id) || !safe_id(&app_id) || !safe_id(&version) || app_id.contains("..") {
        return Err(ApiError::bad_request("invalid catalog icon parameters"));
    }
    let row = state
        .store
        .get_catalog_cache_row(&snapshot_id, &app_id, &version)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app catalog entry not found"))?;
    let Some(icon) = row.icon_path.as_deref() else {
        return Err(ApiError::not_found("app has no icon"));
    };
    let file_name = match icon {
        "icon.svg" => "icon.svg",
        "icon.png" => "icon.png",
        "icon.webp" => "icon.webp",
        "icon.jpg" => "icon.jpg",
        other => {
            let prefix = format!("templates/{}/{}/", row.app_id, row.version);
            match other.strip_prefix(&prefix) {
                Some("icon.svg") => "icon.svg",
                Some("icon.png") => "icon.png",
                Some("icon.webp") => "icon.webp",
                Some("icon.jpg") => "icon.jpg",
                _ => return Err(ApiError::not_found("app icon unavailable")),
            }
        }
    };
    let path = PathBuf::from(&state.config.app_store.cache_dir)
        .join("snapshots")
        .join(&snapshot_id)
        .join("templates")
        .join(&row.app_id)
        .join(&row.version)
        .join(file_name);
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|_| ApiError::not_found("app icon unavailable"))?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 512 * 1024 {
        return Err(ApiError::not_found("app icon unavailable"));
    }
    let bytes = std::fs::read(&path).map_err(|_| ApiError::not_found("app icon unavailable"))?;
    let content_type = match file_name {
        "icon.svg" => "image/svg+xml",
        "icon.png" => "image/png",
        "icon.webp" => "image/webp",
        _ => "image/jpeg",
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "private, max-age=300")
        .header("x-content-type-options", "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'",
        )
        .body(Body::from(bytes))
        .map_err(|e| ApiError::internal(e.to_string()))
}
