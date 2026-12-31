//! Shared HTTP helpers: errors, auth/session helpers, CSRF, audit, agent call mapping.
use argon2::password_hash::{PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use rand::RngCore;
use rspanel_agent_client::AgentClientError;
use rspanel_core::ids::now_ms;
use rspanel_proto::{FieldError, ProblemDetails};
use rspanel_storage::{AuditRow, RoleBindingRow, UserRow};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: String,
    pub title: String,
    pub detail: String,
    pub host_id: Option<String>,
    pub errors: Vec<FieldError>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &str, detail: impl Into<String>) -> Self {
        let title = status.canonical_reason().unwrap_or("Error").to_string();
        Self {
            status,
            code: code.to_string(),
            title,
            detail: detail.into(),
            host_id: None,
            errors: vec![],
        }
    }
    pub fn with_host(mut self, host_id: &str) -> Self {
        self.host_id = Some(host_id.to_string());
        self
    }
    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_argument", detail)
    }
    pub fn unauthorized(code: &str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, code, detail)
    }
    pub fn forbidden(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", detail)
    }
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", detail)
    }
    pub fn conflict(code: &str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, detail)
    }
    pub fn internal(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", detail)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let rid = Uuid::now_v7().to_string();
        let problem = ProblemDetails {
            type_uri: format!(
                "https://rspanel.dev/problems/{}",
                self.code.replace('_', "-")
            ),
            title: self.title,
            status: self.status.as_u16(),
            detail: if self.detail.is_empty() {
                None
            } else {
                Some(self.detail)
            },
            code: self.code,
            host_id: self.host_id,
            request_id: Some(rid.clone()),
            errors: self.errors,
        };
        let body = serde_json::to_vec(&problem).unwrap_or_else(|_| b"{}".to_vec());
        let mut resp = Response::new(axum::body::Body::from(body));
        *resp.status_mut() = self.status;
        let headers = resp.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/problem+json"),
        );
        headers.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        );
        if let Ok(v) = header::HeaderValue::from_str(&rid) {
            headers.insert("x-request-id", v);
        }
        resp
    }
}

pub fn sha256_hex(data: &str) -> String {
    let mut h = Sha256::new();
    h.update(data.as_bytes());
    hex::encode(h.finalize())
}

pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

pub fn hash_password(password: &str) -> Result<String, ApiError> {
    let mut salt_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt_bytes);
    let salt =
        SaltString::encode_b64(&salt_bytes).map_err(|e| ApiError::internal(e.to_string()))?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| ApiError::internal(e.to_string()))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn get_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let all = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in all.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=')
            && k.trim() == name
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

pub fn cookie_secure(state: &AppState) -> bool {
    match state.config.security.cookie_secure.as_str() {
        "always" => true,
        "never" => false,
        _ => state.config.server.public_url.starts_with("https://"),
    }
}

pub fn session_cookie(state: &AppState, token: &str, max_age: Option<u64>) -> String {
    let secure = if cookie_secure(state) { "; Secure" } else { "" };
    match max_age {
        Some(age) => format!(
            "rspanel_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{secure}"
        ),
        None => format!("rspanel_session={token}; Path=/; HttpOnly; SameSite=Strict{secure}"),
    }
}

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: String,
    pub username: String,
    pub permissions: Vec<String>,
    pub roles: Vec<RoleBindingRow>,
    pub session_id: String,
    pub csrf_hash: String,
    pub actor_type: String,
    pub token_id: Option<String>,
}

pub fn user_to_dto(user: &UserRow, roles: &[RoleBindingRow]) -> rspanel_proto::UserDto {
    rspanel_proto::UserDto {
        id: user.id.clone(),
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        status: user.status.clone(),
        totp_enabled: user.totp_enabled,
        last_login_at: user.last_login_at,
        created_at: user.created_at,
        roles: roles.iter().map(|r| r.role_name.clone()).collect(),
    }
}

/// Parse `rsp_<id>_<secret>` into (id, secret).
pub fn parse_api_token(raw: &str) -> Option<(&str, &str)> {
    let rest = raw.trim().strip_prefix("rsp_")?;
    rest.split_once('_')
        .filter(|(id, secret)| !id.is_empty() && !secret.is_empty())
}

/// Effective API token permissions = creator permissions ∩ token scopes.
pub fn effective_token_permissions(user_perms: &[String], scopes: &[String]) -> Vec<String> {
    scopes
        .iter()
        .filter(|s| user_perms.iter().any(|u| u == "*" || u == *s))
        .cloned()
        .collect()
}

