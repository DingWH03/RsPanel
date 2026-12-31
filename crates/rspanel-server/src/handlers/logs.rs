use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use futures_util::stream;
use rspanel_core::ids::now_ms;
use rspanel_storage::AccessEventRow;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use crate::http_util::*;
use crate::state::AppState;

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct PanelLogQuery {
    pub source: Option<String>,
    pub lines: Option<u32>,
    pub q: Option<String>,
    pub level: Option<String>,
}

pub async fn panel_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Query(q): Query<PanelLogQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let source = q.source.unwrap_or_else(|| "server".into());
    match source.as_str() {
        "server" | "agent" | "ctl" => {}
        _ => return Err(ApiError::bad_request("source must be server, agent or ctl")),
    }
    let value = agent_call(
        &state,
        "logs.panel.query",
        json!({
            "source": source,
            "lines": q.lines.unwrap_or(200).clamp(1, 2000),
            "q": q.q,
            "level": q.level
        }),
    )
    .await?;
    Ok(Json(value))
}

pub async fn panel_archives(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Query(q): Query<PanelLogQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let source = q.source.unwrap_or_else(|| "server".into());
    let value = agent_call(&state, "logs.panel.archives", json!({ "source": source })).await?;
    Ok(Json(value))
}

pub async fn panel_archive_download(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((host_id, name)): Path<(String, String)>,
    Query(q): Query<PanelLogQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let source = q.source.unwrap_or_else(|| "server".into());
    if name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !name.ends_with(".log.gz")
    {
        return Err(ApiError::bad_request("invalid archive name"));
    }
    let value = agent_call(
        &state,
        "logs.panel.archive_download",
        json!({ "source": source, "name": name }),
    )
    .await?;
    let content = value
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    audit(
        &state,
        Some(&auth),
        "logs.archive_download",
        Some(&host_id),
        Some("log_archive"),
        Some(&name),
        "success",
        None,
        Some(json!({ "source": source, "size": content.len() })),
        Some(&headers),
    )
    .await;
    let mut resp = Response::new(axum::body::Body::from(content));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if let Ok(v) = header::HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize, Default)]
pub struct UnitLogQuery {
    pub lines: Option<u32>,
    pub q: Option<String>,
}

pub async fn unit_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((host_id, unit)): Path<(String, String)>,
    Query(q): Query<UnitLogQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(
        &state,
        "logs.unit.query",
        json!({ "unit": unit, "lines": q.lines.unwrap_or(200).clamp(1, 2000), "q": q.q }),
    )
    .await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize, Default)]
pub struct SiteLogQuery {
    pub kind: Option<String>,
    pub lines: Option<u32>,
    pub q: Option<String>,
}

pub async fn site_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<SiteLogQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    let site = state
        .store
        .list_sites(None)
        .await
        .map_err(db_err)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::not_found("site not found"))?;
    let kind = q.kind.unwrap_or_else(|| "access".into());
    if !matches!(kind.as_str(), "access" | "error") {
        return Err(ApiError::bad_request("kind must be access or error"));
    }
    let value = agent_call(
        &state,
        "logs.site.query",
        json!({ "site_name": site.name, "kind": kind, "lines": q.lines.unwrap_or(200).clamp(1, 2000), "q": q.q }),
    )
    .await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize, Default)]
pub struct ContainerLogQuery {
    pub tail: Option<u32>,
    pub timestamps: Option<bool>,
    pub q: Option<String>,
}

pub async fn container_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ContainerLogQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    let value = agent_call(
        &state,
        "logs.container.query",
        json!({
            "id": id,
            "tail": q.tail.unwrap_or(200).clamp(1, 2000),
            "timestamps": q.timestamps.unwrap_or(false),
            "q": q.q
        }),
    )
    .await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize, Default)]
pub struct AccessEventQuery {
    pub limit: Option<u32>,
    pub kind: Option<String>,
    pub username: Option<String>,
}

