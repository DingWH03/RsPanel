use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_core::permissions as perm;
use rspanel_proto::*;
use rspanel_storage::AccessEventRow;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::handlers::record_access_event;
use crate::http_util::*;
use crate::state::AppState;
use crate::totp;

pub async fn healthz() -> Json<Value> {
    Json(json!({"status":"ok"}))
}

pub async fn readyz(State(state): State<Arc<AppState>>) -> Response {
    match state.store.ping().await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({"status":"ready","components":{"database":"ok"}})),
        )
            .into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status":"not_ready","components":{"database":"unavailable"}})),
        )
            .into_response(),
    }
}

pub async fn create_session_for_user(
    state: &AppState,
    user_id: &str,
    headers: &HeaderMap,
) -> Result<(String, String, String), ApiError> {
    let now = now_ms();
    let abs_ms = state
        .config
        .security
        .session_absolute_hours
        .saturating_mul(3_600_000) as i64;
    let idle_ms = state
        .config
        .security
        .session_idle_minutes
        .saturating_mul(60_000) as i64;
    let expires_at = now + abs_ms;
    let idle_expires_at = (now + idle_ms).min(expires_at);
    let token = random_token(32);
    let csrf = random_token(24);
    let session_id = new_id();
    state
        .store
        .create_session(
            &session_id,
            user_id,
            &sha256_hex(&token),
            &sha256_hex(&csrf),
            expires_at,
            idle_expires_at,
            client_ip(headers).as_deref(),
            headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok()),
        )
        .await
        .map_err(db_err)?;
    Ok((token, csrf, session_id))
}

fn panel_access_event(
    kind: &str,
    result: &str,
    username: &str,
    headers: &HeaderMap,
    session_ref: Option<&str>,
    detail: Value,
) -> AccessEventRow {
    AccessEventRow {
        id: new_id(),
        ts: now_ms(),
        host_id: "local".into(),
        kind: kind.into(),
        username: Some(username.to_string()),
        source_ip: client_ip(headers),
        source_port: None,
        target: Some("web".into()),
        result: result.into(),
        session_ref: session_ref.map(str::to_string),
        request_id: Some(request_id(headers)),
        detail: Some(detail),
    }
}

