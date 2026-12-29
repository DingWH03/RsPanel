use axum::Json;
use axum::body::Bytes;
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

pub async fn files_download(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<ReadQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:read")?;
    let host_id = q.host_id.unwrap_or_else(|| "local".into());
    ensure_local(&host_id)?;
    let value = agent_call(
        &state,
        "files.read",
        json!({ "path": q.path, "offset": 0, "length": 8 * 1024 * 1024 }),
    )
    .await?;
    let res: FileReadResponse =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&res.content_base64)
        .map_err(|_| ApiError::internal("bad file content encoding"))?;
    let filename = std::path::Path::new(&res.path)
        .file_name()
        .map(|n| n.to_string_lossy().replace(['"', '\r', '\n'], "_"))
        .unwrap_or_else(|| "download.bin".into());
    audit(
        &state,
        Some(&auth),
        "files.download",
        Some(&host_id),
        Some("file"),
        Some(&res.path),
        "success",
        None,
        Some(json!({"size": res.size})),
        Some(&headers),
    )
    .await;
    let mut resp = Response::new(axum::body::Body::from(bytes));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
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
    body: Bytes,
) -> Result<Json<FileStat>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "files:write")?;
    check_csrf(&auth, &headers)?;
    let host_id = q.host_id.unwrap_or_else(|| "local".into());
    ensure_local(&host_id)?;
    if body.len() > 16 * 1024 * 1024 {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "upload exceeds 16 MiB baseline limit",
        ));
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&body);
    let value = agent_call(
        &state,
        "files.write",
        json!({"path": q.path, "content_base64": b64, "expected_etag": q.expected_etag}),
    )
    .await?;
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
        Some(json!({"size": stat.size})),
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
    let value = agent_call(
        &state,
        "terminal.open",
        json!({"cols": req.cols, "rows": req.rows, "shell": req.shell, "cwd": req.cwd}),
    )
    .await?;
    let _stream_id = value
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
    state.terminals.lock().await.insert(
        session_id.clone(),
        TerminalSession {
            session_id: session_id.clone(),
            user_id: auth.user_id.clone(),
            host_id: req.host_id.clone(),
            socket_path,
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
        None,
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
    let session = state
        .terminals
        .lock()
        .await
        .remove(&id)
        .ok_or_else(|| ApiError::not_found("terminal session not found"))?;
    if session.user_id != auth.user_id && !auth.permissions.iter().any(|p| p == "*") {
        return Err(ApiError::forbidden("not your terminal session"));
    }
    let _ = agent_call(
        &state,
        "terminal.close",
        json!({"stream_id": session.session_id}),
    )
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
        None,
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
    let socket_path = session.socket_path.clone();
    Ok(ws
        .on_upgrade(move |socket| async move {
            if let Err(e) = bridge_ws(socket, socket_path).await {
                tracing::warn!("terminal ws closed: {e}");
            }
        })
        .into_response())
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

async fn bridge_ws(socket: WebSocket, socket_path: std::path::PathBuf) -> std::io::Result<()> {
    let uds = UnixStream::connect(&socket_path).await?;
    let (mut uds_rd, mut uds_wr) = tokio::io::split(uds);
    let (mut ws_tx, mut ws_rx) = socket.split();
    loop {
        tokio::select! {
            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(Message::Binary(data))) => { write_frame(&mut uds_wr, 1, &data).await?; }
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&text) {
                            match v.get("type").and_then(Value::as_str) {
                                Some("resize") => {
                                    let cols = v.get("cols").and_then(Value::as_u64).unwrap_or(80);
                                    let rows = v.get("rows").and_then(Value::as_u64).unwrap_or(24);
                                    let payload = serde_json::to_vec(&json!({"cols": cols, "rows": rows})).unwrap_or_default();
                                    write_frame(&mut uds_wr, 3, &payload).await?;
                                }
                                Some("close") => { write_frame(&mut uds_wr, 4, b"").await?; break; }
                                _ => {}
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => { let _ = write_frame(&mut uds_wr, 4, b"").await; break; }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            frame = read_frame(&mut uds_rd) => {
                match frame? {
                    Some((2, data)) => { let _ = ws_tx.send(Message::Binary(data.into())).await; }
                    Some((4, _)) | None => {
                        let _ = ws_tx.send(Message::Text(json!({"type":"exit","code":0}).to_string().into())).await;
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
