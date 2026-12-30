use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::*;
use rspanel_storage::JobRow;
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;

use crate::http_util::*;
use crate::state::{AppState, PublishedEvent};

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

pub async fn hosts_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "hosts:read")?;
    if let Ok(health) = state.agent.health().await {
        let _ = state
            .store
            .update_host_status(
                "local",
                "online",
                Some(&health.os),
                Some(&health.agent_version),
                now_ms(),
            )
            .await;
    } else {
        let _ = state
            .store
            .update_host_status("local", "offline", None, None, now_ms())
            .await;
    }
    let hosts = state.store.list_hosts().await.map_err(db_err)?;
    let items: Vec<HostSummary> = hosts
        .into_iter()
        .map(|h| HostSummary {
            id: h.id,
            name: h.name,
            status: h.status,
            transport: h.transport,
            agent_version: h.agent_version,
            os_info: h.os_info,
            last_seen_at: h.last_seen_at,
            host_group_id: h.host_group_id,
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn host_overview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<HostOverview>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "host.metrics.snapshot", json!({})).await?;
    let overview: HostOverview =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    let _ = state
        .store
        .update_host_status(
            "local",
            "online",
            Some(&json!({"hostname": overview.hostname, "os": overview.os, "arch": overview.arch})),
            None,
            now_ms(),
        )
        .await;
    Ok(Json(overview))
}

pub async fn host_health(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    match state.agent.health().await {
        Ok(h) => Ok(Json(json!({
            "host_id": h.host_id, "status": "online", "agent_version": h.agent_version,
            "protocol_version": h.protocol_version, "boot_id": h.boot_id, "capabilities": h.capabilities,
            "last_seen_at": now_ms()
        }))),
        Err(_) => Ok(Json(
            json!({ "host_id": "local", "status": "offline", "message": "agent is not reachable" }),
        )),
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct MetricsQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub step: Option<u32>,
    pub metric: Option<String>,
}

fn metric_unit(metric: &str) -> &'static str {
    match metric {
        "cpu.usage_pct" => "%",
        "mem.used_bytes" | "disk.used_bytes" | "mem.total_bytes" | "mem.available_bytes" => "bytes",
        _ => "",
    }
}

pub async fn host_metrics(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Query(q): Query<MetricsQuery>,
) -> Result<Json<Vec<MetricSeries>>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let now = now_ms();
    let to = q.to.unwrap_or(now);
    let from = q.from.unwrap_or(to - 3_600_000);
    let range = (to - from).max(0);
    let bucket_ms = match q.step {
        Some(step) => {
            if step as i64 * 1000 >= 300_000 {
                300_000
            } else {
                60_000
            }
        }
        None => {
            if range > 24 * 3_600_000 {
                300_000
            } else {
                60_000
            }
        }
    };
    let metrics: Vec<String> = match &q.metric {
        Some(m) => vec![m.clone()],
        None => vec![
            "cpu.usage_pct".into(),
            "mem.used_bytes".into(),
            "load.1m".into(),
        ],
    };
    let mut series = Vec::new();
    for metric in &metrics {
        if metric == "disk.used_bytes" {
            let rows = state
                .store
                .query_metric_rollups(&host_id, metric, bucket_ms, from, to, 5000)
                .await
                .map_err(db_err)?;
            let mut by_dim: std::collections::BTreeMap<String, Vec<MetricPoint>> =
                std::collections::BTreeMap::new();
            for row in rows {
                by_dim.entry(row.dimension).or_default().push(MetricPoint {
                    ts: row.ts,
                    value: row.avg,
                });
            }
            for (dim, points) in by_dim {
                series.push(MetricSeries {
                    metric: format!("{metric}:{dim}"),
                    unit: metric_unit(metric).into(),
                    points,
                });
            }
            continue;
        }
        let rows = state
            .store
            .query_metric_rollups(&host_id, metric, bucket_ms, from, to, 5000)
            .await
            .map_err(db_err)?;
        if !rows.is_empty() {
            series.push(MetricSeries {
                metric: metric.clone(),
                unit: metric_unit(metric).into(),
                points: rows
                    .into_iter()
                    .map(|r| MetricPoint {
                        ts: r.ts,
                        value: r.avg,
                    })
                    .collect(),
            });
        }
    }
    if !series.is_empty() {
        return Ok(Json(series));
    }
    // Fallback to short-lived in-agent history when no rollups are stored yet.
    let value = agent_call(&state, "host.metrics.range", json!({})).await?;
    let snaps: Vec<HostOverview> = value
        .get("snapshots")
        .cloned()
        .map(|v| serde_json::from_value(v).unwrap_or_default())
        .unwrap_or_default();
    let mut cpu = Vec::new();
    let mut mem = Vec::new();
    let mut load = Vec::new();
    for s in snaps {
        cpu.push(MetricPoint {
            ts: s.timestamp_ms,
            value: s.cpu_usage_pct,
        });
        mem.push(MetricPoint {
            ts: s.timestamp_ms,
            value: s.mem_used_bytes as f64,
        });
        load.push(MetricPoint {
            ts: s.timestamp_ms,
            value: s.load.one,
        });
    }
    Ok(Json(vec![
        MetricSeries {
            metric: "cpu.usage_pct".into(),
            unit: "%".into(),
            points: cpu,
        },
        MetricSeries {
            metric: "mem.used_bytes".into(),
            unit: "bytes".into(),
            points: mem,
        },
        MetricSeries {
            metric: "load.1m".into(),
            unit: "".into(),
            points: load,
        },
    ]))
}

