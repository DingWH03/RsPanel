//! Plugin lifecycle, RPC and sandboxed UI hosting handlers.
use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_plugin::package::{PackageLimits, unpack_package, write_package_files};
use rspanel_plugin::runtime::PluginResponse;
use rspanel_plugin::{
    PluginError, PluginManifest, SignatureStatus, issue_ui_ticket, verify_ui_ticket,
};
use rspanel_proto::{EventEnvelope, PluginDto};
use rspanel_storage::{AuditRow, PluginRow};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::http_util::AuthUser;
use crate::http_util::*;
use crate::plugins::{
    build_callbacks_for_auth, has_permission, map_plugin_error, plugin_root, signature_status_str,
    trusted_keys,
};
use crate::state::AppState;

fn plugin_manifest(row: &PluginRow) -> Result<PluginManifest, ApiError> {
    serde_json::from_str(&row.manifest_json)
        .map_err(|e| ApiError::internal(format!("invalid stored plugin manifest: {e}")))
}

fn plugin_dto(row: &PluginRow) -> Result<PluginDto, ApiError> {
    let manifest = plugin_manifest(row)?;
    Ok(PluginDto {
        id: row.id.clone(),
        name: row.name.clone(),
        version: row.version.clone(),
        status: row.status.clone(),
        signature_status: row.signature_status.clone(),
        permissions: row.permissions.clone(),
        declared_permissions: manifest.permissions.clone(),
        manifest: serde_json::to_value(&manifest).unwrap_or(Value::Null),
        package_hash: row.package_hash.clone(),
        last_error: row.last_error.clone(),
        source: row.source.clone(),
        installed_at: row.installed_at,
        enabled_at: row.enabled_at,
        updated_at: row.updated_at,
    })
}

async fn plugin_dto_by_id(state: &AppState, id: &str) -> Result<PluginDto, ApiError> {
    let row = state
        .store
        .get_plugin(id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    plugin_dto(&row)
}

pub async fn plugins_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:read")?;
    let rows = state.store.list_plugins().await.map_err(db_err)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(plugin_dto(&row)?);
    }
    Ok(Json(
        json!({ "items": items, "runtime_enabled": state.config.plugin.enabled }),
    ))
}

fn decode_package_base64(raw: &str) -> Result<Vec<u8>, ApiError> {
    if raw.len() > 48 * 1024 * 1024 {
        return Err(ApiError::bad_request("package_base64 too large"));
    }
    base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .map_err(|_| ApiError::bad_request("invalid package_base64"))
}

async fn unpack_request(
    state: &AppState,
    package_base64: &str,
) -> Result<rspanel_plugin::package::PluginPackage, ApiError> {
    let bytes = decode_package_base64(package_base64)?;
    let keys = trusted_keys(&state.config)
        .map_err(|e| ApiError::internal(format!("plugin trusted keys configuration error: {e}")))?;
    let limits = PackageLimits::default();
    tokio::task::spawn_blocking(move || unpack_package(&bytes, &keys, &limits))
        .await
        .map_err(|e| ApiError::internal(format!("plugin unpack task failed: {e}")))?
        .map_err(map_plugin_error)
}

fn validate_granted(
    manifest: &PluginManifest,
    requested: &[String],
) -> Result<Vec<String>, ApiError> {
    let declared: BTreeSet<&str> = manifest.permissions.iter().map(String::as_str).collect();
    let mut granted = BTreeSet::new();
    for p in requested {
        if !declared.contains(p.as_str()) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "plugin_permission_not_declared",
                format!("permission not declared in manifest: {p}"),
            ));
        }
        granted.insert(p.clone());
    }
    Ok(granted.into_iter().collect())
}

fn emit_plugin_status(state: &AppState, plugin_id: &str, status: &str, version: &str) {
    state.events.publish(EventEnvelope {
        topic: "plugins".into(),
        event_type: "plugin.status".into(),
        ts: now_ms(),
        payload: json!({
            "plugin_id": plugin_id,
            "status": status,
            "version": version,
            "host_id": "local"
        }),
    });
}

