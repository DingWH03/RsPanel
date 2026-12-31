use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use rspanel_core::ids::new_id;
use rspanel_proto::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::http_util::*;
use crate::state::{AppState, TerminalSession};

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct ListQuery {
    pub host_id: Option<String>,
    pub path: String,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
    pub sort: Option<String>,
    pub show_hidden: Option<bool>,
}

pub async fn files_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<FileListResponse>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:read")?;
    let host_id = q.host_id.unwrap_or_else(|| "local".into());
    ensure_local(&host_id)?;
    if q.path.is_empty() {
        return Err(ApiError::bad_request("path is required"));
    }
    let value = agent_call(&state, "files.list", json!({
        "path": q.path, "limit": q.limit.unwrap_or(500), "offset": q.offset.unwrap_or(0),
        "sort": q.sort.unwrap_or_else(|| "name".into()), "show_hidden": q.show_hidden.unwrap_or(false)
    })).await?;
    let res: FileListResponse =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(res))
}

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    pub host_id: Option<String>,
    pub path: String,
}

pub async fn files_stat(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<PathQuery>,
) -> Result<Json<FileStat>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:read")?;
    let host_id = q.host_id.unwrap_or_else(|| "local".into());
    ensure_local(&host_id)?;
    let value = agent_call(&state, "files.stat", json!({"path": q.path})).await?;
    let stat: FileStat =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(stat))
}

#[derive(Debug, Deserialize)]
pub struct ReadQuery {
    pub host_id: Option<String>,
    pub path: String,
    pub offset: Option<u64>,
    pub length: Option<u64>,
}

pub async fn files_read(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<ReadQuery>,
) -> Result<Json<FileReadResponse>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:read")?;
    let host_id = q.host_id.unwrap_or_else(|| "local".into());
    ensure_local(&host_id)?;
    let value = agent_call(&state, "files.read", json!({
        "path": q.path, "offset": q.offset.unwrap_or(0), "length": q.length.unwrap_or(2 * 1024 * 1024)
    })).await?;
    let res: FileReadResponse =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(res))
}

fn parse_byte_range(raw: &str, size: u64) -> Result<(u64, u64), String> {
    let raw = raw.trim();
    let spec = raw
        .strip_prefix("bytes=")
        .ok_or_else(|| "unsupported range unit".to_string())?;
    if spec.contains(',') {
        return Err("multiple ranges are not supported".into());
    }
    let (start_s, end_s) = spec
        .split_once('-')
        .ok_or_else(|| "malformed range".to_string())?;
    if size == 0 {
        return Err("empty file".into());
    }
    if start_s.trim().is_empty() {
        let suffix: u64 = end_s
            .trim()
            .parse()
            .map_err(|_| "invalid suffix range".to_string())?;
        if suffix == 0 {
            return Err("invalid suffix range".into());
        }
        let start = size.saturating_sub(suffix);
        return Ok((start, size - 1));
    }
    let start: u64 = start_s
        .trim()
        .parse()
        .map_err(|_| "invalid range start".to_string())?;
    if start >= size {
        return Err("range start beyond end".into());
    }
    let end = if end_s.trim().is_empty() {
        size - 1
    } else {
        let parsed: u64 = end_s
            .trim()
            .parse()
            .map_err(|_| "invalid range end".to_string())?;
        parsed.min(size - 1)
    };
    if start > end {
        return Err("range start after end".into());
    }
    Ok((start, end))
}

struct FileChunkState {
    state: Arc<AppState>,
    path: String,
    pos: u64,
    end: u64,
    done: bool,
}