/// Periodically persist host metrics into 1m/5m rollups and broadcast realtime SSE events.
pub async fn run_metrics_collector(state: Arc<AppState>) {
    let mut interval = tokio::time::interval(Duration::from_secs(5));
    loop {
        interval.tick().await;
        let Ok(value) = state.agent.call("host.metrics.snapshot", json!({})).await else {
            continue;
        };
        let Ok(overview) = serde_json::from_value::<HostOverview>(value.clone()) else {
            continue;
        };
        let ts = now_ms();
        let metrics: Vec<(&str, String, f64)> = vec![
            ("cpu.usage_pct", String::new(), overview.cpu_usage_pct),
            (
                "mem.used_bytes",
                String::new(),
                overview.mem_used_bytes as f64,
            ),
            ("load.1m", String::new(), overview.load.one),
        ];
        for (metric, dim, val) in metrics {
            for bucket in [60_000i64, 300_000i64] {
                let bucket_ts = ts - ts.rem_euclid(bucket);
                let _ = state
                    .store
                    .record_metric_rollup(&overview.host_id, metric, &dim, bucket, bucket_ts, val)
                    .await;
            }
        }
        for disk in &overview.disks {
            for bucket in [60_000i64, 300_000i64] {
                let bucket_ts = ts - ts.rem_euclid(bucket);
                let _ = state
                    .store
                    .record_metric_rollup(
                        &overview.host_id,
                        "disk.used_bytes",
                        &disk.mount,
                        bucket,
                        bucket_ts,
                        disk.used_bytes as f64,
                    )
                    .await;
            }
        }
        let _ = state
            .store
            .update_host_status(
                &overview.host_id,
                "online",
                Some(&json!({
                    "hostname": overview.hostname,
                    "os": overview.os,
                    "arch": overview.arch
                })),
                None,
                ts,
            )
            .await;
        state.events.publish(EventEnvelope {
            topic: "host".into(),
            event_type: "host.metrics".into(),
            ts,
            payload: value,
        });
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct ProcessQuery {
    pub sort: Option<String>,
    pub limit: Option<u32>,
    pub q: Option<String>,
}

pub async fn host_processes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
    Query(q): Query<ProcessQuery>,
) -> Result<Json<ProcessListResponse>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let mut params =
        json!({ "sort": q.sort.unwrap_or_else(|| "cpu".into()), "limit": q.limit.unwrap_or(100) });
    if let Some(query) = &q.q {
        params["q"] = json!(query);
    }
    let value = agent_call(&state, "host.process.list", params).await?;
    let mut res: ProcessListResponse =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    if let Some(query) = q.q {
        let needle = query.to_lowercase();
        res.items
            .retain(|p| p.name.to_lowercase().contains(&needle));
        res.total = res.items.len();
    }
    Ok(Json(res))
}