pub async fn access_events_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Query(q): Query<AccessEventQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500) as i64;
    let rows = state
        .store
        .list_access_events(
            limit,
            Some(&host_id),
            q.kind.as_deref().filter(|s| !s.is_empty()),
            q.username.as_deref().filter(|s| !s.is_empty()),
        )
        .await
        .map_err(db_err)?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|e| {
            json!({
                "id": e.id,
                "ts": e.ts,
                "host_id": e.host_id,
                "kind": e.kind,
                "username": e.username,
                "source_ip": e.source_ip,
                "source_port": e.source_port,
                "target": e.target,
                "result": e.result,
                "session_ref": e.session_ref,
                "request_id": e.request_id,
                "detail": e.detail
            })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct CleanupStats {
    pub audit_logs: u64,
    pub job_logs: u64,
    pub jobs: u64,
    pub access_events: u64,
    pub metric_rollups: u64,
}

pub async fn run_sql_retention(state: &AppState) -> Result<CleanupStats, ApiError> {
    let now = now_ms();
    let ret = &state.config.retention;
    let day = 86_400_000i64;
    let audit = state
        .store
        .prune_audit_before(now - ret.audit_days as i64 * day)
        .await
        .map_err(db_err)?;
    let job_logs = state
        .store
        .prune_job_logs_before(now - ret.job_log_days as i64 * day)
        .await
        .map_err(db_err)?;
    let jobs = state
        .store
        .prune_jobs_before(now - ret.job_days as i64 * day)
        .await
        .map_err(db_err)?;
    let access_events = state
        .store
        .prune_access_events_before(now - ret.access_event_days as i64 * day)
        .await
        .map_err(db_err)?;
    let metric_1m = state
        .store
        .prune_metric_rollups_before(60_000, now - ret.metric_1m_days as i64 * day)
        .await
        .map_err(db_err)?;
    let metric_5m = state
        .store
        .prune_metric_rollups_before(300_000, now - ret.metric_5m_days as i64 * day)
        .await
        .map_err(db_err)?;
    Ok(CleanupStats {
        audit_logs: audit,
        job_logs,
        jobs,
        access_events,
        metric_rollups: metric_1m + metric_5m,
    })
}

/// Periodic retention task: prunes SQL tables and the server's own log archives.
pub async fn run_retention_cleanup(state: &AppState) {
    match run_sql_retention(state).await {
        Ok(stats) => {
            if stats.audit_logs
                + stats.job_logs
                + stats.jobs
                + stats.access_events
                + stats.metric_rollups
                > 0
            {
                tracing::info!(
                    audit_logs = stats.audit_logs,
                    job_logs = stats.job_logs,
                    jobs = stats.jobs,
                    access_events = stats.access_events,
                    metric_rollups = stats.metric_rollups,
                    "retention cleanup completed"
                );
            }
        }
        Err(e) => tracing::warn!(error = %e.detail, "retention cleanup failed"),
    }
    if let Err(e) = state.store.prune_idempotency_keys().await {
        tracing::warn!("idempotency key prune failed: {e}");
    }
    let logging = &state.config.logging;
    let archive_dir = std::path::Path::new(&logging.dir).join("archive");
    if let Err(e) = rspanel_core::logging::prune_archives(
        &archive_dir,
        logging.retention_days,
        logging.archive_max_mb * 1024 * 1024,
    ) {
        tracing::warn!("panel log archive prune failed: {e}");
    }
}

#[derive(Debug, Deserialize)]
pub struct CleanupRequest {
    pub target: String,
    pub source: Option<String>,
    pub older_than_days: Option<u64>,
    pub confirm: Option<bool>,
}

pub async fn logs_cleanup(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Json(req): Json<CleanupRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    if req.confirm != Some(true) {
        return Err(ApiError::bad_request("confirm=true is required"));
    }
    let value = match req.target.as_str() {
        "panel_archive" => {
            let source = req.source.clone().unwrap_or_else(|| "server".into());
            match source.as_str() {
                "server" | "agent" | "ctl" => {}
                _ => return Err(ApiError::bad_request("source must be server, agent or ctl")),
            }
            agent_call(
                &state,
                "logs.panel.prune",
                json!({ "source": source, "older_than_days": req.older_than_days }),
            )
            .await?
        }
        "sql_retention" => {
            let stats = run_sql_retention(&state).await?;
            serde_json::to_value(stats).map_err(|e| ApiError::internal(e.to_string()))?
        }
        "site_logs" => {
            agent_call(
                &state,
                "logs.site.prune",
                json!({ "older_than_days": req.older_than_days.unwrap_or(14) }),
            )
            .await?
        }
        _ => {
            return Err(ApiError::bad_request(
                "target must be panel_archive, sql_retention or site_logs",
            ));
        }
    };
    audit(
        &state,
        Some(&auth),
        "logs.cleanup",
        Some(&host_id),
        Some("logs"),
        Some(&req.target),
        "success",
        None,
        Some(json!({ "target": req.target, "source": req.source, "older_than_days": req.older_than_days })),
        Some(&headers),
    )
    .await;
    Ok(Json(
        json!({ "ok": true, "target": req.target, "result": value }),
    ))
}

/// Record a panel login/logout/SSH connection event in the small SQL monitoring table.
pub async fn record_access_event(state: &AppState, row: AccessEventRow) {
    if let Err(e) = state.store.insert_access_event(&row).await {
        tracing::warn!("failed to record access event: {e}");
    }
    let event_type = match row.kind.as_str() {
        "panel_login" => Some("auth.login.success"),
        "panel_login_failed" => Some("auth.login.failure"),
        "ssh_login" => Some("ssh.login.success"),
        "ssh_login_failed" => Some("ssh.login.failure"),
        "ssh_logout" => Some("ssh.logout"),
        _ => None,
    };
    if let Some(event_type) = event_type {
        state.events.publish(rspanel_proto::EventEnvelope {
            topic: "security".into(),
            event_type: event_type.into(),
            ts: row.ts,
            payload: json!({
                "host_id": row.host_id,
                "kind": row.kind,
                "username": row.username,
                "source_ip": row.source_ip,
                "result": row.result,
                "reason": row.detail.as_ref().and_then(|d| d.get("reason")).and_then(Value::as_str),
                "ts": row.ts
            }),
        });
    }
}

/// Poll the Agent for SSH authentication events and persist batches into SQL.
pub async fn run_ssh_event_collector(state: Arc<AppState>) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
    loop {
        interval.tick().await;
        let cursor = match state.store.get_state("ssh_events_cursor_ms").await {
            Ok(Some(v)) => v.parse::<i64>().unwrap_or(0),
            _ => 0,
        };
        let now = now_ms();
        let since = if cursor > 0 {
            cursor - 2000
        } else {
            now - 60_000
        };
        let value = match state
            .agent
            .call("security.ssh.events", json!({ "since_ms": since }))
            .await
        {
            Ok(v) => v,
            Err(_) => continue,
        };
        let mut rows = Vec::new();
        if let Some(items) = value.get("items").and_then(Value::as_array) {
            for item in items {
                let ts = item.get("ts_ms").and_then(Value::as_i64).unwrap_or(0);
                if ts <= 0 {
                    continue;
                }
                let kind = item
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("ssh_login");
                let username = item.get("username").and_then(Value::as_str);
                let source_ip = item.get("source_ip").and_then(Value::as_str);
                let source_port = item.get("source_port").and_then(Value::as_i64);
                let result = item
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or("success");
                let method = item.get("method").and_then(Value::as_str);
                let fingerprint = format!(
                    "ssh|{ts}|{kind}|{}|{}|{}|{}",
                    username.unwrap_or(""),
                    source_ip.unwrap_or(""),
                    source_port.unwrap_or(0),
                    method.unwrap_or("")
                );
                rows.push(AccessEventRow {
                    id: sha256_hex(&fingerprint),
                    ts,
                    host_id: "local".into(),
                    kind: kind.into(),
                    username: username.map(str::to_string),
                    source_ip: source_ip.map(str::to_string),
                    source_port,
                    target: Some("ssh".into()),
                    result: result.into(),
                    session_ref: None,
                    request_id: None,
                    detail: Some(json!({ "method": method })),
                });
            }
        }
        if !rows.is_empty() {
            match state.store.insert_access_events(&rows).await {
                Ok(n) if n > 0 => tracing::info!(inserted = n, "recorded SSH access events"),
                Ok(_) => {}
                Err(e) => tracing::warn!("failed to store SSH access events: {e}"),
            }
        }
        let new_cursor = (now - 2000).max(cursor);
        let _ = state
            .store
            .set_state("ssh_events_cursor_ms", &new_cursor.to_string())
            .await;
    }
}

