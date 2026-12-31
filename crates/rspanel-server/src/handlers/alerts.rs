//! Alert rules, channels, events and deliveries handlers.
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::*;
use rspanel_storage::{AlertChannelRow, AlertEventRow, AlertRuleRow};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::http_util::*;
use crate::state::AppState;

fn alert_rule_dto(r: AlertRuleRow) -> AlertRuleDto {
    AlertRuleDto {
        id: r.id,
        name: r.name,
        kind: r.kind,
        host_selector: r.host_selector,
        target: r.target,
        severity: r.severity,
        channel_ids: r.channel_ids,
        cooldown_secs: r.cooldown_secs,
        enabled: r.enabled,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }
}

fn alert_channel_dto(c: &AlertChannelRow) -> AlertChannelDto {
    let has_secret = c.config_secret_id.is_some();
    AlertChannelDto {
        id: c.id.clone(),
        name: c.name.clone(),
        kind: c.kind.clone(),
        config: c.config.clone(),
        has_password: has_secret && c.kind == "smtp",
        has_secret: has_secret && c.kind == "webhook",
        enabled: c.enabled,
        created_at: c.created_at,
        updated_at: c.updated_at,
    }
}

fn alert_event_dto(e: AlertEventRow) -> AlertEventDto {
    AlertEventDto {
        id: e.id,
        rule_id: e.rule_id,
        host_id: e.host_id,
        fingerprint: e.fingerprint,
        severity: e.severity,
        status: e.status,
        title: e.title,
        summary: e.summary,
        detail: e.detail,
        started_at: e.started_at,
        resolved_at: e.resolved_at,
        last_notified_at: e.last_notified_at,
        notify_count: e.notify_count,
    }
}

fn alert_delivery_dto(d: rspanel_storage::AlertDeliveryRow) -> AlertDeliveryDto {
    AlertDeliveryDto {
        id: d.id,
        event_id: d.event_id,
        channel_id: d.channel_id,
        status: d.status,
        attempt: d.attempt,
        response_code: d.response_code,
        error_message: d.error_message,
        created_at: d.created_at,
        finished_at: d.finished_at,
    }
}

fn validate_rule_fields(
    kind: &str,
    name: &str,
    severity: &str,
    target: &Value,
    host_selector: &Value,
    cooldown_secs: i64,
) -> Result<(), ApiError> {
    if !rspanel_alerts::valid_kind(kind) {
        return Err(ApiError::bad_request("unsupported alert rule kind"));
    }
    if !rspanel_alerts::valid_severity(severity) {
        return Err(ApiError::bad_request(
            "severity must be info, warning or critical",
        ));
    }
    if name.trim().is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("invalid rule name"));
    }
    rspanel_alerts::validate_target(kind, target)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if !host_selector.is_object() {
        return Err(ApiError::bad_request("host_selector must be an object"));
    }
    if !(0..=2_592_000).contains(&cooldown_secs) {
        return Err(ApiError::bad_request(
            "cooldown_secs must be between 0 and 2592000",
        ));
    }
    Ok(())
}

pub async fn alert_rules_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = state.store.list_alert_rules().await.map_err(db_err)?;
    let items: Vec<AlertRuleDto> = rows.into_iter().map(alert_rule_dto).collect();
    Ok(Json(json!({"items": items})))
}

pub async fn alert_rules_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateAlertRuleRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let host_selector = req
        .host_selector
        .unwrap_or_else(|| json!({"type":"host","id":"local"}));
    let cooldown_secs = req.cooldown_secs.unwrap_or(300);
    validate_rule_fields(
        &req.kind,
        &req.name,
        &req.severity,
        &req.target,
        &host_selector,
        cooldown_secs,
    )?;
    let now = now_ms();
    let row = AlertRuleRow {
        id: new_id(),
        name: req.name.clone(),
        kind: req.kind.clone(),
        host_selector,
        target: req.target.clone(),
        severity: req.severity.clone(),
        channel_ids: req.channel_ids.clone(),
        cooldown_secs,
        enabled: true,
        created_at: now,
        updated_at: now,
    };
    state.store.insert_alert_rule(&row).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_rules.create",
        Some("local"),
        Some("alert_rule"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind})),
        Some(&headers),
    )
    .await;
    Ok(created(alert_rule_dto(row)))
}

pub async fn alert_rules_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateAlertRuleRequest>,
) -> Result<Json<AlertRuleDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_alert_rule(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert rule not found"))?;
    if let Some(v) = req.name {
        row.name = v;
    }
    if let Some(v) = req.kind {
        row.kind = v;
    }
    if let Some(v) = req.host_selector {
        row.host_selector = v;
    }
    if let Some(v) = req.target {
        row.target = v;
    }
    if let Some(v) = req.severity {
        row.severity = v;
    }
    if let Some(v) = req.channel_ids {
        row.channel_ids = v;
    }
    if let Some(v) = req.cooldown_secs {
        row.cooldown_secs = v;
    }
    if let Some(v) = req.enabled {
        row.enabled = v;
    }
    validate_rule_fields(
        &row.kind,
        &row.name,
        &row.severity,
        &row.target,
        &row.host_selector,
        row.cooldown_secs,
    )?;
    row.updated_at = now_ms();
    state.store.update_alert_rule(&row).await.map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_rules.update",
        Some("local"),
        Some("alert_rule"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind, "enabled": row.enabled})),
        Some(&headers),
    )
    .await;
    Ok(Json(alert_rule_dto(row)))
}

