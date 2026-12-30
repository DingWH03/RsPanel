//! Compose stack and app-store installation lifecycle (server side).
//!
//! Secrets are encrypted into the `secrets` table before a Job is queued; Job
//! params only carry stack IDs and rollback metadata (never plaintext).
use crate::http_util::{ApiError, db_err};
use crate::state::AppState;
use crate::totp;
use axum::http::StatusCode;
use base64::Engine;
use rand::RngCore;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_stack::{parse_variables, render_template, resolve_values, validate_compose};
use rspanel_storage::{
    AppCatalogCacheRow, AppSourceSnapshotRow, AppStackRow, AppStackVariableRow, JobRow,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

const CURRENT_SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

fn validation_err(msg: impl Into<String>) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_failed",
        msg.into(),
    )
}

fn stack_job_err(code: &str, msg: impl Into<String>) -> Value {
    json!({"code": code, "message": msg.into()})
}

fn valid_stack_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\' || c == '\0')
}

pub fn parse_semver(v: &str) -> Option<(u64, u64, u64, u8, String)> {
    let (core, rest) = match v.split_once('-') {
        Some((c, r)) => (c, Some(r)),
        None => (v, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let major = parts[0].parse().ok()?;
    let minor = parts[1].parse().ok()?;
    let patch = parts[2].parse().ok()?;
    let (pre_flag, pre) = match rest {
        Some(r) => (0u8, r.to_string()),
        None => (1u8, String::new()),
    };
    Some((major, minor, patch, pre_flag, pre))
}

fn version_newer(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(a), Some(b)) => (a.0, a.1, a.2, a.3, &a.4) > (b.0, b.1, b.2, b.3, &b.4),
        _ => false,
    }
}

fn check_min_server_version(min: &str) -> Result<(), ApiError> {
    let min_parsed = parse_semver(min)
        .ok_or_else(|| validation_err(format!("invalid min_rspanel_version: {min}")))?;
    let cur = parse_semver(CURRENT_SERVER_VERSION)
        .ok_or_else(|| ApiError::internal("invalid server semver"))?;
    let min_release = (min_parsed.0, min_parsed.1, min_parsed.2, min_parsed.3);
    let cur_release = (cur.0, cur.1, cur.2, cur.3);
    if min_release > cur_release {
        return Err(validation_err(format!(
            "app requires RsPanel >= {min} (current {CURRENT_SERVER_VERSION})"
        )));
    }
    Ok(())
}

fn secret_aad(stack_id: &str, key: &str) -> String {
    format!("app_stack:{stack_id}:{key}")
}

fn generate_secret_value(min_length: usize) -> String {
    let target = min_length.max(24);
    let bytes_len = ((target * 3) / 4 + 3).max(24);
    let mut bytes = vec![0u8; bytes_len];
    rand::thread_rng().fill_bytes(&mut bytes);
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&bytes);
    encoded
        .chars()
        .take(target.max(encoded.len().min(target)))
        .collect()
}

async fn create_secret_row(
    state: &AppState,
    stack_id: &str,
    key: &str,
    plaintext: &str,
    actor: Option<&str>,
) -> Result<String, ApiError> {
    let id = new_id();
    let aad = secret_aad(stack_id, key);
    let (ct, nonce) = totp::encrypt_secret(&state.master_key, &aad, plaintext)
        .map_err(|e| ApiError::internal(format!("secret encryption failed: {e}")))?;
    state
        .store
        .create_secret(
            &id,
            &format!("app_stack:{stack_id}:{key}"),
            "app_stack_variable",
            &ct,
            &nonce,
            1,
            &aad,
            actor,
        )
        .await
        .map_err(db_err)?;
    Ok(id)
}

async fn decrypt_secret_row(
    state: &AppState,
    stack_id: &str,
    key: &str,
    secret_id: &str,
) -> Result<String, ApiError> {
    let row = state
        .store
        .get_secret(secret_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::internal("referenced stack secret is missing"))?;
    let aad = secret_aad(stack_id, key);
    if row.aad != aad {
        return Err(ApiError::internal("stack secret AAD mismatch"));
    }
    totp::decrypt_secret(&state.master_key, &aad, &row.ciphertext, &row.nonce)
        .map_err(|e| ApiError::internal(format!("secret decryption failed: {e}")))
}

