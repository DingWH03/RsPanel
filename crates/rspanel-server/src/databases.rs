//! Database instance lifecycle, credentials and accounts (server side).
use crate::http_util::{ApiError, db_err};
use crate::state::AppState;
use crate::totp;
use base64::Engine;
use rand::RngCore;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{DatabaseAccountRow, DatabaseInstanceRow, JobRow};
use serde_json::{Value, json};
use std::time::Duration;

pub fn admin_aad(instance_id: &str) -> String {
    format!("database_instance:{instance_id}:admin")
}

pub fn account_aad(instance_id: &str, account_id: &str) -> String {
    format!("database_account:{instance_id}:{account_id}")
}

pub fn generate_password() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub async fn store_secret(
    state: &AppState,
    name: &str,
    kind: &str,
    aad: &str,
    plaintext: &str,
    actor: Option<&str>,
) -> Result<String, ApiError> {
    let id = new_id();
    let (ct, nonce) = totp::encrypt_secret(&state.master_key, aad, plaintext)
        .map_err(|e| ApiError::internal(format!("secret encryption failed: {e}")))?;
    state
        .store
        .create_secret(&id, name, kind, &ct, &nonce, 1, aad, actor)
        .await
        .map_err(db_err)?;
    Ok(id)
}

pub async fn decrypt_secret(state: &AppState, id: &str, aad: &str) -> Result<String, ApiError> {
    let row = state
        .store
        .get_secret(id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::internal("referenced database secret is missing"))?;
    if row.aad != aad {
        return Err(ApiError::internal("database secret AAD mismatch"));
    }
    totp::decrypt_secret(&state.master_key, aad, &row.ciphertext, &row.nonce)
        .map_err(|_| ApiError::internal("failed to decrypt database secret"))
}

pub fn default_admin_user(engine: &str) -> &'static str {
    match engine {
        "mysql" => "root",
        "postgresql" => "postgres",
        _ => "default",
    }
}

pub async fn admin_credentials(
    state: &AppState,
    row: &DatabaseInstanceRow,
) -> Result<(String, String), ApiError> {
    let user = row
        .admin_user
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_admin_user(&row.engine).to_string());
    let sid = row
        .admin_secret_id
        .as_deref()
        .ok_or_else(|| ApiError::internal("database instance has no stored admin credential"))?;
    let password = decrypt_secret(state, sid, &admin_aad(&row.id)).await?;
    Ok((user, password))
}

pub fn instance_dto(row: &DatabaseInstanceRow) -> Value {
    json!({
        "id": row.id,
        "host_id": row.host_id,
        "engine": row.engine,
        "version": row.version,
        "name": row.name,
        "listen_host": row.listen_host,
        "port": row.port,
        "service_name": row.service_name,
        "managed": row.managed,
        "status": row.status,
        "admin_user": row.admin_user.clone().unwrap_or_else(|| default_admin_user(&row.engine).to_string()),
        "has_password": row.admin_secret_id.is_some(),
        "config": row.config,
        "observed": row.observed,
        "last_checked_at": row.last_checked_at,
        "last_error": row.last_error,
        "created_at": row.created_at,
        "updated_at": row.updated_at,
        "row_version": row.row_version
    })
}

pub fn account_dto(row: &DatabaseAccountRow) -> Value {
    json!({
        "id": row.id,
        "instance_id": row.instance_id,
        "username": row.username,
        "kind": row.kind,
        "database_name": row.database_name,
        "privileges": row.privileges,
        "has_password": row.secret_id.is_some(),
        "created_at": row.created_at
    })
}

fn publish(state: &AppState, event: &str, payload: Value) {
    state.events.publish(EventEnvelope {
        topic: "resources".into(),
        event_type: event.into(),
        ts: now_ms(),
        payload,
    });
}

pub async fn execute_install_job(state: &AppState, job: &JobRow) -> Result<Value, Value> {
    let instance_id = job
        .params
        .get("instance_id")
        .and_then(Value::as_str)
        .ok_or_else(|| json!({"code":"invalid_argument","message":"instance_id missing"}))?;
    let mut row = state
        .store
        .get_database_instance(instance_id)
        .await
        .map_err(|e| json!({"code":"storage_error","message":e.to_string()}))?
        .ok_or_else(|| json!({"code":"not_found","message":"database instance not found"}))?;
    let (admin_user, admin_password) = admin_credentials(state, &row)
        .await
        .map_err(|e| json!({"code": e.code, "message": e.detail}))?;
    let outcome = state
        .agent
        .with_timeout(Duration::from_secs(1800))
        .call_with_meta(
            "databases.install",
            json!({
                "engine": row.engine,
                "port": row.port,
                "admin_user": admin_user,
                "admin_password": admin_password
            }),
            Some(&job.id),
            job.operation_id.as_deref(),
            job.fencing_token.as_deref(),
        )
        .await;
    match outcome {
        Ok(value) => {
            row.version = value
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string);
            row.service_name = value
                .get("service_name")
                .and_then(Value::as_str)
                .map(str::to_string);
            row.status = "running".into();
            row.last_error = None;
            row.last_checked_at = Some(now_ms());
            row.observed = value.get("observed").cloned();
            row.updated_at = now_ms();
            state
                .store
                .update_database_instance(&row)
                .await
                .map_err(|e| json!({"code":"storage_error","message":e.to_string()}))?;
            publish(
                state,
                "database.status",
                json!({
                    "host_id": row.host_id,
                    "instance_id": row.id,
                    "engine": row.engine,
                    "name": row.name,
                    "status": row.status
                }),
            );
            Ok(json!({
                "instance_id": row.id,
                "engine": row.engine,
                "status": row.status,
                "service_name": row.service_name,
                "version": row.version,
                "message": format!("database {} is running", row.name)
            }))
        }
        Err(err) => {
            let msg = err.to_string();
            row.status = "error".into();
            row.last_error = Some(msg.chars().take(500).collect());
            row.updated_at = now_ms();
            let _ = state.store.update_database_instance(&row).await;
            publish(
                state,
                "database.status",
                json!({
                    "host_id": row.host_id,
                    "instance_id": row.id,
                    "engine": row.engine,
                    "name": row.name,
                    "status": "error",
                    "error": msg.chars().take(500).collect::<String>()
                }),
            );
            Err(json!({"code":"database_install_failed","message":msg}))
        }
    }
}

pub async fn cleanup_instance_secrets(state: &AppState, instance_id: &str) {
    if let Ok(Some(row)) = state.store.get_database_instance(instance_id).await
        && let Some(sid) = row.admin_secret_id
    {
        let _ = state.store.delete_secret(&sid).await;
    }
    if let Ok(accounts) = state.store.list_database_accounts(instance_id).await {
        for a in accounts {
            if let Some(sid) = a.secret_id {
                let _ = state.store.delete_secret(&sid).await;
            }
        }
    }
}
