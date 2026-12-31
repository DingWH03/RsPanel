//! Idempotency-Key middleware for mutating HTTP requests (24h replay window).
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use rspanel_core::ids::now_ms;
use rspanel_storage::IdempotencyRow;
use sha2::{Digest, Sha256};
use std::sync::Arc;

use crate::http_util::{ApiError, authenticate};
use crate::state::AppState;

const IDEMPOTENCY_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_CACHED_RESPONSE: usize = 1024 * 1024;

fn replay_response(row: &IdempotencyRow) -> Response {
    let bytes = row
        .response_body
        .as_deref()
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .unwrap_or_default();
    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() =
        StatusCode::from_u16(row.status_code.unwrap_or(200).clamp(100, 599) as u16)
            .unwrap_or(StatusCode::OK);
    if let Some(ct) = &row.content_type
        && let Ok(v) = HeaderValue::from_str(ct)
    {
        resp.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    if let Some(loc) = &row.location
        && let Ok(v) = HeaderValue::from_str(loc)
    {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp.headers_mut()
        .insert("idempotency-replayed", HeaderValue::from_static("true"));
    resp
}

pub async fn idempotency_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(req).await;
    }
    let Some(raw_key) = req.headers().get("idempotency-key") else {
        return next.run(req).await;
    };
    let Ok(key_str) = raw_key.to_str() else {
        return ApiError::bad_request("invalid Idempotency-Key").into_response();
    };
    let key = key_str.trim().to_string();
    if key.is_empty() || key.len() > 128 || key.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return ApiError::bad_request("Idempotency-Key must be 1-128 non-whitespace characters")
            .into_response();
    }
    let auth = match authenticate(&state, req.headers()).await {
        Ok(a) => a,
        Err(_) => return next.run(req).await,
    };
    let path_query = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or(req.uri().path())
        .to_string();
    let scope_full = format!("{} {}", method, path_query);
    let scope = if scope_full.len() <= 255 {
        scope_full.clone()
    } else {
        let mut h = Sha256::new();
        h.update(scope_full.as_bytes());
        format!("sha256:{}", hex::encode(h.finalize()))
    };
    let host_id = "local";
    let (parts, body) = req.into_parts();
    let bytes = match to_bytes(body, 16 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "request body too large",
            )
            .into_response();
        }
    };
    let mut hasher = Sha256::new();
    hasher.update(method.as_str().as_bytes());
    hasher.update(b" ");
    hasher.update(scope_full.as_bytes());
    hasher.update(b"\n");
    hasher.update(&bytes);
    let request_hash = format!("sha256:{}", hex::encode(hasher.finalize()));

    let existing = match state
        .store
        .get_idempotency_key(&auth.user_id, host_id, &scope, &key)
        .await
    {
        Ok(v) => v,
        Err(e) => return ApiError::internal(e.to_string()).into_response(),
    };
    if let Some(row) = existing {
        if row.expires_at > now_ms() {
            if row.request_hash != request_hash {
                return ApiError::new(
                    StatusCode::CONFLICT,
                    "idempotency_conflict",
                    "Idempotency-Key was already used with a different request",
                )
                .into_response();
            }
            return replay_response(&row);
        }
        let _ = state
            .store
            .delete_idempotency_key(&auth.user_id, host_id, &scope, &key)
            .await;
    }

    let req = Request::from_parts(parts, Body::from(bytes));
    let response = next.run(req).await;
    let status = response.status();
    if status.is_server_error() {
        return response;
    }
    let (parts, body) = response.into_parts();
    let resp_bytes = match to_bytes(body, 16 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return Response::from_parts(parts, Body::empty()),
    };
    if resp_bytes.len() <= MAX_CACHED_RESPONSE {
        let now = now_ms();
        let row = IdempotencyRow {
            user_id: auth.user_id.clone(),
            host_id: host_id.to_string(),
            scope: scope.clone(),
            idem_key: key.clone(),
            request_hash: request_hash.clone(),
            status_code: Some(status.as_u16() as i64),
            response_body: Some(base64::engine::general_purpose::STANDARD.encode(&resp_bytes)),
            content_type: parts
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            location: parts
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            created_at: now,
            expires_at: now + IDEMPOTENCY_TTL_MS,
        };
        match state.store.put_idempotency_key(&row).await {
            Ok(true) => {}
            Ok(false) => {
                // Concurrent duplicate: replay the winner if request matches, else 409.
                if let Ok(Some(winner)) = state
                    .store
                    .get_idempotency_key(&auth.user_id, host_id, &scope, &key)
                    .await
                {
                    if winner.request_hash != request_hash {
                        return ApiError::new(
                            StatusCode::CONFLICT,
                            "idempotency_conflict",
                            "Idempotency-Key was already used with a different request",
                        )
                        .into_response();
                    }
                    return replay_response(&winner);
                }
            }
            Err(e) => tracing::warn!("idempotency store failed: {e}"),
        }
    }
    Response::from_parts(parts, Body::from(resp_bytes))
}