fn valid_username(u: &str) -> bool {
    (2..=64).contains(&u.len())
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn validate_password(password: &str, username: &str) -> Result<(), ApiError> {
    if password.len() < 10 {
        return Err(ApiError::bad_request(
            "password must be at least 10 characters",
        ));
    }
    if password.len() > 256 {
        return Err(ApiError::bad_request("password is too long"));
    }
    if password.to_lowercase().contains(&username.to_lowercase()) {
        return Err(ApiError::bad_request(
            "password must not contain the username",
        ));
    }
    if password.chars().all(|c| c.is_ascii_alphabetic())
        || password.chars().all(|c| c.is_ascii_digit())
    {
        return Err(ApiError::bad_request("password must mix character classes"));
    }
    Ok(())
}

async fn build_login_response(
    state: &AppState,
    user: &rspanel_storage::UserRow,
    csrf: &str,
) -> Result<LoginResponse, ApiError> {
    let roles = state.store.role_bindings(&user.id).await.map_err(db_err)?;
    let permissions = state
        .store
        .user_permissions(&user.id)
        .await
        .map_err(db_err)?;
    Ok(LoginResponse {
        user: user_to_dto(user, &roles),
        permissions,
        csrf_token: csrf.to_string(),
    })
}

pub async fn auth_status(State(state): State<Arc<AppState>>) -> Json<Value> {
    let initialized = state
        .store
        .count_users()
        .await
        .map(|c| c > 0)
        .unwrap_or(false);
    let setup_token_available = !initialized
        && state
            .store
            .get_state("setup_token_hash")
            .await
            .ok()
            .flatten()
            .is_some();
    Json(json!({ "initialized": initialized, "setup_token_available": setup_token_available }))
}

pub async fn auth_setup(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<SetupRequest>,
) -> Result<Response, ApiError> {
    if state.store.count_users().await.map_err(db_err)? > 0 {
        return Err(ApiError::conflict(
            "already_initialized",
            "RsPanel is already initialized",
        ));
    }
    let stored_hash = state
        .store
        .get_state("setup_token_hash")
        .await
        .map_err(db_err)?
        .ok_or_else(|| {
            ApiError::bad_request("setup token has not been generated; run rspanel-ctl setup-token")
        })?;
    let expires_at: i64 = state
        .store
        .get_state("setup_token_expires_at")
        .await
        .map_err(db_err)?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if state
        .store
        .get_state("setup_token_used_at")
        .await
        .map_err(db_err)?
        .is_some()
    {
        return Err(ApiError::conflict(
            "already_initialized",
            "setup token already used",
        ));
    }
    if now_ms() > expires_at {
        return Err(ApiError::bad_request("setup token has expired"));
    }
    if sha256_hex(req.token.trim()) != stored_hash {
        return Err(ApiError::bad_request("invalid setup token"));
    }
    let username = req.username.trim().to_lowercase();
    if !valid_username(&username) {
        return Err(ApiError::bad_request(
            "username must be 2-64 chars of letters, digits, _ - .",
        ));
    }
    validate_password(&req.password, &username)?;
    let password_hash = hash_password(&req.password)?;
    let user_id = new_id();
    state
        .store
        .create_user(
            &user_id,
            &username,
            &username,
            None,
            &password_hash,
            "active",
        )
        .await
        .map_err(db_err)?;
    state
        .store
        .assign_role(&user_id, "role-super-admin")
        .await
        .map_err(db_err)?;
    let now = now_ms();
    state
        .store
        .set_state("initialized_at", &now.to_string())
        .await
        .map_err(db_err)?;
    state
        .store
        .set_state("setup_token_used_at", &now.to_string())
        .await
        .map_err(db_err)?;
    state
        .store
        .delete_state("setup_token_hash")
        .await
        .map_err(db_err)?;
    let (token, csrf, session_id) = create_session_for_user(&state, &user_id, &headers).await?;
    let user = state
        .store
        .get_user_by_id(&user_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::internal("created user missing"))?;
    let body = build_login_response(&state, &user, &csrf).await?;
    audit(
        &state,
        None,
        "auth.setup",
        None,
        Some("user"),
        Some(&user_id),
        "success",
        None,
        Some(json!({"username": username})),
        Some(&headers),
    )
    .await;
    record_access_event(
        &state,
        panel_access_event(
            "panel_setup",
            "success",
            &user.username,
            &headers,
            Some(&session_id),
            json!({"method": "setup_token"}),
        ),
    )
    .await;
    let cookie = session_cookie(&state, &token, None);
    let mut resp = Json(body).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal("bad cookie"))?,
    );
    Ok(resp)
}

fn login_limit_key(headers: &HeaderMap, username: &str) -> String {
    format!(
        "{}|{username}",
        client_ip(headers).unwrap_or_else(|| "local".into())
    )
}

fn login_limit_blocked(state: &AppState, key: &str) -> bool {
    let now = now_ms();
    let mut map = state
        .login_limiter
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((count, start)) = map.get(key) {
        if now - *start > 300_000 {
            map.remove(key);
            return false;
        }
        return *count >= 10;
    }
    false
}

fn login_limit_record(state: &AppState, key: &str) {
    let now = now_ms();
    let mut map = state
        .login_limiter
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(key.to_string()).or_insert((0, now));
    if now - entry.1 > 300_000 {
        *entry = (0, now);
    }
    entry.0 += 1;
}

fn login_limit_clear(state: &AppState, key: &str) {
    let mut map = state
        .login_limiter
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    map.remove(key);
}