#[derive(Debug, Deserialize)]
pub struct KillRequest {
    pub signal: Option<String>,
    pub confirm: Option<bool>,
}

pub async fn host_process_kill(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((host_id, pid)): Path<(String, i32)>,
    Json(req): Json<KillRequest>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    if req.confirm != Some(true) {
        return Err(ApiError::bad_request(
            "confirm=true is required to kill a process",
        ));
    }
    let signal = req.signal.unwrap_or_else(|| "TERM".into());
    if !matches!(signal.as_str(), "TERM" | "KILL") {
        return Err(ApiError::bad_request("signal must be TERM or KILL"));
    }
    let value = agent_call(
        &state,
        "host.process.kill",
        json!({"pid": pid, "signal": signal}),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "host.process.kill",
        Some(&host_id),
        Some("process"),
        Some(&pid.to_string()),
        "success",
        None,
        Some(json!({"pid": pid, "signal": signal})),
        Some(&headers),
    )
    .await;
    Ok(Json(value))
}

pub async fn host_services(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "host.service.list", json!({})).await?;
    let list: ServiceListResponse =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({ "items": list.items })))
}

#[derive(Debug, Deserialize)]
pub struct ServiceActionRequest {
    pub action: String,
}

pub async fn host_service_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((host_id, unit)): Path<(String, String)>,
    Json(req): Json<ServiceActionRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&host_id)?;
    if !matches!(
        req.action.as_str(),
        "start" | "stop" | "restart" | "reload" | "enable" | "disable"
    ) {
        return Err(ApiError::bad_request("unsupported service action"));
    }
    let job_id = new_id();
    let op_id = new_id();
    let fencing = uuid::Uuid::now_v7().to_string();
    let now = now_ms();
    let params = json!({"unit": unit, "action": req.action});
    let row = JobRow {
        id: job_id.clone(),
        host_id: host_id.clone(),
        kind: "host.service.action".into(),
        target_type: Some("service".into()),
        target_id: Some(unit.clone()),
        status: "queued".into(),
        progress: Some(0),
        message: Some(format!("{} {}", req.action, unit)),
        result_json: None,
        error_json: None,
        created_by: Some(auth.user_id.clone()),
        created_at: now,
        started_at: None,
        finished_at: None,
        params,
        operation_id: Some(op_id),
        fencing_token: Some(fencing),
        attempt: 1,
        cancel_requested_at: None,
        lease_expires_at: None,
    };
    state.store.create_job(&row).await.map_err(db_err)?;
    state.events.publish(EventEnvelope {
        topic: "job".into(),
        event_type: "job.created".into(),
        ts: now,
        payload: json!({"job_id": job_id, "host_id": host_id, "kind": "host.service.action", "status": "queued", "actor": auth.username}),
    });
    audit(
        &state,
        Some(&auth),
        "host.service.action",
        Some(&host_id),
        Some("service"),
        Some(&unit),
        "success",
        None,
        Some(json!({"action": req.action, "job_id": job_id})),
        Some(&headers),
    )
    .await;
    let dto = job_row_to_dto(&row);
    let mut resp = (StatusCode::ACCEPTED, Json(dto)).into_response();
    if let Ok(v) = header::HeaderValue::from_str(&format!("/api/v1/jobs/{job_id}")) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize, Default)]
pub struct LogsQuery {
    pub lines: Option<u32>,
}