pub async fn alert_rules_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let deleted = state.store.delete_alert_rule(&id).await.map_err(db_err)?;
    if !deleted {
        return Err(ApiError::not_found("alert rule not found"));
    }
    audit(
        &state,
        Some(&auth),
        "alert_rules.delete",
        Some("local"),
        Some("alert_rule"),
        Some(&id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn alert_channels_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = state.store.list_alert_channels().await.map_err(db_err)?;
    let items: Vec<AlertChannelDto> = rows.iter().map(alert_channel_dto).collect();
    Ok(Json(json!({"items": items})))
}

pub async fn alert_channels_create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateAlertChannelRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    if req.name.trim().is_empty() || req.name.len() > 100 {
        return Err(ApiError::bad_request("invalid channel name"));
    }
    let (clean_config, secret_change) =
        crate::alerts::validate_channel_config(&req.kind, &req.config)
            .map_err(|e| ApiError::bad_request(&e))?;
    let id = new_id();
    let config_secret_id =
        crate::alerts::apply_channel_secret(&state, &id, secret_change, None, Some(&auth.user_id))
            .await
            .map_err(|e| ApiError::internal(format!("store channel secret failed: {e}")))?;
    let now = now_ms();
    let row = AlertChannelRow {
        id,
        name: req.name.clone(),
        kind: req.kind.clone(),
        config: clean_config,
        config_secret_id,
        enabled: req.enabled,
        created_at: now,
        updated_at: now,
    };
    state
        .store
        .insert_alert_channel(&row)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_channels.create",
        None,
        Some("alert_channel"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind})),
        Some(&headers),
    )
    .await;
    Ok(created(alert_channel_dto(&row)))
}

pub async fn alert_channels_update(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateAlertChannelRequest>,
) -> Result<Json<AlertChannelDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let mut row = state
        .store
        .get_alert_channel(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert channel not found"))?;
    if let Some(v) = req.name {
        if v.trim().is_empty() || v.len() > 100 {
            return Err(ApiError::bad_request("invalid channel name"));
        }
        row.name = v;
    }
    if let Some(v) = req.kind {
        if !matches!(v.as_str(), "smtp" | "webhook") {
            return Err(ApiError::bad_request(
                "channel kind must be smtp or webhook",
            ));
        }
        if v != row.kind && req.config.is_none() {
            return Err(ApiError::bad_request(
                "config is required when changing channel kind",
            ));
        }
        row.kind = v;
    }
    let change = if let Some(config) = &req.config {
        let (clean, change) = crate::alerts::validate_channel_config(&row.kind, config)
            .map_err(|e| ApiError::bad_request(&e))?;
        row.config = clean;
        change
    } else {
        // Re-validate the stored non-secret config for safety.
        let (clean, _) = crate::alerts::validate_channel_config(&row.kind, &row.config)
            .map_err(|e| ApiError::bad_request(&e))?;
        row.config = clean;
        crate::alerts::SecretChange::Keep
    };
    // Need to validate with new config secret fields? Config clean already has no secret;
    // validate_channel_config on update with req.config was applied above.
    row.config_secret_id = crate::alerts::apply_channel_secret(
        &state,
        &row.id,
        change,
        row.config_secret_id.as_deref(),
        Some(&auth.user_id),
    )
    .await
    .map_err(|e| ApiError::internal(format!("store channel secret failed: {e}")))?;
    if let Some(v) = req.enabled {
        row.enabled = v;
    }
    row.updated_at = now_ms();
    state
        .store
        .update_alert_channel(&row)
        .await
        .map_err(db_err)?;
    audit(
        &state,
        Some(&auth),
        "alert_channels.update",
        None,
        Some("alert_channel"),
        Some(&row.id),
        "success",
        None,
        Some(json!({"name": row.name, "kind": row.kind, "enabled": row.enabled})),
        Some(&headers),
    )
    .await;
    Ok(Json(alert_channel_dto(&row)))
}