pub async fn auth_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    let username = req.username.trim().to_lowercase();
    let limit_key = login_limit_key(&headers, &username);
    if login_limit_blocked(&state, &limit_key) {
        record_access_event(
            &state,
            panel_access_event(
                "panel_login_failed",
                "failure",
                &username,
                &headers,
                None,
                json!({"reason": "rate_limited"}),
            ),
        )
        .await;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many login attempts; try again later",
        ));
    }
    let user = state
        .store
        .get_user_by_username(&username)
        .await
        .map_err(db_err)?;
    let fail = || ApiError::unauthorized("invalid_credentials", "invalid username or password");
    let Some(user) = user else {
        login_limit_record(&state, &limit_key);
        audit(
            &state,
            None,
            "auth.login",
            None,
            Some("user"),
            Some(&username),
            "failure",
            Some("invalid_credentials"),
            None,
            Some(&headers),
        )
        .await;
        record_access_event(
            &state,
            panel_access_event(
                "panel_login_failed",
                "failure",
                &username,
                &headers,
                None,
                json!({"reason": "invalid_credentials"}),
            ),
        )
        .await;
        return Err(fail());
    };
    let (_, locked_until) = state
        .store
        .get_login_failure_state(&user.id)
        .await
        .unwrap_or((0, None));
    if locked_until.is_some_and(|t| t > now_ms()) {
        audit(
            &state,
            None,
            "auth.login",
            None,
            Some("user"),
            Some(&user.id),
            "failure",
            Some("account_locked"),
            None,
            Some(&headers),
        )
        .await;
        record_access_event(
            &state,
            panel_access_event(
                "panel_login_failed",
                "failure",
                &user.username,
                &headers,
                None,
                json!({"reason": "account_locked"}),
            ),
        )
        .await;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "account_locked",
            "account temporarily locked due to repeated login failures",
        ));
    }
    if user.status != "active" || !verify_password(&req.password, &user.password_hash) {
        let _ = state
            .store
            .record_login_failure(&user.id, 5, 15 * 60_000)
            .await;
        login_limit_record(&state, &limit_key);
        audit(
            &state,
            None,
            "auth.login",
            None,
            Some("user"),
            Some(&user.id),
            "failure",
            Some("invalid_credentials"),
            None,
            Some(&headers),
        )
        .await;
        record_access_event(
            &state,
            panel_access_event(
                "panel_login_failed",
                "failure",
                &user.username,
                &headers,
                None,
                json!({"reason": "invalid_credentials"}),
            ),
        )
        .await;
        return Err(fail());
    }
    if user.totp_enabled {
        let code = req.totp.as_deref().unwrap_or("").trim();
        if code.is_empty() {
            record_access_event(
                &state,
                panel_access_event(
                    "panel_login_failed",
                    "failure",
                    &user.username,
                    &headers,
                    None,
                    json!({"reason": "totp_required"}),
                ),
            )
            .await;
            return Err(ApiError::unauthorized(
                "totp_required",
                "TOTP code is required",
            ));
        }
        if !verify_user_totp(&state, &user.id, code).await {
            let _ = state
                .store
                .record_login_failure(&user.id, 5, 15 * 60_000)
                .await;
            login_limit_record(&state, &limit_key);
            record_access_event(
                &state,
                panel_access_event(
                    "panel_login_failed",
                    "failure",
                    &user.username,
                    &headers,
                    None,
                    json!({"reason": "invalid_totp"}),
                ),
            )
            .await;
            return Err(ApiError::unauthorized(
                "invalid_totp",
                "invalid TOTP or recovery code",
            ));
        }
    }
    let (token, csrf, session_id) = create_session_for_user(&state, &user.id, &headers).await?;
    let _ = state.store.reset_login_failures(&user.id).await;
    login_limit_clear(&state, &limit_key);
    let _ = state.store.update_last_login(&user.id).await;
    let user = state
        .store
        .get_user_by_id(&user.id)
        .await
        .map_err(db_err)?
        .unwrap_or(user);
    let body = build_login_response(&state, &user, &csrf).await?;
    audit(
        &state,
        None,
        "auth.login",
        None,
        Some("user"),
        Some(&user.id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    record_access_event(
        &state,
        panel_access_event(
            "panel_login",
            "success",
            &user.username,
            &headers,
            Some(&session_id),
            json!({"method": "password"}),
        ),
    )
    .await;
    let cookie = session_cookie(&state, &token, None);
    let mut resp = Json(body).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal("bad cookie"))?,
    );
    Ok(resp)
}

pub async fn auth_logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let _ = state.store.revoke_session(&auth.session_id).await;
    audit(
        &state,
        Some(&auth),
        "auth.logout",
        None,
        Some("session"),
        Some(&auth.session_id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    record_access_event(
        &state,
        panel_access_event(
            "panel_logout",
            "success",
            &auth.username,
            &headers,
            Some(&auth.session_id),
            json!({}),
        ),
    )
    .await;
    let cookie = session_cookie(&state, "", Some(0));
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal("bad cookie"))?,
    );
    Ok(resp)
}