#[allow(clippy::too_many_arguments)]
async fn audit_plugin(
    state: &AppState,
    auth: &AuthUser,
    action: &str,
    plugin_id: Option<&str>,
    result: &str,
    error_code: Option<&str>,
    detail: Value,
    headers: &HeaderMap,
) {
    audit(
        state,
        Some(auth),
        action,
        Some("local"),
        Some("plugin"),
        plugin_id,
        result,
        error_code,
        Some(detail),
        Some(headers),
    )
    .await;
}

#[derive(Debug, Deserialize)]
pub struct PackageInspectRequest {
    pub package_base64: String,
}

pub async fn plugin_inspect(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<PackageInspectRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    let pkg = unpack_request(&state, &req.package_base64).await?;
    Ok(Json(json!({
        "manifest": serde_json::to_value(&pkg.manifest).unwrap_or(Value::Null),
        "declared_permissions": pkg.manifest.permissions,
        "package_hash": pkg.package_hash,
        "signature_status": signature_status_str(pkg.signature_status),
        "ui_entry": pkg.manifest.ui.as_ref().and_then(|u| u.entry.clone()),
        "files": pkg.files.keys().collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
pub struct PackageInstallRequest {
    pub package_base64: String,
    #[serde(default)]
    pub confirm_unsigned: bool,
    #[serde(default)]
    pub granted_permissions: Vec<String>,
}

pub async fn plugin_install(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<PackageInstallRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    if !state.config.plugin.enabled {
        return Err(ApiError::forbidden(
            "plugin runtime is disabled in server config",
        ));
    }
    let pkg = unpack_request(&state, &req.package_base64).await?;
    if pkg.signature_status == SignatureStatus::Unsigned && !req.confirm_unsigned {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "unsigned_confirmation_required",
            "plugin package is unsigned; pass confirm_unsigned=true after explicit review",
        ));
    }
    let granted = validate_granted(&pkg.manifest, &req.granted_permissions)?;
    if state
        .store
        .get_plugin(&pkg.manifest.id)
        .await
        .map_err(db_err)?
        .is_some()
    {
        return Err(ApiError::conflict(
            "plugin_exists",
            "plugin is already installed; use upgrade",
        ));
    }
    let root = plugin_root(&state.config);
    let manifest = pkg.manifest.clone();
    let files = pkg.files.clone();
    let plugin_id = manifest.id.clone();
    let version = manifest.version.clone();
    let root_clone = root.clone();
    let id_clone = plugin_id.clone();
    let ver_clone = version.clone();
    let written = tokio::task::spawn_blocking(move || {
        write_package_files(&root_clone, &id_clone, &ver_clone, &files)
    })
    .await
    .map_err(|e| ApiError::internal(format!("plugin install task failed: {e}")))?
    .map_err(map_plugin_error)?;
    let _ = written;
    let now = now_ms();
    let row = PluginRow {
        id: plugin_id.clone(),
        name: manifest.name.clone(),
        version: version.clone(),
        manifest_json: serde_json::to_string(&manifest)
            .map_err(|e| ApiError::internal(e.to_string()))?,
        package_hash: pkg.package_hash.clone(),
        status: "installed".into(),
        signature_status: signature_status_str(pkg.signature_status).into(),
        last_error: None,
        source: "upload".into(),
        permissions: granted.clone(),
        installed_at: now,
        enabled_at: None,
        updated_at: now,
    };
    if let Err(e) = state.store.insert_plugin(&row).await {
        let _ = std::fs::remove_dir_all(root.join(&plugin_id));
        return Err(db_err(e));
    }
    if let Err(e) = state
        .store
        .replace_plugin_permissions(&plugin_id, &granted, Some(&auth.user_id))
        .await
    {
        let _ = state.store.delete_plugin(&plugin_id, false).await;
        let _ = std::fs::remove_dir_all(root.join(&plugin_id));
        return Err(db_err(e));
    }
    audit_plugin(
        &state,
        &auth,
        "plugins.install",
        Some(&plugin_id),
        "success",
        None,
        json!({
            "version": version,
            "package_hash": pkg.package_hash,
            "signature_status": signature_status_str(pkg.signature_status),
            "granted_permissions": granted,
        }),
        &headers,
    )
    .await;
    emit_plugin_status(&state, &plugin_id, "installed", &version);
    let dto = plugin_dto_by_id(&state, &plugin_id).await?;
    Ok((StatusCode::CREATED, Json(dto)).into_response())
}

pub async fn plugin_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<PackageInstallRequest>,
) -> Result<Json<PluginDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    if !state.config.plugin.enabled {
        return Err(ApiError::forbidden(
            "plugin runtime is disabled in server config",
        ));
    }
    let row = state
        .store
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    let old_manifest = plugin_manifest(&row)?;
    let pkg = unpack_request(&state, &req.package_base64).await?;
    if pkg.manifest.id != id {
        return Err(ApiError::bad_request(
            "package plugin id does not match target plugin",
        ));
    }
    if !rspanel_plugin::version_is_newer(&pkg.manifest.version, &row.version) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "plugin_version_not_newer",
            format!(
                "new version {} must be greater than installed {}",
                pkg.manifest.version, row.version
            ),
        ));
    }
    if pkg.signature_status == SignatureStatus::Unsigned && !req.confirm_unsigned {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "unsigned_confirmation_required",
            "plugin package is unsigned; pass confirm_unsigned=true after explicit review",
        ));
    }
    let granted = validate_granted(&pkg.manifest, &req.granted_permissions)?;
    let new_permissions: Vec<String> = pkg
        .manifest
        .permissions
        .iter()
        .filter(|p| !old_manifest.permissions.contains(p))
        .cloned()
        .collect();
    let missing: Vec<&String> = new_permissions
        .iter()
        .filter(|p| !granted.contains(p))
        .collect();
    if !missing.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "plugin_new_permissions_require_grant",
            format!(
                "new permissions must be explicitly granted: {}",
                missing
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    let was_enabled = row.status == "enabled";
    let manager = state.plugins.clone();
    let wasm = pkg.wasm.clone();
    let memory = pkg.manifest.limits.memory_mb;
    let timeout = pkg.manifest.limits.timeout_ms;
    let loaded =
        tokio::task::spawn_blocking(move || manager.load_component(&wasm, memory, timeout))
            .await
            .map_err(|e| ApiError::internal(format!("plugin load task failed: {e}")))?
            .map_err(map_plugin_error)?;
    if was_enabled {
        let callbacks = build_callbacks_for_auth(&state, &id, granted.clone(), &auth);
        let loaded_clone = loaded.clone();
        let config_json = json!({
            "plugin_id": &id,
            "version": &pkg.manifest.version,
            "permissions": &granted,
        })
        .to_string();
        tokio::task::spawn_blocking(move || loaded_clone.call_init(callbacks, &config_json))
            .await
            .map_err(|e| ApiError::internal(format!("plugin init task failed: {e}")))?
            .map_err(map_plugin_error)?;
    }
    let root = plugin_root(&state.config);
    let new_version = pkg.manifest.version.clone();
    let files = pkg.files.clone();
    let root_clone = root.clone();
    let id_clone = id.clone();
    let ver_clone = new_version.clone();
    let target_dir = tokio::task::spawn_blocking(move || {
        write_package_files(&root_clone, &id_clone, &ver_clone, &files)
    })
    .await
    .map_err(|e| ApiError::internal(format!("plugin write task failed: {e}")))?
    .map_err(map_plugin_error)?;
    let now = now_ms();
    let new_status = if was_enabled {
        "enabled".to_string()
    } else if row.status == "error" {
        "disabled".to_string()
    } else {
        row.status.clone()
    };
    let new_row = PluginRow {
        id: id.clone(),
        name: pkg.manifest.name.clone(),
        version: new_version.clone(),
        manifest_json: serde_json::to_string(&pkg.manifest)
            .map_err(|e| ApiError::internal(e.to_string()))?,
        package_hash: pkg.package_hash.clone(),
        status: new_status.clone(),
        signature_status: signature_status_str(pkg.signature_status).into(),
        last_error: None,
        source: row.source.clone(),
        permissions: granted.clone(),
        installed_at: row.installed_at,
        enabled_at: if was_enabled { Some(now) } else { None },
        updated_at: now,
    };
    if let Err(e) = state.store.update_plugin_metadata(&new_row).await {
        let _ = std::fs::remove_dir_all(&target_dir);
        return Err(db_err(e));
    }
    if let Err(e) = state
        .store
        .replace_plugin_permissions(&id, &granted, Some(&auth.user_id))
        .await
    {
        let _ = std::fs::remove_dir_all(&target_dir);
        return Err(db_err(e));
    }
    if was_enabled {
        state.plugins.store_loaded(&id, loaded);
    }
    if row.version != new_version {
        let old_dir = root.join(&id).join(&row.version);
        if old_dir.starts_with(&root) {
            let _ = std::fs::remove_dir_all(old_dir);
        }
    }
    audit_plugin(
        &state,
        &auth,
        "plugins.upgrade",
        Some(&id),
        "success",
        None,
        json!({
            "from_version": row.version,
            "to_version": new_version,
            "package_hash": pkg.package_hash,
            "signature_status": signature_status_str(pkg.signature_status),
            "granted_permissions": granted,
            "new_permissions": new_permissions,
        }),
        &headers,
    )
    .await;
    emit_plugin_status(&state, &id, &new_status, &new_version);
    plugin_dto_by_id(&state, &id).await.map(Json)
}