struct BuiltVariables {
    rows: Vec<AppStackVariableRow>,
    created_secret_ids: Vec<String>,
    obsolete_secret_ids: Vec<String>,
}

async fn build_variables(
    state: &AppState,
    stack_id: &str,
    manifest: &Value,
    provided: &Map<String, Value>,
    existing: &[AppStackVariableRow],
    actor: Option<&str>,
) -> Result<BuiltVariables, ApiError> {
    let defs = parse_variables(manifest).map_err(|e| validation_err(e.to_string()))?;
    let existing_map: HashMap<&str, &AppStackVariableRow> =
        existing.iter().map(|v| (v.var_key.as_str(), v)).collect();
    let mut provided_for_resolve: Map<String, Value> = Map::new();
    let mut created_secret_ids = Vec::new();
    let mut new_secret_ids: HashMap<String, String> = HashMap::new();
    let mut reused_secret_ids: HashSet<String> = HashSet::new();
    let result: Result<(), ApiError> = async {
        for def in &defs {
            let raw_provided = provided.get(&def.key).filter(|v| !v.is_null());
            let is_blank_secret = def.kind == rspanel_stack::VarType::Secret
                && raw_provided
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.is_empty());
            let provided_effective = raw_provided.filter(|_| !is_blank_secret);
            if let Some(val) = provided_effective {
                if def.kind == rspanel_stack::VarType::Secret {
                    let s = val.as_str().ok_or_else(|| {
                        validation_err(format!("variable {} must be a string", def.key))
                    })?;
                    if s.is_empty() && def.generate {
                        // fall through to generation below
                    } else {
                        if s.chars()
                            .any(|c| c == '\'' || c == '\n' || c == '\r' || c == '\0')
                        {
                            return Err(validation_err(format!(
                                "variable {} contains disallowed characters for a secret",
                                def.key
                            )));
                        }
                        let sid = create_secret_row(state, stack_id, &def.key, s, actor).await?;
                        created_secret_ids.push(sid.clone());
                        new_secret_ids.insert(def.key.clone(), sid);
                        provided_for_resolve.insert(def.key.clone(), val.clone());
                        continue;
                    }
                } else {
                    provided_for_resolve.insert(def.key.clone(), val.clone());
                    continue;
                }
            }
            if let Some(row) = existing_map.get(def.key.as_str()) {
                if def.kind == rspanel_stack::VarType::Secret {
                    if let Some(sid) = &row.secret_id
                        && (!def.generate || !is_blank_secret)
                    {
                        let plain = decrypt_secret_row(state, stack_id, &def.key, sid).await?;
                        reused_secret_ids.insert(sid.clone());
                        new_secret_ids.insert(def.key.clone(), sid.clone());
                        provided_for_resolve.insert(def.key.clone(), Value::String(plain));
                        continue;
                    }
                } else if let Some(v) = &row.value {
                    provided_for_resolve.insert(def.key.clone(), v.clone());
                    continue;
                }
            }
            if def.kind == rspanel_stack::VarType::Secret && def.generate {
                let generated = generate_secret_value(def.min_length.unwrap_or(0));
                let sid = create_secret_row(state, stack_id, &def.key, &generated, actor).await?;
                created_secret_ids.push(sid.clone());
                new_secret_ids.insert(def.key.clone(), sid);
                provided_for_resolve.insert(def.key.clone(), Value::String(generated));
            }
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        for sid in &created_secret_ids {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(e);
    }
    let resolved = match resolve_values(manifest, &provided_for_resolve) {
        Ok(v) => v,
        Err(e) => {
            for sid in &created_secret_ids {
                let _ = state.store.delete_secret(sid).await;
            }
            return Err(validation_err(e.to_string()));
        }
    };
    let now = now_ms();
    let mut rows = Vec::with_capacity(defs.len());
    for def in &defs {
        if def.kind == rspanel_stack::VarType::Secret {
            let sid = new_secret_ids.get(&def.key).cloned().ok_or_else(|| {
                ApiError::internal(format!("secret variable {} has no secret row", def.key))
            })?;
            rows.push(AppStackVariableRow {
                stack_id: stack_id.to_string(),
                var_key: def.key.clone(),
                value: None,
                secret_id: Some(sid),
                updated_at: now,
            });
        } else {
            rows.push(AppStackVariableRow {
                stack_id: stack_id.to_string(),
                var_key: def.key.clone(),
                value: resolved.get(&def.key).cloned(),
                secret_id: None,
                updated_at: now,
            });
        }
    }
    let obsolete_secret_ids: Vec<String> = existing
        .iter()
        .filter_map(|v| v.secret_id.clone())
        .filter(|sid| !reused_secret_ids.contains(sid))
        .filter(|sid| !created_secret_ids.iter().any(|c| c == sid))
        .collect();
    Ok(BuiltVariables {
        rows,
        created_secret_ids,
        obsolete_secret_ids,
    })
}

async fn snapshot_commit(
    state: &AppState,
    source_id: &str,
    snapshot_id: &str,
) -> Result<Option<AppSourceSnapshotRow>, ApiError> {
    let snaps = state
        .store
        .list_app_snapshots(source_id)
        .await
        .map_err(db_err)?;
    Ok(snaps.into_iter().find(|s| s.id == snapshot_id))
}

fn find_catalog_row(
    rows: &[AppCatalogCacheRow],
    app_id: &str,
    version: Option<&str>,
) -> Result<AppCatalogCacheRow, ApiError> {
    let mut candidates: Vec<&AppCatalogCacheRow> =
        rows.iter().filter(|r| r.app_id == app_id).collect();
    if let Some(v) = version {
        return candidates
            .into_iter()
            .find(|r| r.version == v)
            .cloned()
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "app {app_id} version {v} not found in active catalog"
                ))
            });
    }
    candidates.sort_by(
        |a, b| match (parse_semver(&a.version), parse_semver(&b.version)) {
            (Some(x), Some(y)) => (x.0, x.1, x.2, x.3, &x.4).cmp(&(y.0, y.1, y.2, y.3, &y.4)),
            _ => a.version.cmp(&b.version),
        },
    );
    candidates
        .last()
        .map(|r| (*r).clone())
        .ok_or_else(|| ApiError::not_found(format!("app {app_id} not found in active catalog")))
}