pub async fn auth_me(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<AuthMe>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let user = state
        .store
        .get_user_by_id(&auth.user_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::unauthorized("unauthorized", "user missing"))?;
    let roles = auth
        .roles
        .iter()
        .map(|r| RoleBindingDto {
            role_id: r.role_id.clone(),
            role_name: r.role_name.clone(),
            scope_type: r.scope_type.clone(),
            scope_id: r.scope_id.clone(),
        })
        .collect();
    Ok(Json(AuthMe {
        user: user_to_dto(&user, &auth.roles),
        permissions: auth.permissions,
        host_scope: "all".into(),
        roles,
        initialized: true,
    }))
}

pub async fn auth_csrf(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let csrf = random_token(24);
    state
        .store
        .update_session_csrf(&auth.session_id, &sha256_hex(&csrf))
        .await
        .map_err(db_err)?;
    Ok(Json(json!({"csrf_token": csrf})))
}

pub async fn users_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:read")?;
    let users = state.store.list_users().await.map_err(db_err)?;
    let mut items = Vec::new();
    for u in users {
        let roles = state.store.role_bindings(&u.id).await.map_err(db_err)?;
        items.push(user_to_dto(&u, &roles));
    }
    Ok(Json(json!({ "items": items })))
}

pub async fn users_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateUserRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:manage")?;
    check_csrf(&auth, &headers)?;
    let username = req.username.trim().to_lowercase();
    if !valid_username(&username) {
        return Err(ApiError::bad_request("invalid username"));
    }
    validate_password(&req.password, &username)?;
    if state
        .store
        .get_user_by_username(&username)
        .await
        .map_err(db_err)?
        .is_some()
    {
        return Err(ApiError::conflict(
            "already_exists",
            "username already exists",
        ));
    }
    let roles = state.store.list_roles().await.map_err(db_err)?;
    let role_ids: Vec<String> = if req.role_ids.is_empty() {
        vec!["role-viewer".into()]
    } else {
        req.role_ids.clone()
    };
    for rid in &role_ids {
        if !roles.iter().any(|r| &r.id == rid || &r.name == rid) {
            return Err(ApiError::bad_request(format!("unknown role: {rid}")));
        }
    }
    let id = new_id();
    let display = req.display_name.unwrap_or_else(|| username.clone());
    let hash = hash_password(&req.password)?;
    state
        .store
        .create_user(
            &id,
            &username,
            &display,
            req.email.as_deref(),
            &hash,
            "active",
        )
        .await
        .map_err(db_err)?;
    for rid in &role_ids {
        let canonical = roles
            .iter()
            .find(|r| &r.id == rid || &r.name == rid)
            .map(|r| r.id.clone())
            .unwrap_or_else(|| rid.clone());
        state
            .store
            .assign_role(&id, &canonical)
            .await
            .map_err(db_err)?;
    }
    audit(
        &state,
        Some(&auth),
        "users.create",
        None,
        Some("user"),
        Some(&id),
        "success",
        None,
        Some(json!({"username": username, "roles": role_ids})),
        Some(&headers),
    )
    .await;
    let user = state
        .store
        .get_user_by_id(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::internal("created user missing"))?;
    let bindings = state.store.role_bindings(&id).await.map_err(db_err)?;
    Ok(created(user_to_dto(&user, &bindings)))
}

pub async fn user_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<UserDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:read")?;
    let user = state
        .store
        .get_user_by_id(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    let bindings = state.store.role_bindings(&id).await.map_err(db_err)?;
    Ok(Json(user_to_dto(&user, &bindings)))
}