async fn load_plugin_from_disk(
    state: &Arc<AppState>,
    row: &PluginRow,
    granted: &[String],
    auth: &AuthUser,
) -> Result<Arc<rspanel_plugin::runtime::LoadedPlugin>, ApiError> {
    let manifest = plugin_manifest(row)?;
    let wasm_path = plugin_root(&state.config)
        .join(&row.id)
        .join(&row.version)
        .join("plugin.wasm");
    let wasm = std::fs::read(&wasm_path)
        .map_err(|e| ApiError::internal(format!("read plugin.wasm failed: {e}")))?;
    let manager = state.plugins.clone();
    let memory = manifest.limits.memory_mb;
    let timeout = manifest.limits.timeout_ms;
    let loaded =
        tokio::task::spawn_blocking(move || manager.load_component(&wasm, memory, timeout))
            .await
            .map_err(|e| ApiError::internal(format!("plugin load task failed: {e}")))?
            .map_err(map_plugin_error)?;
    let callbacks = build_callbacks_for_auth(state, &row.id, granted.to_vec(), auth);
    let loaded_clone = loaded.clone();
    let config_json = json!({
        "plugin_id": &row.id,
        "version": &row.version,
        "permissions": granted,
    })
    .to_string();
    tokio::task::spawn_blocking(move || loaded_clone.call_init(callbacks, &config_json))
        .await
        .map_err(|e| ApiError::internal(format!("plugin init task failed: {e}")))?
        .map_err(map_plugin_error)?;
    Ok(loaded)
}