pub async fn alert_channels_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let existing = state.store.get_alert_channel(&id).await.map_err(db_err)?;
    let deleted = state
        .store
        .delete_alert_channel(&id)
        .await
        .map_err(db_err)?;
    if !deleted {
        return Err(ApiError::not_found("alert channel not found"));
    }
    if let Some(old) = existing.and_then(|c| c.config_secret_id) {
        let _ = state.store.delete_secret(&old).await;
    }
    audit(
        &state,
        Some(&auth),
        "alert_channels.delete",
        None,
        Some("alert_channel"),
        Some(&id),
        "success",
        None,
        None,
        Some(&headers),
    )
    .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn alert_channel_test(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertTestResult>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let channel = state
        .store
        .get_alert_channel(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert channel not found"))?;
    let result = crate::alerts::test_channel(&state, &channel).await;
    let (ok, response_code, error) = match result {
        Ok(code) => (true, Some(code), None),
        Err(e) => {
            let truncated: String = e.chars().take(300).collect();
            (false, None, Some(truncated))
        }
    };
    audit(
        &state,
        Some(&auth),
        "alert_channels.test",
        None,
        Some("alert_channel"),
        Some(&channel.id),
        if ok { "success" } else { "failure" },
        if ok { None } else { Some("delivery_failed") },
        Some(json!({"kind": channel.kind, "ok": ok, "response_code": response_code})),
        Some(&headers),
    )
    .await;
    Ok(Json(AlertTestResult {
        ok,
        response_code,
        error,
    }))
}

#[derive(Debug, Deserialize, Default)]
pub struct AlertEventsQuery {
    pub status: Option<String>,
    pub severity: Option<String>,
    pub host_id: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub limit: Option<u32>,
}

pub async fn alert_events_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AlertEventsQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500) as i64;
    let rows = state
        .store
        .list_alert_events_filtered(
            q.status.as_deref(),
            q.severity.as_deref(),
            q.host_id.as_deref(),
            q.from,
            q.to,
            limit,
        )
        .await
        .map_err(db_err)?;
    let items: Vec<AlertEventDto> = rows.into_iter().map(alert_event_dto).collect();
    Ok(Json(json!({"items": items})))
}

pub async fn alert_event_detail(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertEventDetailDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let event = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    let deliveries = state
        .store
        .list_alert_deliveries(&id)
        .await
        .map_err(db_err)?;
    Ok(Json(AlertEventDetailDto {
        event: alert_event_dto(event),
        deliveries: deliveries.into_iter().map(alert_delivery_dto).collect(),
    }))
}

pub async fn alert_event_ack(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertEventDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let event = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    if event.status == "resolved" {
        return Err(ApiError::conflict(
            "alert_resolved",
            "resolved alert event cannot be acknowledged",
        ));
    }
    if event.status == "active" {
        let changed = state.store.ack_alert_event(&id).await.map_err(db_err)?;
        if changed {
            state.events.publish(EventEnvelope {
                topic: "alerts".into(),
                event_type: "alert.acknowledged".into(),
                ts: now_ms(),
                payload: json!({
                    "event_id": event.id,
                    "rule_id": event.rule_id,
                    "host_id": event.host_id,
                    "severity": event.severity,
                    "status": "acknowledged",
                    "title": event.title,
                    "ts": now_ms()
                }),
            });
            audit(
                &state,
                Some(&auth),
                "alert_events.ack",
                event.host_id.as_deref(),
                Some("alert_event"),
                Some(&event.id),
                "success",
                None,
                None,
                Some(&headers),
            )
            .await;
        }
    }
    let updated = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    Ok(Json(alert_event_dto(updated)))
}

pub async fn alert_event_resolve(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AlertEventDto>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:manage")?;
    check_csrf(&auth, &headers)?;
    let event = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    if event.status != "resolved" {
        let now = now_ms();
        state
            .store
            .resolve_alert_event(&id, now)
            .await
            .map_err(db_err)?;
        state.events.publish(EventEnvelope {
            topic: "alerts".into(),
            event_type: "alert.resolved".into(),
            ts: now,
            payload: json!({
                "event_id": event.id,
                "rule_id": event.rule_id,
                "host_id": event.host_id,
                "severity": event.severity,
                "status": "resolved",
                "title": event.title,
                "manual": true,
                "ts": now
            }),
        });
        audit(
            &state,
            Some(&auth),
            "alert_events.resolve",
            event.host_id.as_deref(),
            Some("alert_event"),
            Some(&event.id),
            "success",
            None,
            Some(json!({"manual": true})),
            Some(&headers),
        )
        .await;
    }
    let updated = state
        .store
        .get_alert_event(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("alert event not found"))?;
    Ok(Json(alert_event_dto(updated)))
}

#[derive(Debug, Deserialize, Default)]
pub struct AlertDeliveriesQuery {
    pub event_id: Option<String>,
    pub limit: Option<u32>,
}

pub async fn alert_deliveries_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AlertDeliveriesQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "alerts:read")?;
    let rows = if let Some(event_id) = q.event_id.as_deref() {
        state
            .store
            .list_alert_deliveries(event_id)
            .await
            .map_err(db_err)?
    } else {
        let limit = q.limit.unwrap_or(200).clamp(1, 1000) as i64;
        state
            .store
            .list_all_alert_deliveries(limit)
            .await
            .map_err(db_err)?
    };
    let items: Vec<AlertDeliveryDto> = rows.into_iter().map(alert_delivery_dto).collect();
    Ok(Json(json!({"items": items})))
}