pub async fn user_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateUserRequest>,
) -> Result<Json<UserDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:manage")?;
    check_csrf(&auth, &headers)?;
    let existing = state
        .store
        .get_user_by_id(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    let display = req
        .display_name
        .unwrap_or_else(|| existing.display_name.clone());
    let email = req.email.or(existing.email.clone());
    let status = req.status.unwrap_or_else(|| existing.status.clone());
    if !matches!(status.as_str(), "active" | "disabled") {
        return Err(ApiError::bad_request("status must be active or disabled"));
    }
    if id == auth.user_id && status != "active" {
        return Err(ApiError::bad_request("cannot disable your own account"));
    }
    state
        .store
        .update_user(&id, &display, email.as_deref(), &status)
        .await
        .map_err(db_err)?;
    if let Some(role_ids) = req.role_ids {
        let roles = state.store.list_roles().await.map_err(db_err)?;
        for rid in &role_ids {
            if !roles.iter().any(|r| &r.id == rid || &r.name == rid) {
                return Err(ApiError::bad_request(format!("unknown role: {rid}")));
            }
        }
        state.store.clear_user_roles(&id).await.map_err(db_err)?;
        for rid in &role_ids {
            let canonical = roles
                .iter()
                .find(|r| &r.id == rid || &r.name == rid)
                .map(|r| r.id.clone())
                .unwrap_or_else(|| rid.clone());
            state
                .store
                .assign_role(&id, &canonical)
                .await
                .map_err(db_err)?;
        }
    }
    if status == "disabled" {
        let _ = state.store.revoke_user_sessions(&id).await;
    }
    audit(
        &state,
        Some(&auth),
        "users.update",
        None,
        Some("user"),
        Some(&id),
        "success",
        None,
        Some(json!({"status": status})),
        Some(&headers),
    )
    .await;
    let user = state
        .store
        .get_user_by_id(&id)
        .await
        .map_err(db_err)?
        .unwrap_or(existing);
    let bindings = state.store.role_bindings(&id).await.map_err(db_err)?;
    Ok(Json(user_to_dto(&user, &bindings)))
}

pub async fn user_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:manage")?;
    check_csrf(&auth, &headers)?;
    if id == auth.user_id {
        return Err(ApiError::bad_request("cannot delete your own account"));
    }
    let target = state
        .store
        .get_user_by_id(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    let bindings = state.store.role_bindings(&id).await.map_err(db_err)?;
    if bindings.iter().any(|b| b.role_name == "super_admin") {
        let all = state.store.list_users().await.map_err(db_err)?;
        let mut supers = 0;
        for u in all {
            if u.status == "active" {
                let bs = state.store.role_bindings(&u.id).await.map_err(db_err)?;
                if bs.iter().any(|b| b.role_name == "super_admin") {
                    supers += 1;
                }
            }
        }
        if supers <= 1 {
            return Err(ApiError::bad_request("cannot delete the last super_admin"));
        }
    }
    state.store.delete_user(&id).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "users.delete",
        None,
        Some("user"),
        Some(&id),
        "success",
        None,
        Some(json!({"username": target.username})),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn user_reset_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ResetPasswordRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:manage")?;
    check_csrf(&auth, &headers)?;
    let target = state
        .store
        .get_user_by_id(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("user not found"))?;
    let password = req
        .new_password
        .unwrap_or_else(|| format!("Rp!{}", random_token(12)));
    validate_password(&password, &target.username)?;
    let hash = hash_password(&password)?;
    state
        .store
        .update_password(&id, &hash)
        .await
        .map_err(db_err)?;
    state
        .store
        .revoke_user_sessions(&id)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "users.reset_password",
        None,
        Some("user"),
        Some(&id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(Json(json!({"user_id": id, "password": password})))
}

pub async fn roles_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:read")?;
    let roles = state.store.list_roles().await.map_err(db_err)?;
    let items: Vec<RoleDto> = roles
        .into_iter()
        .map(|r| RoleDto {
            id: r.id,
            name: r.name,
            description: r.description,
            built_in: r.built_in,
            permissions: r.permissions,
        })
        .collect();
    Ok(Json(json!({"items": items, "permissions": perm::ALL})))
}

pub async fn roles_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateRoleRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "users:manage")?;
    check_csrf(&auth, &headers)?;
    let name = req.name.trim().to_lowercase();
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
    {
        return Err(ApiError::bad_request("invalid role name"));
    }
    if name == perm::SUPER_ADMIN
        || state
            .store
            .list_roles()
            .await
            .map_err(db_err)?
            .iter()
            .any(|r| r.name == name)
    {
        return Err(ApiError::conflict(
            "already_exists",
            "role name already exists",
        ));
    }
    for p in &req.permissions {
        if p == "*" || !perm::ALL.contains(&p.as_str()) {
            return Err(ApiError::bad_request(format!("invalid permission: {p}")));
        }
    }
    let id = new_id();
    state
        .store
        .create_role(
            &id,
            &name,
            req.description.as_deref().unwrap_or(""),
            &req.permissions,
        )
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "roles.create",
        None,
        Some("role"),
        Some(&id),
        "success",
        None,
        Some(json!({"name": name, "permissions": req.permissions})),
        Some(&headers),
    )
    .await;
    let dto = RoleDto {
        id,
        name,
        description: req.description.unwrap_or_default(),
        built_in: false,
        permissions: req.permissions,
    };
    Ok(created(dto))
}