pub async fn files_download(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<ReadQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:read")?;
    let host_id = q.host_id.unwrap_or_else(|| "local".into());
    ensure_local(&host_id)?;
    let stat_value = agent_call(&state, "files.stat", json!({"path": q.path})).await?;
    let stat: FileStat =
        serde_json::from_value(stat_value).map_err(|e| ApiError::internal(e.to_string()))?;
    if stat.kind != "file" {
        return Err(ApiError::bad_request(
            "only regular files can be downloaded",
        ));
    }
    let etag = format!("\"{}\"", stat.etag);
    if let Some(inm) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        let matches = inm.trim() == "*"
            || inm
                .split(',')
                .map(|s| s.trim().trim_start_matches("W/"))
                .any(|s| s == etag || s.trim_matches('"') == stat.etag);
        if matches {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::NOT_MODIFIED;
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(header::ETAG, v);
            }
            return Ok(resp);
        }
    }
    let size = stat.size;
    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let (start, end, partial) = if let Some(raw) = range_header {
        match parse_byte_range(raw, size) {
            Ok((s, e)) => (s, e, true),
            Err(msg) => {
                let mut resp =
                    ApiError::new(StatusCode::RANGE_NOT_SATISFIABLE, "invalid_range", msg)
                        .into_response();
                if let Ok(v) = HeaderValue::from_str(&format!("bytes */{size}")) {
                    resp.headers_mut().insert(header::CONTENT_RANGE, v);
                }
                return Ok(resp);
            }
        }
    } else if q.offset.is_some() || q.length.is_some() {
        if size == 0 {
            (0, 0, false)
        } else {
            let s = q.offset.unwrap_or(0);
            if s >= size {
                return Err(ApiError::new(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    "invalid_range",
                    "offset beyond end of file",
                ));
            }
            let e = q
                .length
                .map(|len| s.saturating_add(len.max(1)).saturating_sub(1).min(size - 1))
                .unwrap_or(size - 1);
            (s, e, true)
        }
    } else if size > 0 {
        (0, size - 1, false)
    } else {
        (0, 0, false)
    };
    let content_len = if size == 0 { 0 } else { end - start + 1 };
    let filename = std::path::Path::new(&stat.path)
        .file_name()
        .map(|n| n.to_string_lossy().replace(['"', '\r', '\n'], "_"))
        .unwrap_or_else(|| "download.bin".into());
    let status = if partial && size > 0 {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let body = if content_len == 0 {
        Body::empty()
    } else {
        let stream_state = FileChunkState {
            state: state.clone(),
            path: stat.path.clone(),
            pos: start,
            end,
            done: false,
        };
        let stream = futures_util::stream::unfold(stream_state, |mut st| async move {
            if st.done || st.pos > st.end {
                return None;
            }
            let want = (st.end - st.pos + 1).min(256 * 1024);
            let value = match agent_call(
                &st.state,
                "files.read",
                json!({"path": st.path, "offset": st.pos, "length": want}),
            )
            .await
            {
                Ok(v) => v,
                Err(_) => {
                    st.done = true;
                    return Some((
                        Err::<Bytes, std::io::Error>(std::io::Error::other(
                            "agent read failed during download",
                        )),
                        st,
                    ));
                }
            };
            let parsed: FileReadResponse = match serde_json::from_value(value) {
                Ok(v) => v,
                Err(_) => {
                    st.done = true;
                    return Some((
                        Err(std::io::Error::other("invalid agent file chunk"))
                            as Result<Bytes, std::io::Error>,
                        st,
                    ));
                }
            };
            let bytes =
                match base64::engine::general_purpose::STANDARD.decode(parsed.content_base64) {
                    Ok(b) => b,
                    Err(_) => {
                        st.done = true;
                        return Some((Err(std::io::Error::other("bad base64 in file chunk")), st));
                    }
                };
            if bytes.is_empty() {
                return None;
            }
            let n = bytes.len() as u64;
            st.pos += n;
            if n < want || st.pos > st.end {
                st.done = true;
            }
            Some((Ok(Bytes::from(bytes)), st))
        });
        Body::from_stream(stream)
    };
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    if let Ok(v) = HeaderValue::from_str(&content_len.to_string()) {
        h.insert(header::CONTENT_LENGTH, v);
    }
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    if partial
        && size > 0
        && let Ok(v) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size}"))
    {
        h.insert(header::CONTENT_RANGE, v);
    }
    audit(
        &state,
        Some(&auth),
        "files.download",
        Some(&host_id),
        Some("file"),
        Some(&stat.path),
        "success",
        None,
        Some(json!({"size": size, "range": if partial { Some(format!("{start}-{end}")) } else { None }})),
        Some(&headers),
    )
    .await;
    Ok(resp)
}