pub async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<AuthUser, ApiError> {
    if let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        let token = raw.trim();
        let (token_id, secret) = parse_api_token(token)
            .ok_or_else(|| ApiError::unauthorized("invalid_token", "invalid API token"))?;
        let hash = sha256_hex(secret);
        let Some(row) = state
            .store
            .get_api_token_by_hash(token_id, &hash)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
        else {
            return Err(ApiError::unauthorized(
                "invalid_token",
                "invalid or revoked API token",
            ));
        };
        let now = now_ms();
        if row.expires_at.is_some_and(|exp| now >= exp) {
            return Err(ApiError::unauthorized("invalid_token", "API token expired"));
        }
        let Some(user) = state
            .store
            .get_user_by_id(&row.user_id)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
        else {
            return Err(ApiError::unauthorized(
                "invalid_token",
                "token user no longer exists",
            ));
        };
        if user.status != "active" {
            return Err(ApiError::forbidden("user is disabled"));
        }
        let roles = state
            .store
            .role_bindings(&user.id)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let user_perms = state
            .store
            .user_permissions(&user.id)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let scopes = if row.scopes.is_empty() {
            vec!["*".to_string()]
        } else {
            row.scopes.clone()
        };
        let permissions = effective_token_permissions(&user_perms, &scopes);
        let _ = state.store.touch_api_token(&row.id).await;
        return Ok(AuthUser {
            user_id: user.id,
            username: user.username,
            permissions,
            roles,
            session_id: format!("token:{}", row.id),
            csrf_hash: String::new(),
            actor_type: "api_token".into(),
            token_id: Some(row.id),
        });
    }

    let Some(token) = get_cookie(headers, "rspanel_session") else {
        return Err(ApiError::unauthorized(
            "unauthorized",
            "missing session cookie",
        ));
    };
    let token_hash = sha256_hex(&token);
    let Some(session) = state
        .store
        .get_session_by_token_hash(&token_hash)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    else {
        return Err(ApiError::unauthorized(
            "unauthorized",
            "invalid or expired session",
        ));
    };
    let now = now_ms();
    if now >= session.expires_at || now >= session.idle_expires_at {
        let _ = state.store.revoke_session(&session.id).await;
        return Err(ApiError::unauthorized("session_expired", "session expired"));
    }
    let Some(user) = state
        .store
        .get_user_by_id(&session.user_id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    else {
        return Err(ApiError::unauthorized(
            "unauthorized",
            "user no longer exists",
        ));
    };
    if user.status != "active" {
        return Err(ApiError::forbidden("user is disabled"));
    }
    let roles = state
        .store
        .role_bindings(&user.id)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut permissions: Vec<String> = Vec::new();
    for r in &roles {
        for p in &r.permissions {
            if !permissions.contains(p) {
                permissions.push(p.clone());
            }
        }
    }
    let idle_ms = state
        .config
        .security
        .session_idle_minutes
        .saturating_mul(60_000) as i64;
    let new_idle = (now + idle_ms).min(session.expires_at);
    let _ = state.store.touch_session(&session.id, new_idle).await;
    Ok(AuthUser {
        user_id: user.id,
        username: user.username,
        permissions,
        roles,
        session_id: session.id,
        csrf_hash: session.csrf_hash,
        actor_type: "user".into(),
        token_id: None,
    })
}

pub fn require_perm(auth: &AuthUser, perm: &str) -> Result<(), ApiError> {
    if auth.permissions.iter().any(|p| p == "*" || p == perm) {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!("missing permission: {perm}")))
    }
}

pub fn check_csrf(auth: &AuthUser, headers: &HeaderMap) -> Result<(), ApiError> {
    if auth.actor_type == "api_token" {
        return Ok(());
    }
    let Some(raw) = headers.get("x-rspanel-csrf").and_then(|v| v.to_str().ok()) else {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "csrf_invalid",
            "missing X-Rspanel-CSRF header",
        ));
    };
    if sha256_hex(raw) != auth.csrf_hash {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "csrf_invalid",
            "invalid CSRF token",
        ));
    }
    Ok(())
}

pub fn request_id(headers: &HeaderMap) -> String {
    headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::now_v7().to_string())
}

pub fn client_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(|s| s.trim().to_string())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        })
        .filter(|s| s.len() <= 64)
}