#[derive(Debug, Deserialize)]
pub struct PasswordChangeRequest {
    pub current_password: String,
    pub new_password: String,
}

pub async fn auth_password_change(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<PasswordChangeRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let user = state
        .store
        .get_user_by_id(&auth.user_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::unauthorized("unauthorized", "user missing"))?;
    if !verify_password(&req.current_password, &user.password_hash) {
        return Err(ApiError::bad_request("current password is incorrect"));
    }
    validate_password(&req.new_password, &user.username)?;
    let hash = hash_password(&req.new_password)?;
    state
        .store
        .update_password(&user.id, &hash)
        .await
        .map_err(db_err)?;
    state
        .store
        .revoke_other_sessions(&user.id, &auth.session_id)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "auth.password_change",
        None,
        Some("user"),
        Some(&user.id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Debug, Deserialize)]
pub struct ProfileUpdateRequest {
    pub display_name: Option<String>,
    pub email: Option<String>,
}

pub async fn auth_profile_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ProfileUpdateRequest>,
) -> Result<Json<UserDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let user = state
        .store
        .get_user_by_id(&auth.user_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::unauthorized("unauthorized", "user missing"))?;
    let display_name = req
        .display_name
        .unwrap_or_else(|| user.display_name.clone())
        .trim()
        .to_string();
    if display_name.is_empty() || display_name.len() > 128 {
        return Err(ApiError::bad_request("display_name must be 1-128 chars"));
    }
    let email = match req.email {
        Some(v) => {
            let v = v.trim().to_string();
            if v.is_empty() {
                None
            } else if v.len() > 255 || !v.contains('@') || v.contains(char::is_whitespace) {
                return Err(ApiError::bad_request("invalid email"));
            } else {
                Some(v)
            }
        }
        None => user.email.clone(),
    };
    state
        .store
        .update_profile(&user.id, &display_name, email.as_deref())
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "auth.profile_update",
        None,
        Some("user"),
        Some(&user.id),
        "success",
        None,
        Some(json!({"display_name": display_name})),
        Some(&headers),
    )
    .await;
    let updated = state
        .store
        .get_user_by_id(&user.id)
        .await
        .map_err(db_err)?
        .unwrap_or(user);
    let bindings = state
        .store
        .role_bindings(&updated.id)
        .await
        .map_err(db_err)?;
    Ok(Json(user_to_dto(&updated, &bindings)))
}