pub async fn plugin_enable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<PluginDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    if !state.config.plugin.enabled {
        return Err(ApiError::forbidden(
            "plugin runtime is disabled in server config",
        ));
    }
    let row = state
        .store
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    if row.status == "enabled" && state.plugins.is_loaded(&id) {
        return plugin_dto_by_id(&state, &id).await.map(Json);
    }
    let loaded = match load_plugin_from_disk(&state, &row, &row.permissions, &auth).await {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("{}: {}", e.code, e.detail);
            let _ = state
                .store
                .update_plugin_status(&id, "error", Some(&msg), None)
                .await;
            state.plugins.unload(&id);
            audit_plugin(
                &state,
                &auth,
                "plugins.enable",
                Some(&id),
                "failure",
                Some(&e.code),
                json!({"version": row.version}),
                &headers,
            )
            .await;
            return Err(e);
        }
    };
    state.plugins.store_loaded(&id, loaded);
    state
        .store
        .update_plugin_status(&id, "enabled", None, Some(now_ms()))
        .await
        .map_err(db_err)?;
    audit_plugin(
        &state,
        &auth,
        "plugins.enable",
        Some(&id),
        "success",
        None,
        json!({"version": row.version}),
        &headers,
    )
    .await;
    emit_plugin_status(&state, &id, "enabled", &row.version);
    plugin_dto_by_id(&state, &id).await.map(Json)
}