#[allow(clippy::too_many_arguments)]
pub async fn audit(
    state: &AppState,
    auth: Option<&AuthUser>,
    action: &str,
    host_id: Option<&str>,
    resource_type: Option<&str>,
    resource_id: Option<&str>,
    result: &str,
    error_code: Option<&str>,
    detail: Option<Value>,
    headers: Option<&HeaderMap>,
) {
    let row = AuditRow {
        id: Uuid::now_v7().to_string(),
        ts: now_ms(),
        host_id: host_id.map(str::to_string),
        actor_type: auth
            .map(|a| a.actor_type.clone())
            .unwrap_or_else(|| "system".into()),
        actor_id: auth.map(|a| a.token_id.clone().unwrap_or_else(|| a.user_id.clone())),
        actor_name: auth
            .map(|a| a.username.clone())
            .unwrap_or_else(|| "system".into()),
        action: action.to_string(),
        resource_type: resource_type.map(str::to_string),
        resource_id: resource_id.map(str::to_string),
        result: result.to_string(),
        error_code: error_code.map(str::to_string),
        source_ip: headers.and_then(client_ip),
        request_id: headers.map(request_id),
        job_id: None,
        detail,
    };
    if let Err(e) = state.store.insert_audit(&row).await {
        tracing::error!("failed to write audit log: {e}");
    }
}

pub async fn agent_call(state: &AppState, method: &str, params: Value) -> Result<Value, ApiError> {
    state
        .agent
        .call(method, params)
        .await
        .map_err(|e| map_agent_error(e, "local"))
}

pub fn map_agent_error(err: AgentClientError, host_id: &str) -> ApiError {
    match err {
        AgentClientError::Rpc {
            code_name, message, ..
        } => {
            let (status, code) = match code_name.as_str() {
                "invalid_argument" => (StatusCode::BAD_REQUEST, "invalid_argument"),
                "not_found" => (StatusCode::NOT_FOUND, "not_found"),
                "already_exists" => (StatusCode::CONFLICT, "already_exists"),
                "permission_denied" => (StatusCode::FORBIDDEN, "permission_denied"),
                "path_outside_scope" => (StatusCode::FORBIDDEN, "path_outside_scope"),
                "dependency_missing" => (StatusCode::CONFLICT, "dependency_missing"),
                "config_validation_failed" => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "config_validation_failed")
                }
                "connection_failed" => (StatusCode::UNPROCESSABLE_ENTITY, "connection_failed"),
                "apply_failed_rolled_back" => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "apply_failed_rolled_back")
                }
                "reload_failed" => (StatusCode::BAD_GATEWAY, "reload_failed"),
                "confirmation_failed" => (StatusCode::CONFLICT, "confirmation_failed"),
                "operation_conflict" | "file_changed" | "stale_operation" | "conflict" => {
                    (StatusCode::CONFLICT, "conflict")
                }
                "host_mismatch" => (StatusCode::FORBIDDEN, "host_mismatch"),
                "not_supported" => (StatusCode::NOT_IMPLEMENTED, "not_supported"),
                "timeout" => (StatusCode::GATEWAY_TIMEOUT, "agent_timeout"),
                _ => (StatusCode::INTERNAL_SERVER_ERROR, "agent_error"),
            };
            let mut e = ApiError::new(status, code, message);
            if status == StatusCode::CONFLICT
                || status == StatusCode::NOT_FOUND
                || status == StatusCode::FORBIDDEN
            {
                e = e.with_host(host_id);
            }
            e
        }
        AgentClientError::Timeout(_) => ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "agent_timeout",
            "agent request timed out",
        ),
        AgentClientError::Io(_) | AgentClientError::Http(_) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "host_offline",
            "host agent is unavailable",
        )
        .with_host(host_id),
        AgentClientError::Json(_) => ApiError::internal("invalid response from agent"),
    }
}

pub fn db_err(e: rspanel_storage::StorageError) -> ApiError {
    tracing::error!("storage error: {e}");
    ApiError::internal("storage operation failed")
}

pub fn created<T: serde::Serialize>(value: T) -> Response {
    (StatusCode::CREATED, axum::Json(value)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_tokens() {
        assert_eq!(parse_api_token("rsp_abc_secret"), Some(("abc", "secret")));
        assert_eq!(parse_api_token("rsp_abc_a_b"), Some(("abc", "a_b")));
        assert_eq!(parse_api_token("rsp__secret"), None);
        assert_eq!(parse_api_token("rsp_abc_"), None);
        assert_eq!(parse_api_token("bearer"), None);
    }

    #[test]
    fn intersects_token_scopes_with_user_permissions() {
        let user = vec!["host:read".to_string(), "logs:read".to_string()];
        let scopes = vec!["host:read".to_string(), "logs:manage".to_string()];
        assert_eq!(
            effective_token_permissions(&user, &scopes),
            vec!["host:read".to_string()]
        );
        let wildcard = vec!["*".to_string()];
        assert_eq!(effective_token_permissions(&wildcard, &scopes), scopes);
        assert!(effective_token_permissions(&user, &[]).is_empty());
    }
}