#[derive(Debug, Deserialize)]
pub struct UploadQuery {
    pub host_id: Option<String>,
    pub path: String,
    pub expected_etag: Option<String>,
}

pub async fn files_upload(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> Result<Json<FileStat>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let host_id = q.host_id.unwrap_or_else(|| "local".into());
    ensure_local(&host_id)?;
    if let Some(len) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        && len > 2 * 1024 * 1024 * 1024
    {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "upload exceeds max_upload_bytes",
        ));
    }
    let begin = agent_call(
        &state,
        "files.upload.begin",
        json!({"path": q.path, "expected_etag": q.expected_etag}),
    )
    .await?;
    let upload_id = begin
        .get("upload_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("agent did not return upload_id"))?
        .to_string();
    let max_bytes = begin
        .get("max_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(2 * 1024 * 1024 * 1024);
    let mut stream = body.into_data_stream();
    let mut offset = 0u64;
    let mut failure: Option<ApiError> = None;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(b) => b,
            Err(e) => {
                failure = Some(ApiError::bad_request(format!("upload stream failed: {e}")));
                break;
            }
        };
        let mut pos = 0usize;
        while pos < chunk.len() {
            let end = (pos + 1024 * 1024).min(chunk.len());
            let slice = &chunk[pos..end];
            if offset.saturating_add(slice.len() as u64) > max_bytes {
                failure = Some(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "payload_too_large",
                    "upload exceeds configured max_upload_bytes",
                ));
                break;
            }
            let b64 = base64::engine::general_purpose::STANDARD.encode(slice);
            match agent_call(
                &state,
                "files.upload.chunk",
                json!({"upload_id": upload_id, "offset": offset, "content_base64": b64}),
            )
            .await
            {
                Ok(_) => offset += slice.len() as u64,
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
            pos = end;
        }
        if failure.is_some() {
            break;
        }
    }
    if let Some(err) = failure {
        let _ = agent_call(
            &state,
            "files.upload.abort",
            json!({"upload_id": upload_id}),
        )
        .await;
        return Err(err);
    }
    let value = match agent_call(
        &state,
        "files.upload.finish",
        json!({"upload_id": upload_id}),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            let _ = agent_call(
                &state,
                "files.upload.abort",
                json!({"upload_id": upload_id}),
            )
            .await;
            return Err(e);
        }
    };
    let stat: FileStat =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    audit(
        &state,
        Some(&auth),
        "files.write",
        Some(&host_id),
        Some("file"),
        Some(&stat.path),
        "success",
        None,
        Some(json!({"size": stat.size, "streamed": true})),
        Some(&headers),
    )
    .await;
    Ok(Json(stat))
}

