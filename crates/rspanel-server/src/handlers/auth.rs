use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_core::permissions as perm;
use rspanel_proto::*;
use rspanel_storage::AccessEventRow;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::handlers::record_access_event;
use crate::http_util::*;
use crate::state::AppState;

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

pub async fn auth_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    let username = req.username.trim().to_lowercase();
    let user = state
        .store
        .get_user_by_username(&username)
        .await
        .map_err(db_err)?;
    let fail = || ApiError::unauthorized("invalid_credentials", "invalid username or password");
    let Some(user) = user else {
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
    if user.status != "active" || !verify_password(&req.password, &user.password_hash) {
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
        let reason = if req.totp.as_deref().unwrap_or("").is_empty() {
            "totp_required"
        } else {
            "invalid_totp"
        };
        record_access_event(
            &state,
            panel_access_event(
                "panel_login_failed",
                "failure",
                &user.username,
                &headers,
                None,
                json!({"reason": reason}),
            ),
        )
        .await;
        return Err(if reason == "totp_required" {
            ApiError::unauthorized("totp_required", "TOTP code is required")
        } else {
            ApiError::unauthorized(
                "invalid_totp",
                "TOTP verification is not enabled in this baseline build",
            )
        });
    }
    let (token, csrf, session_id) = create_session_for_user(&state, &user.id, &headers).await?;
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