pub async fn auth_sessions_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let sessions = state
        .store
        .list_sessions(&auth.user_id)
        .await
        .map_err(db_err)?;
    let items: Vec<SessionDto> = sessions
        .into_iter()
        .map(|s| SessionDto {
            current: s.id == auth.session_id,
            id: s.id,
            ip: s.ip,
            user_agent: s.user_agent,
            created_at: s.created_at,
            last_seen_at: s.last_seen_at,
            expires_at: s.expires_at,
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn auth_session_revoke(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    if id == auth.session_id {
        return Err(ApiError::bad_request(
            "use logout to end the current session",
        ));
    }
    let revoked = state
        .store
        .revoke_session_for_user(&id, &auth.user_id)
        .await
        .map_err(db_err)?;
    if !revoked {
        return Err(ApiError::not_found("session not found"));
    }
    audit(
        &state,
        Some(&auth),
        "auth.session_revoke",
        None,
        Some("session"),
        Some(&id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn auth_logout_all(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    state
        .store
        .revoke_user_sessions(&auth.user_id)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "auth.logout_all",
        None,
        Some("user"),
        Some(&auth.user_id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    let cookie = session_cookie(&state, "", Some(0));
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal("bad cookie"))?,
    );
    Ok(resp)
}

fn token_row_to_dto(row: rspanel_storage::ApiTokenRow) -> ApiTokenDto {
    ApiTokenDto {
        id: row.id,
        name: row.name,
        scopes: row.scopes,
        host_scope: row
            .host_scope
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("all")
            .to_string(),
        created_at: row.created_at,
        last_used_at: row.last_used_at,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
    }
}

pub async fn tokens_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let rows = state
        .store
        .list_api_tokens(&auth.user_id)
        .await
        .map_err(db_err)?;
    let items: Vec<ApiTokenDto> = rows.into_iter().map(token_row_to_dto).collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn tokens_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateTokenRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let name = req.name.trim().to_string();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("token name must be 1-128 chars"));
    }
    if let Some(exp) = req.expires_at
        && exp <= now_ms()
    {
        return Err(ApiError::bad_request("expires_at must be in the future"));
    }
    let creator_perms = state
        .store
        .user_permissions(&auth.user_id)
        .await
        .map_err(db_err)?;
    let creator_has = |p: &str| creator_perms.iter().any(|u| u == "*" || u == p);
    let scopes: Vec<String> = match req.scopes {
        None => perm::ALL
            .iter()
            .filter(|p| p.ends_with(":read"))
            .filter(|p| creator_has(p))
            .map(|p| p.to_string())
            .collect(),
        Some(v) => {
            if v.is_empty() {
                return Err(ApiError::bad_request("scopes must not be empty"));
            }
            let mut out = Vec::new();
            for p in v {
                if p == "*" || !perm::ALL.contains(&p.as_str()) {
                    return Err(ApiError::bad_request(format!("invalid scope: {p}")));
                }
                if !creator_has(&p) {
                    return Err(ApiError::forbidden(format!(
                        "scope exceeds creator permissions: {p}"
                    )));
                }
                if !out.contains(&p) {
                    out.push(p);
                }
            }
            out
        }
    };
    let id = new_id();
    let secret = random_token(32);
    let full_token = format!("rsp_{id}_{secret}");
    let host_scope = json!({"type": "all"});
    state
        .store
        .create_api_token(
            &id,
            &auth.user_id,
            &name,
            &sha256_hex(&secret),
            &scopes,
            &host_scope,
            req.expires_at,
        )
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "tokens.create",
        None,
        Some("api_token"),
        Some(&id),
        "success",
        None,
        Some(json!({"name": name, "scopes": scopes})),
        Some(&headers),
    )
    .await;
    let dto = ApiTokenDto {
        id,
        name,
        scopes,
        host_scope: "all".into(),
        created_at: now_ms(),
        last_used_at: None,
        expires_at: req.expires_at,
        revoked_at: None,
    };
    Ok(created(CreatedTokenResponse {
        token: dto,
        secret: full_token,
    }))
}