/// Keep StatusCode imported for future streaming responses.
#[allow(dead_code)]
fn _status() -> StatusCode {
    StatusCode::OK
}

pub async fn ssh_sessions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "security.ssh.sessions", json!({})).await?;
    Ok(Json(value))
}

#[derive(Debug, Deserialize, Default)]
pub struct AccessStatsQuery {
    pub days: Option<u32>,
}

pub async fn access_events_stats(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Query(q): Query<AccessStatsQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let days = q.days.unwrap_or(7).clamp(1, 30);
    let to = now_ms();
    let from = to - days as i64 * 86_400_000;
    let rows = state
        .store
        .list_access_events_range(&host_id, from, 20_000)
        .await
        .map_err(db_err)?;
    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    let mut daily: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for i in (0..days).rev() {
        let ts = to - i as i64 * 86_400_000;
        daily.insert(day_key(ts), (0, 0));
    }
    let mut failures = 0u64;
    for row in &rows {
        *by_kind.entry(row.kind.clone()).or_default() += 1;
        let entry = daily.entry(day_key(row.ts)).or_default();
        entry.0 += 1;
        if row.result == "failure" {
            failures += 1;
            entry.1 += 1;
        }
    }
    let mut by_kind_vec: Vec<Value> = by_kind
        .into_iter()
        .map(|(kind, count)| json!({"kind": kind, "count": count}))
        .collect();
    by_kind_vec.sort_by(|a, b| {
        b["count"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["count"].as_u64().unwrap_or(0))
    });
    let daily_vec: Vec<Value> = daily
        .into_iter()
        .map(|(day, (total, fail))| json!({"day": day, "total": total, "failures": fail}))
        .collect();
    Ok(Json(json!({
        "host_id": host_id,
        "days": days,
        "from": from,
        "to": to,
        "total": rows.len(),
        "failures": failures,
        "truncated": rows.len() >= 20_000,
        "by_kind": by_kind_vec,
        "daily": daily_vec
    })))
}