pub async fn files_mkdir(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<MkdirRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let value = agent_call(
        &state,
        "files.mkdir",
        json!({"path": req.path, "parents": req.parents}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "files.mkdir",
        Some("local"),
        Some("file"),
        Some(&req.path),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

pub async fn files_rename(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<RenameRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let value = agent_call(
        &state,
        "files.rename",
        json!({"from": req.from, "to": req.to}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "files.rename",
        Some("local"),
        Some("file"),
        Some(&req.from),
        "success",
        None,
        Some(json!({"to": req.to})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

pub async fn files_remove(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<RemoveRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let value = agent_call(
        &state,
        "files.remove",
        json!({"path": req.path, "recursive": req.recursive, "confirm_name": req.confirm_name}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "files.remove",
        Some("local"),
        Some("file"),
        Some(&req.path),
        "success",
        None,
        Some(json!({"recursive": req.recursive})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

pub async fn files_chmod(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ChmodRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let value = agent_call(
        &state,
        "files.chmod",
        json!({"path": req.path, "mode": req.mode}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "files.chmod",
        Some("local"),
        Some("file"),
        Some(&req.path),
        "success",
        None,
        Some(json!({"mode": req.mode})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

pub async fn files_archive(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ArchiveRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let host_id = if req.host_id.is_empty() {
        "local".to_string()
    } else {
        req.host_id.clone()
    };
    ensure_local(&host_id)?;
    if req.paths.is_empty() || req.paths.len() > 200 {
        return Err(ApiError::bad_request("paths must contain 1..200 entries"));
    }
    let value = agent_call(
        &state,
        "files.archive",
        json!({"paths": req.paths, "destination": req.destination}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "files.archive",
        Some(&host_id),
        Some("file"),
        Some(&req.destination),
        "success",
        None,
        Some(json!({"paths": req.paths.len()})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

pub async fn files_extract(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ExtractRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let host_id = if req.host_id.is_empty() {
        "local".to_string()
    } else {
        req.host_id.clone()
    };
    ensure_local(&host_id)?;
    let value = agent_call(
        &state,
        "files.extract",
        json!({"archive": req.archive, "destination": req.destination}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "files.extract",
        Some(&host_id),
        Some("file"),
        Some(&req.archive),
        "success",
        None,
        Some(json!({"destination": req.destination})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

fn terminal_timeout_reason(
    created_at: i64,
    last_activity: i64,
    now: i64,
    idle_ms: i64,
    max_ms: i64,
) -> Option<&'static str> {
    if max_ms > 0 && now.saturating_sub(created_at) >= max_ms {
        return Some("max_duration");
    }
    if idle_ms > 0 && now.saturating_sub(last_activity) >= idle_ms {
        return Some("idle_timeout");
    }
    None
}

fn normalize_authority(raw: &str, default_http_port: bool) -> Option<String> {
    let mut authority = raw.trim().split('/').next()?.to_ascii_lowercase();
    if let Some((_, rest)) = authority.rsplit_once('@') {
        authority = rest.to_string();
    }
    if authority.is_empty() {
        return None;
    }
    if default_http_port {
        if let Some(stripped) = authority.strip_suffix(":80") {
            authority = stripped.to_string();
        }
    } else if let Some(stripped) = authority.strip_suffix(":443") {
        authority = stripped.to_string();
    }
    Some(authority)
}

fn url_authority(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_http = matches!(scheme.as_str(), "http" | "ws");
    let default_https = matches!(scheme.as_str(), "https" | "wss");
    if !default_http && !default_https {
        return None;
    }
    normalize_authority(rest, default_http)
}

fn validate_terminal_origin(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::forbidden("missing Origin header for terminal WebSocket"))?;
    let Some(origin_auth) = url_authority(origin) else {
        return Err(ApiError::forbidden("invalid Origin header"));
    };
    let host_auth = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| normalize_authority(h, false));
    let public_auth = url_authority(&state.config.server.public_url);
    if host_auth.as_deref() == Some(origin_auth.as_str())
        || public_auth.as_deref() == Some(origin_auth.as_str())
    {
        Ok(())
    } else {
        Err(ApiError::forbidden("Origin does not match Host"))
    }
}

pub async fn terminal_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateTerminalRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "terminal:use")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    if req.cols == 0 || req.rows == 0 || req.cols > 500 || req.rows > 500 {
        return Err(ApiError::bad_request("invalid terminal size"));
    }
    if let Some(cwd) = &req.cwd
        && (cwd.len() > 4096 || cwd.chars().any(|c| c.is_control()))
    {
        return Err(ApiError::bad_request("invalid cwd"));
    }
    if let Some(shell) = &req.shell
        && (shell.len() > 256 || shell.chars().any(|c| c.is_control()))
    {
        return Err(ApiError::bad_request("invalid shell"));
    }
    let max_sessions = state.config.terminal.max_sessions_per_user.max(1) as usize;
    {
        let terminals = state.terminals.lock().await;
        let active = terminals
            .values()
            .filter(|s| s.user_id == auth.user_id)
            .count();
        if active >= max_sessions {
            return Err(ApiError::conflict(
                "session_limit",
                format!("maximum {max_sessions} active terminal sessions per user"),
            ));
        }
    }
    let value = match state
        .agent
        .call(
            "terminal.open",
            json!({"cols": req.cols, "rows": req.rows, "shell": req.shell, "cwd": req.cwd}),
        )
        .await
    {
        Ok(v) => v,
        Err(err) => {
            let api_err = map_agent_error(err, &req.host_id);
            audit(
                &state,
                Some(&auth),
                "terminal.open",
                Some(&req.host_id),
                Some("terminal"),
                None,
                "failure",
                Some(&api_err.code),
                Some(
                    json!({"cols": req.cols, "rows": req.rows, "shell": req.shell, "cwd": req.cwd}),
                ),
                Some(&headers),
            )
            .await;
            return Err(api_err);
        }
    };
    let stream_id = value
        .get("stream_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("agent did not return stream_id"))?
        .to_string();
    let socket_path = value
        .get("socket_path")
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| ApiError::internal("agent did not return socket_path"))?;
    let session_id = new_id();
    let now = rspanel_core::ids::now_ms();
    state.terminals.lock().await.insert(
        session_id.clone(),
        TerminalSession {
            session_id: session_id.clone(),
            stream_id,
            user_id: auth.user_id.clone(),
            host_id: req.host_id.clone(),
            socket_path,
            created_at: now,
            last_activity: Arc::new(AtomicI64::new(now)),
        },
    );
    audit(
        &state,
        Some(&auth),
        "terminal.open",
        Some(&req.host_id),
        Some("terminal"),
        Some(&session_id),
        "success",
        None,
        Some(json!({"cols": req.cols, "rows": req.rows, "shell": req.shell, "cwd": req.cwd})),
        Some(&headers),
    )
    .await;
    let dto = TerminalSessionDto {
        session_id: session_id.clone(),
        host_id: req.host_id,
        ws_url: format!("/api/v1/ws/terminal/{session_id}"),
    };
    Ok((StatusCode::CREATED, Json(dto)).into_response())
}

pub async fn terminal_close(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "terminal:use")?;
    check_csrf(&auth, &headers)?;
    let session = {
        let terminals = state.terminals.lock().await;
        terminals
            .get(&id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("terminal session not found"))?
    };
    if session.user_id != auth.user_id
        && !auth
            .permissions
            .iter()
            .any(|p| p == "*" || p == "host:manage")
    {
        return Err(ApiError::forbidden("not your terminal session"));
    }
    state.terminals.lock().await.remove(&id);
    let _ = state
        .agent
        .call("terminal.close", json!({"stream_id": session.stream_id}))
        .await;
    audit(
        &state,
        Some(&auth),
        "terminal.close",
        Some(&session.host_id),
        Some("terminal"),
        Some(&id),
        "success",
        None,
        Some(json!({
            "duration_ms": rspanel_core::ids::now_ms() - session.created_at,
            "reason": "user_closed"
        })),
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn terminal_ws(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "terminal:use")?;
    validate_terminal_origin(&state, &headers)?;
    let session = state
        .terminals
        .lock()
        .await
        .get(&session_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("terminal session not found"))?;
    if session.user_id != auth.user_id {
        return Err(ApiError::forbidden("not your terminal session"));
    }
    let state_for_ws = state.clone();
    Ok(ws
        .on_upgrade(move |socket| async move {
            bridge_ws(state_for_ws, session, socket).await;
        })
        .into_response())
}

pub async fn run_terminal_reaper(state: Arc<AppState>) {
    let mut ticker = tokio::time::interval(Duration::from_secs(15));
    loop {
        ticker.tick().await;
        let idle_ms = (state.config.terminal.idle_timeout_minutes as i64).saturating_mul(60_000);
        let max_ms = (state.config.terminal.max_session_hours as i64).saturating_mul(3_600_000);
        let now = rspanel_core::ids::now_ms();
        let expired: Vec<(TerminalSession, &'static str)> = {
            let mut terminals = state.terminals.lock().await;
            let ids: Vec<(String, &'static str)> = terminals
                .iter()
                .filter_map(|(id, s)| {
                    terminal_timeout_reason(
                        s.created_at,
                        s.last_activity.load(Ordering::SeqCst),
                        now,
                        idle_ms,
                        max_ms,
                    )
                    .map(|reason| (id.clone(), reason))
                })
                .collect();
            ids.into_iter()
                .filter_map(|(id, reason)| terminals.remove(&id).map(|s| (s, reason)))
                .collect()
        };
        for (session, reason) in expired {
            let _ = state
                .agent
                .call("terminal.close", json!({"stream_id": session.stream_id}))
                .await;
            audit(
                &state,
                None,
                "terminal.close",
                Some(&session.host_id),
                Some("terminal"),
                Some(&session.session_id),
                "success",
                None,
                Some(json!({
                    "duration_ms": now - session.created_at,
                    "reason": reason,
                    "user_id": session.user_id
                })),
                None,
            )
            .await;
        }
    }
}

async fn write_frame<W: AsyncWriteExt + Unpin>(
    w: &mut W,
    kind: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    w.write_all(&[kind]).await?;
    w.write_all(&(payload.len() as u32).to_be_bytes()).await?;
    w.write_all(payload).await?;
    w.flush().await
}

async fn read_frame<R: AsyncReadExt + Unpin>(r: &mut R) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match r.read_exact(&mut head).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok(Some((head[0], payload)))
}

async fn bridge_ws(state: Arc<AppState>, session: TerminalSession, socket: WebSocket) {
    let idle_ms = (state.config.terminal.idle_timeout_minutes as i64).saturating_mul(60_000);
    let max_ms = (state.config.terminal.max_session_hours as i64).saturating_mul(3_600_000);
    let result = bridge_ws_inner(&session, socket, idle_ms, max_ms).await;
    if let Err(e) = result {
        tracing::warn!(session = %session.session_id, "terminal ws closed: {e}");
    }
    let removed = state.terminals.lock().await.remove(&session.session_id);
    if removed.is_some() {
        audit(
            &state,
            None,
            "terminal.close",
            Some(&session.host_id),
            Some("terminal"),
            Some(&session.session_id),
            "success",
            None,
            Some(json!({
                "duration_ms": rspanel_core::ids::now_ms() - session.created_at,
                "reason": "ws_closed",
                "user_id": session.user_id
            })),
            None,
        )
        .await;
    }
    let _ = state
        .agent
        .call("terminal.close", json!({"stream_id": session.stream_id}))
        .await;
}

async fn bridge_ws_inner(
    session: &TerminalSession,
    socket: WebSocket,
    idle_ms: i64,
    max_ms: i64,
) -> std::io::Result<()> {
    let uds = UnixStream::connect(&session.socket_path).await?;
    let (mut uds_rd, mut uds_wr) = tokio::io::split(uds);
    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let now = rspanel_core::ids::now_ms();
                if let Some(reason) = terminal_timeout_reason(
                    session.created_at,
                    session.last_activity.load(Ordering::SeqCst),
                    now,
                    idle_ms,
                    max_ms,
                ) {
                    let _ = ws_tx
                        .send(Message::Text(
                            json!({"type":"exit","reason":reason,"code":0}).to_string().into(),
                        ))
                        .await;
                    let _ = ws_tx.close().await;
                    break;
                }
            }
            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(Message::Binary(data))) => {
                        if data.len() > 64 * 1024 {
                            let _ = ws_tx
                                .send(Message::Text(
                                    json!({"type":"error","code":"frame_too_large","detail":"terminal input frame exceeds 64 KiB"})
                                        .to_string()
                                        .into(),
                                ))
                                .await;
                            let _ = ws_tx.close().await;
                            break;
                        }
                        session.last_activity.store(rspanel_core::ids::now_ms(), Ordering::SeqCst);
                        write_frame(&mut uds_wr, 1, &data).await?;
                    }
                    Some(Ok(Message::Text(text))) => {
                        if text.len() > 4096 {
                            continue;
                        }
                        if let Ok(v) = serde_json::from_str::<Value>(&text) {
                            match v.get("type").and_then(Value::as_str) {
                                Some("resize") => {
                                    let cols = v.get("cols").and_then(Value::as_u64).unwrap_or(80).clamp(2, 500);
                                    let rows = v.get("rows").and_then(Value::as_u64).unwrap_or(24).clamp(2, 500);
                                    let payload = serde_json::to_vec(&json!({"cols": cols, "rows": rows})).unwrap_or_default();
                                    write_frame(&mut uds_wr, 3, &payload).await?;
                                }
                                Some("close") => {
                                    let payload = json!({"reason":"client_closed"}).to_string();
                                    write_frame(&mut uds_wr, 4, payload.as_bytes()).await?;
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        let payload = json!({"reason":"client_disconnected"}).to_string();
                        let _ = write_frame(&mut uds_wr, 4, payload.as_bytes()).await;
                        break;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            frame = read_frame(&mut uds_rd) => {
                match frame? {
                    Some((2, data)) => {
                        session.last_activity.store(rspanel_core::ids::now_ms(), Ordering::SeqCst);
                        let _ = ws_tx.send(Message::Binary(data.into())).await;
                    }
                    Some((4, data)) => {
                        let reason = serde_json::from_slice::<Value>(&data)
                            .ok()
                            .and_then(|v| v.get("reason").and_then(Value::as_str).map(str::to_string))
                            .unwrap_or_else(|| "closed".into());
                        let _ = ws_tx
                            .send(Message::Text(
                                json!({"type":"exit","reason":reason,"code":0}).to_string().into(),
                            ))
                            .await;
                        let _ = ws_tx.close().await;
                        break;
                    }
                    None => {
                        let _ = ws_tx
                            .send(Message::Text(
                                json!({"type":"exit","reason":"process_exited","code":0}).to_string().into(),
                            ))
                            .await;
                        let _ = ws_tx.close().await;
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_byte_ranges_and_rejects_invalid() {
        assert_eq!(parse_byte_range("bytes=0-9", 100).unwrap(), (0, 9));
        assert_eq!(parse_byte_range("bytes=90-", 100).unwrap(), (90, 99));
        assert_eq!(parse_byte_range("bytes=-10", 100).unwrap(), (90, 99));
        assert_eq!(parse_byte_range("bytes=-500", 100).unwrap(), (0, 99));
        assert_eq!(parse_byte_range("bytes=150-", 200).unwrap(), (150, 199));
        assert!(parse_byte_range("bytes=100-", 100).is_err());
        assert!(parse_byte_range("bytes=10-5", 100).is_err());
        assert!(parse_byte_range("bytes=0-1,2-3", 100).is_err());
        assert!(parse_byte_range("items=0-1", 100).is_err());
        assert!(parse_byte_range("bytes=-0", 100).is_err());
    }

    #[test]
    fn terminal_timeouts_and_origin_authority() {
        assert_eq!(terminal_timeout_reason(0, 0, 5_000, 10_000, 60_000), None);
        assert_eq!(
            terminal_timeout_reason(0, 0, 10_000, 10_000, 60_000),
            Some("idle_timeout")
        );
        assert_eq!(
            terminal_timeout_reason(0, 9_000, 60_000, 10_000, 60_000),
            Some("max_duration")
        );
        assert_eq!(terminal_timeout_reason(0, 0, 999_999, 0, 0), None);
        assert_eq!(
            url_authority("http://127.0.0.1:7080").as_deref(),
            Some("127.0.0.1:7080")
        );
        assert_eq!(
            url_authority("https://panel.example.com:443").as_deref(),
            Some("panel.example.com")
        );
        assert_eq!(url_authority("file:///etc/passwd"), None);
        assert_eq!(
            normalize_authority("127.0.0.1:7080", false).as_deref(),
            Some("127.0.0.1:7080")
        );
    }
}