pub async fn host_service_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((host_id, unit)): Path<(String, String)>,
    Query(q): Query<LogsQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "host:read")?;
    ensure_local(&host_id)?;
    let lines = q.lines.unwrap_or(200).clamp(1, 2000);
    let value = agent_call(
        &state,
        "host.service.logs",
        json!({"unit": unit, "lines": lines}),
    )
    .await?;
    Ok(Json(value))
}

pub async fn security_overview(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(host_id): Path<String>,
) -> Result<Json<SecurityOverview>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "security:read")?;
    ensure_local(&host_id)?;
    let value = agent_call(&state, "security.overview", json!({})).await?;
    let overview: SecurityOverview =
        serde_json::from_value(value).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(overview))
}

pub fn job_row_to_dto(j: &JobRow) -> JobDto {
    JobDto {
        id: j.id.clone(),
        host_id: j.host_id.clone(),
        kind: j.kind.clone(),
        target_type: j.target_type.clone(),
        target_id: j.target_id.clone(),
        status: j.status.clone(),
        progress: j.progress,
        message: j.message.clone(),
        error: j.error_json.clone(),
        result: j.result_json.clone(),
        created_by: j.created_by.clone(),
        created_at: j.created_at,
        started_at: j.started_at,
        finished_at: j.finished_at,
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct JobQuery {
    pub limit: Option<u32>,
    pub host_id: Option<String>,
}

pub async fn jobs_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<JobQuery>,
) -> Result<Json<Value>, ApiError> {
    let _auth = authenticate(&state, &headers).await?;
    let jobs = state
        .store
        .list_jobs(q.limit.unwrap_or(50).min(200) as i64, q.host_id.as_deref())
        .await
        .map_err(db_err)?;
    let items: Vec<JobDto> = jobs.iter().map(job_row_to_dto).collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn job_get(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<JobDto>, ApiError> {
    let _auth = authenticate(&state, &headers).await?;
    let job = state
        .store
        .get_job(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("job not found"))?;
    Ok(Json(job_row_to_dto(&job)))
}

#[derive(Debug, Deserialize, Default)]
pub struct JobLogsQuery {
    pub after_seq: Option<i64>,
    pub limit: Option<u32>,
}

pub async fn job_logs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<JobLogsQuery>,
) -> Result<Json<Value>, ApiError> {
    let _auth = authenticate(&state, &headers).await?;
    let logs = state
        .store
        .list_job_logs(
            &id,
            q.after_seq.unwrap_or(0),
            q.limit.unwrap_or(200).min(1000) as i64,
        )
        .await
        .map_err(db_err)?;
    let items: Vec<JobLogLine> = logs
        .into_iter()
        .map(|l| JobLogLine {
            seq: l.seq,
            ts: l.ts,
            stream: l.stream,
            line: l.line,
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn job_cancel(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    check_csrf(&auth, &headers)?;
    let job = state
        .store
        .get_job(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("job not found"))?;
    let owner = job.created_by.as_deref() == Some(auth.user_id.as_str());
    let privileged = auth
        .permissions
        .iter()
        .any(|p| p == "*" || p == "host:manage");
    if !owner && !privileged {
        return Err(ApiError::forbidden("not allowed to cancel this job"));
    }
    if matches!(job.status.as_str(), "succeeded" | "failed" | "cancelled") {
        return Err(ApiError::conflict(
            "already_finished",
            format!("job is already {}", job.status),
        ));
    }
    let updated = state
        .store
        .request_job_cancel(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("job not found"))?;
    if updated.status == "cancelled" {
        state.events.publish(EventEnvelope {
            topic: "job".into(),
            event_type: "job.finished".into(),
            ts: now_ms(),
            payload: json!({"job_id": id, "host_id": updated.host_id, "kind": updated.kind, "status": "cancelled", "message": "cancelled before start"}),
        });
    } else {
        state.events.publish(EventEnvelope {
            topic: "job".into(),
            event_type: "job.cancelling".into(),
            ts: now_ms(),
            payload: json!({"job_id": id, "host_id": updated.host_id, "kind": updated.kind, "status": updated.status}),
        });
    }
    audit(
        &state,
        Some(&auth),
        "job.cancel",
        Some(&updated.host_id),
        Some("job"),
        Some(&id),
        "success",
        None,
        Some(json!({"status": updated.status})),
        Some(&headers),
    )
    .await;
    let mut resp = (StatusCode::ACCEPTED, Json(job_row_to_dto(&updated))).into_response();
    if let Ok(v) = header::HeaderValue::from_str(&format!("/api/v1/jobs/{id}")) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    Ok(resp)
}

#[derive(Debug, Deserialize, Default)]
pub struct EventsQuery {
    pub topics: Option<String>,
    pub host_id: Option<String>,
}

fn topic_allowed(topic: &str, auth: &AuthUser) -> bool {
    let has = |p: &str| auth.permissions.iter().any(|x| x == "*" || x == p);
    match topic {
        "job" | "system" => true,
        "host" => has("host:read"),
        "resources" => {
            has("host:read")
                || has("sites:read")
                || has("containers:read")
                || has("databases:read")
                || has("apps:read")
                || has("security:read")
        }
        "alerts" => has("alerts:read"),
        "security" => has("logs:read") || has("alerts:read"),
        "plugins" => has("plugins:read"),
        "backups" => has("backups:read") || has("settings:read"),
        _ => false,
    }
}

fn event_matches(ev: &PublishedEvent, topics: &[String], host_id: Option<&str>) -> bool {
    if !topics.iter().any(|t| t == &ev.envelope.topic) {
        return false;
    }
    if let Some(host) = host_id
        && let Some(event_host) = ev.envelope.payload.get("host_id").and_then(Value::as_str)
        && event_host != host
    {
        return false;
    }
    true
}

fn event_to_sse(
    ev: &PublishedEvent,
    last_seen: &AtomicU64,
) -> Option<Result<SseEvent, Infallible>> {
    let current = last_seen.load(Ordering::SeqCst);
    if ev.id <= current {
        return None;
    }
    last_seen.store(ev.id, Ordering::SeqCst);
    SseEvent::default()
        .event("message")
        .id(ev.id.to_string())
        .json_data(&ev.envelope)
        .ok()
        .map(Ok)
}

pub async fn events_sse(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<EventsQuery>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    let all_topics = [
        "job",
        "host",
        "alerts",
        "resources",
        "plugins",
        "system",
        "backups",
        "security",
    ];
    let requested: Vec<String> = match &q.topics {
        Some(raw) => raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        None => all_topics.iter().map(|s| s.to_string()).collect(),
    };
    let allowed: Vec<String> = requested
        .into_iter()
        .filter(|t| topic_allowed(t, &auth))
        .collect();
    if allowed.is_empty() {
        return Err(ApiError::forbidden("no permitted event topics"));
    }
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let host_filter = q.host_id.filter(|s| !s.is_empty());
    let rx = state.events.subscribe();
    let last_seen = Arc::new(AtomicU64::new(last_event_id));
    let history = state.events.replay_since(last_event_id);
    let mut prelude: Vec<Result<SseEvent, Infallible>> = Vec::new();
    for ev in history {
        if event_matches(&ev, &allowed, host_filter.as_deref())
            && let Some(sse) = event_to_sse(&ev, &last_seen)
        {
            prelude.push(sse);
        }
    }
    let allowed_live = allowed.clone();
    let host_live = host_filter.clone();
    let last_live = last_seen.clone();
    let live = BroadcastStream::new(rx).filter_map(move |msg| {
        let allowed = allowed_live.clone();
        let host = host_live.clone();
        let last = last_live.clone();
        async move {
            match msg {
                Ok(ev) => {
                    if !event_matches(&ev, &allowed, host.as_deref()) {
                        return None;
                    }
                    event_to_sse(&ev, &last)
                }
                Err(_) => Some(Ok(SseEvent::default()
                    .event("stream.overflow")
                    .data("{\"dropped\":true}"))),
            }
        }
    });
    let stream = futures_util::stream::iter(prelude).chain(live);
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response())
}