pub async fn plugin_disable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<PluginDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    state.plugins.unload(&id);
    state
        .store
        .update_plugin_status(&id, "disabled", None, None)
        .await
        .map_err(db_err)?;
    audit_plugin(
        &state,
        &auth,
        "plugins.disable",
        Some(&id),
        "success",
        None,
        json!({"version": row.version}),
        &headers,
    )
    .await;
    emit_plugin_status(&state, &id, "disabled", &row.version);
    plugin_dto_by_id(&state, &id).await.map(Json)
}

pub async fn plugin_reload(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<PluginDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    if row.status != "enabled" {
        return Err(ApiError::conflict(
            "plugin_not_enabled",
            "enable the plugin before reloading",
        ));
    }
    state.plugins.unload(&id);
    let loaded = match load_plugin_from_disk(&state, &row, &row.permissions, &auth).await {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("{}: {}", e.code, e.detail);
            let _ = state
                .store
                .update_plugin_status(&id, "error", Some(&msg), None)
                .await;
            audit_plugin(
                &state,
                &auth,
                "plugins.reload",
                Some(&id),
                "failure",
                Some(&e.code),
                json!({"version": row.version}),
                &headers,
            )
            .await;
            emit_plugin_status(&state, &id, "error", &row.version);
            return Err(e);
        }
    };
    state.plugins.store_loaded(&id, loaded);
    state
        .store
        .update_plugin_status(&id, "enabled", None, Some(now_ms()))
        .await
        .map_err(db_err)?;
    audit_plugin(
        &state,
        &auth,
        "plugins.reload",
        Some(&id),
        "success",
        None,
        json!({"version": row.version}),
        &headers,
    )
    .await;
    plugin_dto_by_id(&state, &id).await.map(Json)
}

#[derive(Debug, Deserialize)]
pub struct PermissionsUpdateRequest {
    pub permissions: Vec<String>,
}

pub async fn plugin_permissions_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<PermissionsUpdateRequest>,
) -> Result<Json<PluginDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    let manifest = plugin_manifest(&row)?;
    let granted = validate_granted(&manifest, &req.permissions)?;
    let old: BTreeSet<String> = row.permissions.iter().cloned().collect();
    let new: BTreeSet<String> = granted.iter().cloned().collect();
    let added: Vec<String> = new.difference(&old).cloned().collect();
    let removed: Vec<String> = old.difference(&new).cloned().collect();
    state
        .store
        .replace_plugin_permissions(&id, &granted, Some(&auth.user_id))
        .await
        .map_err(db_err)?;
    if !added.is_empty() || removed.is_empty() {
        audit_plugin(
            &state,
            &auth,
            "plugins.grant",
            Some(&id),
            "success",
            None,
            json!({"added": added, "permissions": granted}),
            &headers,
        )
        .await;
    }
    if !removed.is_empty() {
        audit_plugin(
            &state,
            &auth,
            "plugins.revoke",
            Some(&id),
            "success",
            None,
            json!({"removed": removed, "permissions": granted}),
            &headers,
        )
        .await;
    }
    plugin_dto_by_id(&state, &id).await.map(Json)
}

#[derive(Debug, Deserialize, Default)]
pub struct UninstallQuery {
    pub confirm: Option<bool>,
    pub purge_data: Option<bool>,
}

pub async fn plugin_uninstall(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<UninstallQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:manage")?;
    check_csrf(&auth, &headers)?;
    if q.confirm != Some(true) {
        return Err(ApiError::bad_request(
            "confirm=true is required to uninstall a plugin",
        ));
    }
    let row = state
        .store
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    let purge = q.purge_data.unwrap_or(false);
    state.plugins.unload(&id);
    let root = plugin_root(&state.config);
    let dir = root.join(&id);
    if dir.starts_with(&root) {
        let _ = std::fs::remove_dir_all(&dir);
    }
    state
        .store
        .delete_plugin(&id, purge)
        .await
        .map_err(db_err)?;
    audit_plugin(
        &state,
        &auth,
        "plugins.uninstall",
        Some(&id),
        "success",
        None,
        json!({"version": row.version, "purge_data": purge}),
        &headers,
    )
    .await;
    emit_plugin_status(&state, &id, "uninstalled", &row.version);
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Deserialize)]
pub struct PluginRpcRequest {
    pub method: String,
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub host_id: Option<String>,
}