pub async fn token_revoke(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let revoked = state
        .store
        .revoke_api_token(&id, &auth.user_id)
        .await
        .map_err(db_err)?;
    if !revoked {
        return Err(ApiError::not_found("token not found"));
    }
    audit(
        &state,
        Some(&auth),
        "tokens.revoke",
        None,
        Some("api_token"),
        Some(&id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn totp_aad(secret_id: &str) -> String {
    format!("totp:{secret_id}")
}

async fn load_totp_secret(state: &AppState, secret_id: &str) -> Result<Vec<u8>, ApiError> {
    let row = state
        .store
        .get_secret(secret_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::internal("TOTP secret missing"))?;
    let plaintext = totp::decrypt_secret(&state.master_key, &row.aad, &row.ciphertext, &row.nonce)
        .map_err(|e| ApiError::internal(format!("decrypt TOTP secret failed: {e}")))?;
    rspanel_totp_decode(&plaintext).ok_or_else(|| ApiError::internal("invalid TOTP secret"))
}

fn rspanel_totp_decode(secret_b32: &str) -> Option<Vec<u8>> {
    crate::totp::base32_decode(secret_b32)
}

async fn verify_user_totp(state: &AppState, user_id: &str, code: &str) -> bool {
    let Ok((enabled, secret_id, _, last_step)) = state.store.get_totp_state(user_id).await else {
        return false;
    };
    if !enabled {
        return false;
    }
    if let Some(secret_id) = secret_id
        && let Ok(secret) = load_totp_secret(state, &secret_id).await
        && let Some(step) = totp::verify_totp(&secret, code, now_ms())
        && last_step.is_none_or(|last| step > last)
    {
        let _ = state.store.set_totp_last_step(user_id, step).await;
        return true;
    }
    let hash = totp::hash_recovery_code(code);
    matches!(
        state.store.use_recovery_code(user_id, &hash).await,
        Ok(true)
    )
}

#[derive(Debug, Deserialize)]
pub struct TotpSetupRequest {
    pub password: String,
}

pub async fn totp_setup(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<TotpSetupRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let user = state
        .store
        .get_user_by_id(&auth.user_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::unauthorized("unauthorized", "user missing"))?;
    if user.totp_enabled {
        return Err(ApiError::conflict(
            "totp_already_enabled",
            "TOTP is already enabled; disable it first",
        ));
    }
    if !verify_password(&req.password, &user.password_hash) {
        return Err(ApiError::bad_request("password is incorrect"));
    }
    let secret_bytes = totp::generate_secret_bytes();
    let secret_b32 = totp::base32_encode(&secret_bytes);
    let secret_id = new_id();
    let aad = totp_aad(&secret_id);
    let (ciphertext, nonce) =
        totp::encrypt_secret(&state.master_key, &aad, &secret_b32).map_err(ApiError::internal)?;
    let previous = state
        .store
        .get_totp_state(&user.id)
        .await
        .map_err(db_err)?
        .1;
    state
        .store
        .create_secret(
            &secret_id,
            &format!("totp:{}", user.username),
            "totp",
            &ciphertext,
            &nonce,
            1,
            &aad,
            Some(&user.id),
        )
        .await
        .map_err(db_err)?;
    state
        .store
        .set_totp_pending(&user.id, &secret_id)
        .await
        .map_err(db_err)?;
    if let Some(old) = previous {
        let _ = state.store.delete_secret(&old).await;
    }
    audit(
        &state,
        Some(&auth),
        "auth.totp_setup",
        None,
        Some("user"),
        Some(&user.id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    let otpauth_url = format!(
        "otpauth://totp/RsPanel:{}?secret={}&issuer=RsPanel&algorithm=SHA1&digits=6&period=30",
        user.username, secret_b32
    );
    Ok(Json(json!({
        "secret": secret_b32,
        "otpauth_url": otpauth_url
    })))
}

#[derive(Debug, Deserialize)]
pub struct TotpEnableRequest {
    pub code: String,
}

pub async fn totp_enable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<TotpEnableRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let user = state
        .store
        .get_user_by_id(&auth.user_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::unauthorized("unauthorized", "user missing"))?;
    if user.totp_enabled {
        return Err(ApiError::conflict(
            "totp_already_enabled",
            "TOTP is already enabled",
        ));
    }
    let (_, secret_id, _, _) = state.store.get_totp_state(&user.id).await.map_err(db_err)?;
    let secret_id =
        secret_id.ok_or_else(|| ApiError::bad_request("TOTP setup has not been started"))?;
    let secret = load_totp_secret(&state, &secret_id).await?;
    if totp::verify_totp(&secret, &req.code, now_ms()).is_none() {
        return Err(ApiError::bad_request("invalid TOTP code"));
    }
    let recovery_codes = totp::generate_recovery_codes();
    let hashes: Vec<String> = recovery_codes
        .iter()
        .map(|c| totp::hash_recovery_code(c))
        .collect();
    state
        .store
        .enable_user_totp(
            &user.id,
            &serde_json::to_string(&hashes).unwrap_or_default(),
        )
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "auth.totp_enable",
        None,
        Some("user"),
        Some(&user.id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(Json(json!({
        "enabled": true,
        "recovery_codes": recovery_codes
    })))
}

#[derive(Debug, Deserialize)]
pub struct TotpDisableRequest {
    pub password: String,
    pub code: String,
}

pub async fn totp_disable(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<TotpDisableRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let user = state
        .store
        .get_user_by_id(&auth.user_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::unauthorized("unauthorized", "user missing"))?;
    if !user.totp_enabled {
        return Err(ApiError::bad_request("TOTP is not enabled"));
    }
    if !verify_password(&req.password, &user.password_hash) {
        return Err(ApiError::bad_request("password is incorrect"));
    }
    if !verify_user_totp(&state, &user.id, &req.code).await {
        return Err(ApiError::bad_request("invalid TOTP or recovery code"));
    }
    let (_, secret_id, _, _) = state.store.get_totp_state(&user.id).await.map_err(db_err)?;
    state
        .store
        .disable_user_totp(&user.id)
        .await
        .map_err(db_err)?;
    if let Some(sid) = secret_id {
        let _ = state.store.delete_secret(&sid).await;
    }
    audit(
        &state,
        Some(&auth),
        "auth.totp_disable",
        None,
        Some("user"),
        Some(&user.id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}