fn ensure_local_host(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found"))
    }
}

pub struct InstallParams {
    pub host_id: String,
    pub source_id: String,
    pub app_id: String,
    pub version: Option<String>,
    pub name: Option<String>,
    pub variables: Map<String, Value>,
}

pub async fn plan_install(
    state: &AppState,
    actor: Option<&str>,
    params: InstallParams,
) -> Result<AppStackRow, ApiError> {
    ensure_local_host(&params.host_id)?;
    let rows = state
        .store
        .list_catalog_cache_active(Some(&params.source_id))
        .await
        .map_err(db_err)?;
    let row = find_catalog_row(&rows, &params.app_id, params.version.as_deref())?;
    if row.deprecated {
        return Err(validation_err("selected app version is deprecated"));
    }
    check_min_server_version(&row.min_rspanel_version)?;
    let stack_id = new_id();
    let name = params
        .name
        .unwrap_or_else(|| params.app_id.clone())
        .trim()
        .to_string();
    if !valid_stack_name(&name) {
        return Err(ApiError::bad_request("invalid stack name"));
    }
    if state
        .store
        .get_app_stack_by_name("local", &name)
        .await
        .map_err(db_err)?
        .is_some()
    {
        return Err(ApiError::conflict(
            "already_exists",
            "a stack with this name already exists",
        ));
    }
    let snapshot = snapshot_commit(state, &params.source_id, &row.snapshot_id)
        .await?
        .ok_or_else(|| ApiError::internal("catalog snapshot record is missing"))?;
    let built = build_variables(
        state,
        &stack_id,
        &row.manifest,
        &params.variables,
        &[],
        actor,
    )
    .await?;
    let now = now_ms();
    let stack = AppStackRow {
        id: stack_id.clone(),
        host_id: "local".into(),
        name,
        compose_project: format!("rp_{stack_id}"),
        app_template_id: Some(row.app_id.clone()),
        app_template_version: Some(row.version.clone()),
        source: "template".into(),
        status: "installing".into(),
        compose_hash: None,
        health_status: None,
        last_error: None,
        observed: None,
        created_by: actor.map(str::to_string),
        created_at: now,
        updated_at: now,
        source_id: Some(params.source_id.clone()),
        source_snapshot_id: Some(row.snapshot_id.clone()),
        template_manifest_sha256: Some(row.manifest_sha256.clone()),
        template_compose_sha256: Some(row.compose_sha256.clone()),
        source_commit: Some(snapshot.commit_sha.clone()),
        compose_yaml: None,
    };
    if let Err(e) = state.store.insert_app_stack(&stack).await {
        for sid in &built.created_secret_ids {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(db_err(e));
    }
    if let Err(e) = state
        .store
        .replace_app_stack_variables(&stack_id, &built.rows)
        .await
    {
        for sid in &built.created_secret_ids {
            let _ = state.store.delete_secret(sid).await;
        }
        let _ = state.store.delete_app_stack(&stack_id).await;
        return Err(db_err(e));
    }
    Ok(stack)
}

pub async fn plan_custom(
    state: &AppState,
    actor: Option<&str>,
    host_id: &str,
    name: &str,
    compose_yaml: &str,
) -> Result<AppStackRow, ApiError> {
    ensure_local_host(host_id)?;
    let name = name.trim().to_string();
    if !valid_stack_name(&name) {
        return Err(ApiError::bad_request("invalid stack name"));
    }
    if compose_yaml.len() > 128 * 1024 {
        return Err(validation_err("compose document exceeds 128 KiB"));
    }
    validate_compose(compose_yaml).map_err(|e| validation_err(e.to_string()))?;
    if state
        .store
        .get_app_stack_by_name("local", &name)
        .await
        .map_err(db_err)?
        .is_some()
    {
        return Err(ApiError::conflict(
            "already_exists",
            "a stack with this name already exists",
        ));
    }
    let id = new_id();
    let now = now_ms();
    let stack = AppStackRow {
        id: id.clone(),
        host_id: "local".into(),
        name,
        compose_project: format!("rp_{id}"),
        app_template_id: None,
        app_template_version: None,
        source: "custom".into(),
        status: "installing".into(),
        compose_hash: None,
        health_status: None,
        last_error: None,
        observed: None,
        created_by: actor.map(str::to_string),
        created_at: now,
        updated_at: now,
        source_id: None,
        source_snapshot_id: None,
        template_manifest_sha256: None,
        template_compose_sha256: None,
        source_commit: None,
        compose_yaml: Some(compose_yaml.to_string()),
    };
    state.store.insert_app_stack(&stack).await.map_err(db_err)?;
    Ok(stack)
}

pub struct UpgradePlan {
    pub stack: AppStackRow,
    pub rollback: Value,
}

pub async fn plan_upgrade(
    state: &AppState,
    actor: Option<&str>,
    stack_id: &str,
    target_version: Option<String>,
    variables: &Map<String, Value>,
) -> Result<UpgradePlan, ApiError> {
    let mut stack = state
        .store
        .get_app_stack(stack_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("app stack not found"))?;
    if stack.source != "template" {
        return Err(ApiError::conflict(
            "not_template_stack",
            "custom stacks cannot be upgraded from the app store",
        ));
    }
    let source_id = stack
        .source_id
        .clone()
        .ok_or_else(|| ApiError::internal("stack has no source_id"))?;
    let app_id = stack
        .app_template_id
        .clone()
        .ok_or_else(|| ApiError::internal("stack has no app_template_id"))?;
    let current_version = stack
        .app_template_version
        .clone()
        .ok_or_else(|| ApiError::internal("stack has no app_template_version"))?;
    if !matches!(
        stack.status.as_str(),
        "running" | "degraded" | "stopped" | "failed"
    ) {
        return Err(ApiError::conflict(
            "stack_busy",
            "stack is currently busy with another operation",
        ));
    }
    let rows = state
        .store
        .list_catalog_cache_active(Some(&source_id))
        .await
        .map_err(db_err)?;
    let target = match target_version {
        Some(v) => find_catalog_row(&rows, &app_id, Some(&v))?,
        None => {
            let mut newer: Vec<AppCatalogCacheRow> = rows
                .into_iter()
                .filter(|r| r.app_id == app_id && version_newer(&r.version, &current_version))
                .collect();
            newer.sort_by(
                |a, b| match (parse_semver(&a.version), parse_semver(&b.version)) {
                    (Some(x), Some(y)) => {
                        (x.0, x.1, x.2, x.3, &x.4).cmp(&(y.0, y.1, y.2, y.3, &y.4))
                    }
                    _ => a.version.cmp(&b.version),
                },
            );
            newer
                .pop()
                .ok_or_else(|| ApiError::conflict("no_update", "no newer app version available"))?
        }
    };
    if !version_newer(&target.version, &current_version) {
        return Err(ApiError::conflict(
            "no_update",
            "target version must be newer than the installed version",
        ));
    }
    if target.deprecated {
        return Err(validation_err("selected app version is deprecated"));
    }
    check_min_server_version(&target.min_rspanel_version)?;
    let snapshot = snapshot_commit(state, &source_id, &target.snapshot_id)
        .await?
        .ok_or_else(|| ApiError::internal("catalog snapshot record is missing"))?;
    let old_vars = state
        .store
        .list_app_stack_variables(stack_id)
        .await
        .map_err(db_err)?;
    let old_stack = stack.clone();
    let built = build_variables(
        state,
        stack_id,
        &target.manifest,
        variables,
        &old_vars,
        actor,
    )
    .await?;
    let now = now_ms();
    stack.app_template_version = Some(target.version.clone());
    stack.source_snapshot_id = Some(target.snapshot_id.clone());
    stack.template_manifest_sha256 = Some(target.manifest_sha256.clone());
    stack.template_compose_sha256 = Some(target.compose_sha256.clone());
    stack.source_commit = Some(snapshot.commit_sha.clone());
    stack.status = "upgrading".into();
    stack.last_error = None;
    stack.updated_at = now;
    if let Err(e) = state.store.update_app_stack(&stack).await {
        for sid in &built.created_secret_ids {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(db_err(e));
    }
    if let Err(e) = state
        .store
        .replace_app_stack_variables(stack_id, &built.rows)
        .await
    {
        let _ = state.store.update_app_stack(&old_stack).await;
        for sid in &built.created_secret_ids {
            let _ = state.store.delete_secret(sid).await;
        }
        return Err(db_err(e));
    }
    let rollback = json!({
        "old_stack": old_stack,
        "old_variables": old_vars,
        "new_secret_ids": built.created_secret_ids,
        "obsolete_secret_ids": built.obsolete_secret_ids
    });
    Ok(UpgradePlan { stack, rollback })
}

pub fn sanitize_observed(result: &Value) -> Value {
    let mut obj = match result.as_object() {
        Some(o) => o.clone(),
        None => return result.clone(),
    };
    obj.remove("work_dir");
    obj.remove("backup_path");
    obj.insert("host_id".into(), json!("local"));
    Value::Object(obj)
}

async fn rebuild_template_stack(
    state: &AppState,
    stack: &AppStackRow,
) -> Result<(String, BTreeMap<String, String>, Option<String>, Value), Value> {
    let source_id = stack
        .source_id
        .as_deref()
        .ok_or_else(|| stack_job_err("internal_error", "stack has no source_id"))?;
    let snapshot_id = stack
        .source_snapshot_id
        .as_deref()
        .ok_or_else(|| stack_job_err("internal_error", "stack has no source_snapshot_id"))?;
    let app_id = stack
        .app_template_id
        .as_deref()
        .ok_or_else(|| stack_job_err("internal_error", "stack has no app_template_id"))?;
    let version = stack
        .app_template_version
        .as_deref()
        .ok_or_else(|| stack_job_err("internal_error", "stack has no app_template_version"))?;
    let row = state
        .store
        .get_catalog_cache_row(snapshot_id, app_id, version)
        .await
        .map_err(|e| stack_job_err("storage_error", e.to_string()))?
        .ok_or_else(|| {
            stack_job_err(
                "template_missing",
                "pinned app catalog entry is no longer available",
            )
        })?;
    let expected_manifest = stack.template_manifest_sha256.as_deref().unwrap_or("");
    let expected_compose = stack.template_compose_sha256.as_deref().unwrap_or("");
    if !expected_manifest.is_empty() && expected_manifest != row.manifest_sha256 {
        return Err(stack_job_err(
            "template_hash_mismatch",
            "manifest hash does not match pinned stack metadata",
        ));
    }
    if !expected_compose.is_empty() && expected_compose != row.compose_sha256 {
        return Err(stack_job_err(
            "template_hash_mismatch",
            "compose hash does not match pinned stack metadata",
        ));
    }
    let template_path = PathBuf::from(&state.config.app_store.cache_dir)
        .join("snapshots")
        .join(snapshot_id)
        .join("templates")
        .join(app_id)
        .join(version)
        .join("compose.yaml.tmpl");
    let template = std::fs::read_to_string(&template_path).map_err(|e| {
        stack_job_err(
            "template_missing",
            format!("failed to read cached compose template: {e}"),
        )
    })?;
    let compose_hash = rspanel_stack::sha256_prefixed(template.as_bytes());
    if !expected_compose.is_empty() && compose_hash != expected_compose {
        return Err(stack_job_err(
            "template_hash_mismatch",
            "cached compose template hash does not match index",
        ));
    }
    let vars = state
        .store
        .list_app_stack_variables(&stack.id)
        .await
        .map_err(|e| stack_job_err("storage_error", e.to_string()))?;
    let mut values: Map<String, Value> = Map::new();
    for row in &vars {
        if let Some(sid) = &row.secret_id {
            let sec = state
                .store
                .get_secret(sid)
                .await
                .map_err(|e| stack_job_err("storage_error", e.to_string()))?
                .ok_or_else(|| stack_job_err("secret_missing", "stack secret is missing"))?;
            let aad = secret_aad(&stack.id, &row.var_key);
            let plain = totp::decrypt_secret(&state.master_key, &aad, &sec.ciphertext, &sec.nonce)
                .map_err(|_| {
                    stack_job_err("secret_decrypt_failed", "failed to decrypt stack secret")
                })?;
            values.insert(row.var_key.clone(), Value::String(plain));
        } else if let Some(v) = &row.value {
            values.insert(row.var_key.clone(), v.clone());
        }
    }
    let resolved = resolve_values(&row.manifest, &values)
        .map_err(|e| stack_job_err("validation_failed", e.to_string()))?;
    let rendered = render_template(&template, &row.manifest, &resolved)
        .map_err(|e| stack_job_err("validation_failed", e.to_string()))?;
    let primary = row
        .manifest
        .get("compose")
        .and_then(|c| c.get("primary_service"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let meta = json!({
        "source_id": source_id,
        "snapshot_id": snapshot_id,
        "app_id": app_id,
        "version": version,
        "source_commit": stack.source_commit,
        "manifest_sha256": row.manifest_sha256,
        "compose_sha256": row.compose_sha256
    });
    Ok((rendered.compose_yaml, rendered.env, primary, meta))
}

fn publish_stack_event(state: &AppState, stack: &AppStackRow, event: &str) {
    state.events.publish(EventEnvelope {
        topic: "resources".into(),
        event_type: event.into(),
        ts: now_ms(),
        payload: json!({
            "host_id": stack.host_id,
            "stack_id": stack.id,
            "name": stack.name,
            "status": stack.status,
            "health_status": stack.health_status,
        }),
    });
}

async fn restore_upgrade_rollback(state: &AppState, rollback: &Value) {
    if let Some(old_stack_val) = rollback.get("old_stack")
        && let Ok(old_stack) = serde_json::from_value::<AppStackRow>(old_stack_val.clone())
    {
        let _ = state.store.update_app_stack(&old_stack).await;
    }
    if let Some(old_vars_val) = rollback.get("old_variables")
        && let Ok(old_vars) =
            serde_json::from_value::<Vec<AppStackVariableRow>>(old_vars_val.clone())
    {
        let stack_id = old_vars.first().map(|v| v.stack_id.clone()).or_else(|| {
            rollback
                .get("old_stack")
                .and_then(|s| s.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        if let Some(sid) = stack_id {
            let _ = state
                .store
                .replace_app_stack_variables(&sid, &old_vars)
                .await;
        }
    }
    if let Some(ids) = rollback.get("new_secret_ids").and_then(Value::as_array) {
        for id in ids.iter().filter_map(Value::as_str) {
            let _ = state.store.delete_secret(id).await;
        }
    }
}

async fn cleanup_obsolete_secrets(state: &AppState, rollback: &Value) {
    if let Some(ids) = rollback
        .get("obsolete_secret_ids")
        .and_then(Value::as_array)
    {
        for id in ids.iter().filter_map(Value::as_str) {
            let _ = state.store.delete_secret(id).await;
        }
    }
}

pub async fn execute_apply_job(state: &AppState, job: &JobRow) -> Result<Value, Value> {
    let stack_id = job
        .params
        .get("stack_id")
        .and_then(Value::as_str)
        .ok_or_else(|| stack_job_err("invalid_argument", "stack_id missing"))?;
    let action = job
        .params
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("install");
    let rollback = job.params.get("rollback").cloned();
    let mut stack = state
        .store
        .get_app_stack(stack_id)
        .await
        .map_err(|e| stack_job_err("storage_error", e.to_string()))?
        .ok_or_else(|| stack_job_err("not_found", "app stack not found"))?;

    let outcome: Result<(String, Value), Value> = async {
        let (compose_yaml, env, primary, template_meta) = if stack.source == "custom" {
            let compose = stack
                .compose_yaml
                .clone()
                .ok_or_else(|| stack_job_err("validation_failed", "custom stack has no compose"))?;
            validate_compose(&compose)
                .map_err(|e| stack_job_err("validation_failed", e.to_string()))?;
            (compose, BTreeMap::new(), None, Value::Null)
        } else {
            let (compose, env, primary, meta) = rebuild_template_stack(state, &stack).await?;
            (compose, env, primary, meta)
        };
        let env_json: Map<String, Value> = env
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect();
        let params = json!({
            "stack_id": stack.id,
            "compose_yaml": compose_yaml,
            "env": Value::Object(env_json),
            "primary_service": primary,
            "template_meta": template_meta
        });
        let result = state
            .agent
            .with_timeout(Duration::from_secs(1800))
            .call_with_meta(
                "containers.stacks.apply",
                params,
                Some(&job.id),
                job.operation_id.as_deref(),
                job.fencing_token.as_deref(),
            )
            .await
            .map_err(|e| stack_job_err(e.code(), e.to_string()))?;
        Ok((compose_yaml, result))
    }
    .await;

    match outcome {
        Ok((_compose, result)) => {
            let state_name = result
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("running")
                .to_string();
            stack.status = state_name.clone();
            stack.compose_hash = result
                .get("compose_hash")
                .and_then(Value::as_str)
                .map(str::to_string);
            stack.health_status = result
                .get("health_status")
                .and_then(Value::as_str)
                .map(str::to_string);
            stack.last_error = None;
            stack.observed = Some(sanitize_observed(&result));
            stack.updated_at = now_ms();
            let _ = state.store.update_app_stack(&stack).await;
            if let Some(rb) = &rollback {
                cleanup_obsolete_secrets(state, rb).await;
            }
            publish_stack_event(state, &stack, "app_stack.status");
            Ok(json!({
                "stack_id": stack.id,
                "action": action,
                "state": state_name,
                "compose_hash": stack.compose_hash,
                "message": format!("stack {} is {}", stack.name, stack.status)
            }))
        }
        Err(err) => {
            if let Some(rb) = &rollback {
                restore_upgrade_rollback(state, rb).await;
                if let Ok(Some(restored)) = state.store.get_app_stack(&stack.id).await {
                    publish_stack_event(state, &restored, "app_stack.status");
                }
            } else {
                stack.status = "failed".into();
                stack.last_error = err
                    .get("message")
                    .and_then(Value::as_str)
                    .map(|s| s.chars().take(500).collect());
                stack.updated_at = now_ms();
                let _ = state.store.update_app_stack(&stack).await;
                publish_stack_event(state, &stack, "app_stack.status");
            }
            Err(err)
        }
    }
}

pub async fn execute_action_job(state: &AppState, job: &JobRow) -> Result<Value, Value> {
    let stack_id = job
        .params
        .get("stack_id")
        .and_then(Value::as_str)
        .ok_or_else(|| stack_job_err("invalid_argument", "stack_id missing"))?;
    let action = job
        .params
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| stack_job_err("invalid_argument", "action missing"))?;
    let mapped = match action {
        "up" => "containers.stacks.up",
        "down" => "containers.stacks.down",
        "restart" => "containers.stacks.restart",
        other => {
            return Err(stack_job_err(
                "invalid_argument",
                format!("unsupported stack action {other}"),
            ));
        }
    };
    let mut stack = state
        .store
        .get_app_stack(stack_id)
        .await
        .map_err(|e| stack_job_err("storage_error", e.to_string()))?
        .ok_or_else(|| stack_job_err("not_found", "app stack not found"))?;
    let result = state
        .agent
        .with_timeout(Duration::from_secs(900))
        .call_with_meta(
            mapped,
            json!({"stack_id": stack.id}),
            Some(&job.id),
            job.operation_id.as_deref(),
            job.fencing_token.as_deref(),
        )
        .await
        .map_err(|e| stack_job_err(e.code(), e.to_string()));
    match result {
        Ok(v) => {
            stack.status = if action == "down" {
                "stopped".into()
            } else {
                v.get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("running")
                    .to_string()
            };
            if let Some(h) = v.get("health_status").and_then(Value::as_str) {
                stack.health_status = Some(h.to_string());
            }
            if let Some(ch) = v.get("compose_hash").and_then(Value::as_str) {
                stack.compose_hash = Some(ch.to_string());
            }
            stack.last_error = None;
            stack.observed = Some(sanitize_observed(&v));
            stack.updated_at = now_ms();
            let _ = state.store.update_app_stack(&stack).await;
            publish_stack_event(state, &stack, "app_stack.status");
            Ok(json!({
                "stack_id": stack.id,
                "action": action,
                "state": stack.status,
                "message": format!("stack {} {} {}", stack.name, action, stack.status)
            }))
        }
        Err(err) => {
            stack.status = "error".into();
            stack.last_error = err
                .get("message")
                .and_then(Value::as_str)
                .map(|s| s.chars().take(500).collect());
            stack.updated_at = now_ms();
            let _ = state.store.update_app_stack(&stack).await;
            publish_stack_event(state, &stack, "app_stack.status");
            Err(err)
        }
    }
}

pub async fn stack_dto(state: &AppState, stack: &AppStackRow) -> Value {
    let vars = state
        .store
        .list_app_stack_variables(&stack.id)
        .await
        .unwrap_or_default();
    stack_to_dto(stack, &vars)
}

pub fn stack_to_dto(stack: &AppStackRow, vars: &[AppStackVariableRow]) -> Value {
    json!({
        "id": stack.id,
        "host_id": stack.host_id,
        "name": stack.name,
        "compose_project": stack.compose_project,
        "source": stack.source,
        "source_id": stack.source_id,
        "source_snapshot_id": stack.source_snapshot_id,
        "app_template_id": stack.app_template_id,
        "app_template_version": stack.app_template_version,
        "template_manifest_sha256": stack.template_manifest_sha256,
        "template_compose_sha256": stack.template_compose_sha256,
        "source_commit": stack.source_commit,
        "status": stack.status,
        "compose_hash": stack.compose_hash,
        "health_status": stack.health_status,
        "last_error": stack.last_error,
        "observed": stack.observed,
        "created_by": stack.created_by,
        "created_at": stack.created_at,
        "updated_at": stack.updated_at,
        "variables": vars.iter().map(|v| json!({
            "key": v.var_key,
            "secret": v.secret_id.is_some(),
            "value": if v.secret_id.is_some() { Value::Null } else { v.value.clone().unwrap_or(Value::Null) }
        })).collect::<Vec<_>>()
    })
}

pub async fn delete_stack_record(state: &AppState, stack: &AppStackRow) {
    let vars = state
        .store
        .list_app_stack_variables(&stack.id)
        .await
        .unwrap_or_default();
    let secret_ids: Vec<String> = vars.into_iter().filter_map(|v| v.secret_id).collect();
    let _ = state.store.delete_app_stack(&stack.id).await;
    for sid in secret_ids {
        let _ = state.store.delete_secret(&sid).await;
    }
}