pub async fn plugin_rpc(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<PluginRpcRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "plugins:read")?;
    check_csrf(&auth, &headers)?;
    let row = state
        .store
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    if row.status != "enabled" {
        return Err(ApiError::conflict(
            "plugin_disabled",
            "plugin is not enabled",
        ));
    }
    if let Some(h) = &req.host_id
        && h != "local"
    {
        return Err(ApiError::not_found("host not found").with_host(h));
    }
    let loaded = state.plugins.get_loaded(&id).ok_or_else(|| {
        ApiError::conflict("plugin_not_loaded", "plugin is not loaded; reload it")
    })?;
    let method = req.method.trim().to_string();
    if method.is_empty() || method.len() > 128 {
        return Err(ApiError::bad_request("invalid plugin rpc method"));
    }
    let payload_json = if req.payload.is_null() {
        "{}".to_string()
    } else {
        serde_json::to_string(&req.payload).map_err(|e| ApiError::bad_request(e.to_string()))?
    };
    if payload_json.len() > 256 * 1024 {
        return Err(ApiError::bad_request("plugin rpc payload exceeds 256 KiB"));
    }
    let callbacks = build_callbacks_for_auth(&state, &id, row.permissions.clone(), &auth);
    let loaded_clone = loaded.clone();
    let method_clone = method.clone();
    let host_id = req.host_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        loaded_clone.call_handle(callbacks, &method_clone, &payload_json, host_id.as_deref())
    })
    .await
    .map_err(|e| ApiError::internal(format!("plugin rpc task failed: {e}")))?;
    match result {
        Ok(resp) => {
            audit_plugin(
                &state,
                &auth,
                "plugins.rpc",
                Some(&id),
                "success",
                None,
                json!({"method": method, "host_id": req.host_id, "plugin_status": resp.status}),
                &headers,
            )
            .await;
            Ok(Json(rpc_json(&resp)))
        }
        Err(PluginError::GuestError(msg)) => {
            audit_plugin(
                &state,
                &auth,
                "plugins.rpc",
                Some(&id),
                "failure",
                Some("plugin_error"),
                json!({"method": method, "host_id": req.host_id}),
                &headers,
            )
            .await;
            Err(map_plugin_error(PluginError::GuestError(msg)))
        }
        Err(err) => {
            let code = match &err {
                PluginError::ResourceLimit(_) => "plugin_resource_limit",
                PluginError::Runtime(_) => "plugin_error",
                _ => "plugin_error",
            };
            let detail = err.to_string();
            audit_plugin(
                &state,
                &auth,
                "plugins.rpc",
                Some(&id),
                "failure",
                Some(code),
                json!({"method": method, "host_id": req.host_id}),
                &headers,
            )
            .await;
            let _ = state
                .store
                .update_plugin_status(&id, "error", Some(&detail), None)
                .await;
            state.plugins.unload(&id);
            let auto_detail = json!({
                "plugin_id": id,
                "reason": detail,
                "auto": true,
            });
            let auto_audit = AuditRow {
                id: new_id(),
                ts: now_ms(),
                host_id: Some("local".into()),
                actor_type: "system".into(),
                actor_id: None,
                actor_name: "plugin-runtime".into(),
                action: "plugins.disable".into(),
                resource_type: Some("plugin".into()),
                resource_id: Some(id.clone()),
                result: "success".into(),
                error_code: Some(code.into()),
                source_ip: None,
                request_id: None,
                job_id: None,
                detail: Some(auto_detail),
            };
            let _ = state.store.insert_audit(&auto_audit).await;
            emit_plugin_status(&state, &id, "error", &row_version(&state, &id).await);
            Err(map_plugin_error(err))
        }
    }
}

fn rpc_json(resp: &PluginResponse) -> Value {
    let payload: Value = serde_json::from_str(&resp.payload_json)
        .unwrap_or_else(|_| Value::String(resp.payload_json.clone()));
    json!({"status": resp.status, "payload": payload})
}