fn day_key(ts_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ts_ms)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown".into())
}

#[derive(Debug, Deserialize, Default, Clone)]
pub struct LogStreamQuery {
    pub target: Option<String>,
    pub source: Option<String>,
    pub level: Option<String>,
    pub q: Option<String>,
    pub lines: Option<u32>,
    pub unit: Option<String>,
    pub site_id: Option<String>,
    pub kind: Option<String>,
    pub id: Option<String>,
    pub timestamps: Option<bool>,
}

struct LogStreamState {
    state: Arc<AppState>,
    host_id: String,
    query: LogStreamQuery,
    site_name: Option<String>,
    cursor: Option<String>,
    last: Vec<String>,
    interval: tokio::time::Interval,
}

fn extract_lines(value: &Value) -> Vec<String> {
    value
        .get("lines")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn diff_tail(old: &[String], new: &[String]) -> Vec<String> {
    if old.is_empty() {
        return new.to_vec();
    }
    if new.len() >= old.len() && new[..old.len()] == *old {
        return new[old.len()..].to_vec();
    }
    let max_k = old.len().min(new.len());
    for k in (1..=max_k).rev() {
        if old[old.len() - k..] == new[..k] {
            return new[k..].to_vec();
        }
    }
    new.to_vec()
}

fn panel_line_matches(line: &str, q: &Option<String>, level: &Option<String>) -> bool {
    let lower = line.to_ascii_lowercase();
    if let Some(needle) = q
        && !needle.is_empty()
        && !lower.contains(&needle.to_ascii_lowercase())
    {
        return false;
    }
    if let Some(lvl) = level
        && !lvl.is_empty()
        && !lower.contains(&format!("\"level\":\"{}\"", lvl.to_ascii_lowercase()))
    {
        return false;
    }
    true
}

async fn poll_log_stream(st: &mut LogStreamState) -> Result<Vec<String>, ApiError> {
    let target = st.query.target.as_deref().unwrap_or("panel");
    match target {
        "panel" => {
            let source = st.query.source.clone().unwrap_or_else(|| "server".into());
            let lines = st.query.lines.unwrap_or(200).clamp(1, 2000);
            let value = agent_call(
                &st.state,
                "logs.panel.follow",
                json!({"source": source, "cursor": st.cursor, "lines": lines}),
            )
            .await?;
            st.cursor = value
                .get("cursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            let raw = extract_lines(&value);
            Ok(raw
                .into_iter()
                .filter(|l| panel_line_matches(l, &st.query.q, &st.query.level))
                .collect())
        }
        "services" => {
            let unit = st
                .query
                .unit
                .clone()
                .filter(|u| !u.is_empty())
                .ok_or_else(|| ApiError::bad_request("unit is required"))?;
            let lines = st.query.lines.unwrap_or(200).clamp(50, 1000);
            let value = agent_call(
                &st.state,
                "logs.unit.query",
                json!({"unit": unit, "lines": lines, "q": st.query.q}),
            )
            .await?;
            let new_lines = extract_lines(&value);
            let delta = diff_tail(&st.last, &new_lines);
            st.last = new_lines;
            Ok(delta)
        }
        "sites" => {
            let site_name = st
                .site_name
                .clone()
                .ok_or_else(|| ApiError::not_found("site not found"))?;
            let lines = st.query.lines.unwrap_or(200).clamp(50, 1000);
            let kind = st.query.kind.clone().unwrap_or_else(|| "access".into());
            let value = agent_call(
                &st.state,
                "logs.site.query",
                json!({"site_name": site_name, "kind": kind, "lines": lines, "q": st.query.q}),
            )
            .await?;
            let new_lines = extract_lines(&value);
            let delta = diff_tail(&st.last, &new_lines);
            st.last = new_lines;
            Ok(delta)
        }
        "containers" => {
            let id = st
                .query
                .id
                .clone()
                .filter(|i| !i.is_empty())
                .ok_or_else(|| ApiError::bad_request("id is required"))?;
            let tail = st.query.lines.unwrap_or(200).clamp(50, 1000);
            let value = agent_call(
                &st.state,
                "logs.container.query",
                json!({
                    "id": id,
                    "tail": tail,
                    "q": st.query.q,
                    "timestamps": st.query.timestamps.unwrap_or(false)
                }),
            )
            .await?;
            let new_lines = extract_lines(&value);
            let delta = diff_tail(&st.last, &new_lines);
            st.last = new_lines;
            Ok(delta)
        }
        other => Err(ApiError::bad_request(format!(
            "unsupported log stream target: {other}"
        ))),
    }
}

pub async fn logs_stream(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Query(q): Query<LogStreamQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "logs:read")?;
    ensure_local(&host_id)?;
    let target = q.target.clone().unwrap_or_else(|| "panel".into());
    let mut site_name = None;
    match target.as_str() {
        "panel" => {
            let source = q.source.as_deref().unwrap_or("server");
            if !matches!(source, "server" | "agent" | "ctl") {
                return Err(ApiError::bad_request("source must be server, agent or ctl"));
            }
        }
        "services" => {
            if q.unit.as_deref().unwrap_or("").is_empty() {
                return Err(ApiError::bad_request("unit is required"));
            }
        }
        "sites" => {
            let site_id = q
                .site_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::bad_request("site_id is required"))?;
            let site = state
                .store
                .list_sites(None)
                .await
                .map_err(db_err)?
                .into_iter()
                .find(|s| s.id == site_id)
                .ok_or_else(|| ApiError::not_found("site not found"))?;
            let kind = q.kind.as_deref().unwrap_or("access");
            if !matches!(kind, "access" | "error") {
                return Err(ApiError::bad_request("kind must be access or error"));
            }
            site_name = Some(site.name);
        }
        "containers" => {
            if q.id.as_deref().unwrap_or("").is_empty() {
                return Err(ApiError::bad_request("id is required"));
            }
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "unsupported log stream target: {other}"
            )));
        }
    }
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let st = LogStreamState {
        state: state.clone(),
        host_id: host_id.clone(),
        query: q,
        site_name,
        cursor: None,
        last: Vec::new(),
        interval,
    };
    let stream = stream::unfold(st, |mut st| async move {
        st.interval.tick().await;
        let event = match poll_log_stream(&mut st).await {
            Ok(lines) if lines.is_empty() => SseEvent::default().comment("keepalive"),
            Ok(lines) => {
                let target = st.query.target.clone().unwrap_or_else(|| "panel".into());
                let payload = json!({
                    "host_id": st.host_id,
                    "target": target,
                    "lines": lines
                });
                SseEvent::default()
                    .json_data(&payload)
                    .unwrap_or_else(|_| SseEvent::default().comment("encode-error"))
            }
            Err(e) => {
                let payload = json!({
                    "host_id": st.host_id,
                    "lines": [],
                    "error": {"code": e.code, "detail": e.detail}
                });
                SseEvent::default()
                    .json_data(&payload)
                    .unwrap_or_else(|_| SseEvent::default().comment("stream-error"))
            }
        };
        Some((Ok::<_, Infallible>(event), st))
    });
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response())
}