async fn row_version(state: &AppState, id: &str) -> String {
    state
        .store
        .get_plugin(id)
        .await
        .ok()
        .flatten()
        .map(|r| r.version)
        .unwrap_or_default()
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
        .get_plugin(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    if plugin.status != "enabled" {
        return Err(ApiError::conflict(
            "plugin_disabled",
            "plugin must be enabled to issue a UI ticket",
        ));
    }
    let expires_at = now_ms() + 5 * 60_000;
    let ticket = issue_ui_ticket(
        &state.master_key,
        &auth.user_id,
        &plugin.id,
        &plugin.version,
        "local",
        expires_at,
    );
    Ok(Json(json!({
        "ticket": ticket,
        "expires_at": expires_at,
        "plugin_id": plugin.id,
        "version": plugin.version,
    })))
}

#[derive(Debug, Deserialize)]
pub struct UiFileQuery {
    pub ticket: Option<String>,
}

fn safe_ui_path(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 240
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c == '\0')
    {
        return None;
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        parts.push(part);
    }
    let normalized = parts.join("/");
    if normalized.starts_with("ui/") || normalized.starts_with("assets/") {
        Some(normalized)
    } else {
        None
    }
}

pub async fn plugin_ui_file(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((plugin_id, version, path)): Path<(String, String, String)>,
    Query(q): Query<UiFileQuery>,
) -> Result<Response, ApiError> {
    let ticket = q
        .ticket
        .ok_or_else(|| ApiError::forbidden("missing plugin UI ticket"))?;
    let (user_id, pid, ver, host_id) = verify_ui_ticket(&state.master_key, &ticket, now_ms())
        .map_err(|e| ApiError::forbidden(e.to_string()))?;
    if pid != plugin_id || ver != version || host_id != "local" {
        return Err(ApiError::forbidden(
            "plugin UI ticket does not match resource",
        ));
    }
    let user = state
        .store
        .get_user_by_id(&user_id)
        .await
        .map_err(db_err)?
        .filter(|u| u.status == "active")
        .ok_or_else(|| ApiError::forbidden("plugin UI ticket user is inactive"))?;
    let user_permissions = state
        .store
        .user_permissions(&user.id)
        .await
        .map_err(db_err)?;
    if !has_permission(&user_permissions, "plugins:read") {
        return Err(ApiError::forbidden("user lacks plugins:read"));
    }
    let plugin = state
        .store
        .get_plugin(&plugin_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("plugin not found"))?;
    if plugin.status != "enabled" || plugin.version != version {
        return Err(ApiError::forbidden("plugin is not enabled at this version"));
    }
    let rel = safe_ui_path(&path).ok_or_else(|| ApiError::bad_request("invalid plugin UI path"))?;
    let root = plugin_root(&state.config);
    let full = root.join(&plugin_id).join(&version).join(&rel);
    if !full.starts_with(&root) {
        return Err(ApiError::bad_request("invalid plugin UI path"));
    }
    let meta =
        std::fs::metadata(&full).map_err(|_| ApiError::not_found("plugin UI file not found"))?;
    if !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
        return Err(ApiError::not_found("plugin UI file not found"));
    }
    let bytes = std::fs::read(&full).map_err(|e| ApiError::internal(e.to_string()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let etag = format!("\"{}\"", hex::encode(hasher.finalize()));
    let mime = mime_guess::from_path(&rel)
        .first_or_octet_stream()
        .to_string();
    let is_html = mime == "text/html";
    let cache = if is_html {
        "no-store"
    } else {
        "private, no-cache"
    };
    let mut out_headers = HeaderMap::new();
    out_headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_str(&mime)
            .unwrap_or_else(|_| header::HeaderValue::from_static("application/octet-stream")),
    );
    out_headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static(cache),
    );
    if let Ok(v) = header::HeaderValue::from_str(&etag) {
        out_headers.insert(header::ETAG, v.clone());
        if headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == etag || v.trim() == "*")
        {
            return Ok((StatusCode::NOT_MODIFIED, out_headers).into_response());
        }
    }
    out_headers.insert(
        "content-security-policy",
        header::HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'",
        ),
    );
    out_headers.insert(
        "x-content-type-options",
        header::HeaderValue::from_static("nosniff"),
    );
    out_headers.insert(
        "referrer-policy",
        header::HeaderValue::from_static("no-referrer"),
    );
    let _ = user;
    Ok((StatusCode::OK, out_headers, bytes).into_response())
}
