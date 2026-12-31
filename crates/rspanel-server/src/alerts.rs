//! Alert rule evaluation, channel secret handling and notification delivery.
use crate::state::AppState;
use crate::totp;
use hmac::{Hmac, Mac};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{AlertChannelRow, AlertDeliveryRow, AlertEventRow};
use serde_json::{Map, Value, json};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::{IpAddr, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

type HmacSha256 = Hmac<Sha256>;

const MAX_ATTEMPTS: i64 = 5;
const DEFAULT_RETRY_BASE_MS: u64 = 30_000;

pub fn spawn(state: Arc<AppState>) {
    tokio::spawn(async move {
        let interval_ms = std::env::var("RSPANEL_ALERT_EVAL_INTERVAL_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(15_000)
            .max(100);
        let mut tick = tokio::time::interval(Duration::from_millis(interval_ms));
        let mut condition_since: HashMap<String, i64> = HashMap::new();
        let mut offline_since: Option<i64> = None;
        let mut firing_state: HashSet<String> = HashSet::new();
        loop {
            tick.tick().await;
            evaluate_once(
                &state,
                &mut condition_since,
                &mut offline_since,
                &mut firing_state,
            )
            .await;
        }
    });
}

fn publish(state: &AppState, event_type: &str, payload: Value) {
    state.events.publish(EventEnvelope {
        topic: "alerts".into(),
        event_type: event_type.into(),
        ts: now_ms(),
        payload,
    });
}

pub fn channel_aad(secret_id: &str) -> String {
    format!("alert_channel:{secret_id}")
}

/// How an update request changes the encrypted secret payload of a channel.
pub enum SecretChange {
    Keep,
    Clear,
    Set(Value),
}

pub fn validate_channel_config(
    kind: &str,
    config: &Value,
) -> Result<(Value, SecretChange), String> {
    let obj = config
        .as_object()
        .ok_or_else(|| "channel config must be an object".to_string())?;
    let mut clean: Map<String, Value> = obj.clone();
    clean.remove("has_password");
    clean.remove("has_secret");
    let mut secret_map = Map::new();
    let mut explicit_absent = true;
    match kind {
        "smtp" => {
            let host = clean
                .get("host")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "smtp host is required".to_string())?;
            if host.len() > 255 || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err("invalid smtp host".into());
            }
            if let Some(port) = clean.get("port").and_then(Value::as_u64) {
                if port == 0 || port > 65535 {
                    return Err("smtp port must be between 1 and 65535".into());
                }
            } else if clean.get("port").is_some_and(|v| !v.is_null()) {
                return Err("smtp port must be a number".into());
            }
            let security = clean
                .get("security")
                .and_then(Value::as_str)
                .unwrap_or("starttls");
            if !matches!(security, "none" | "starttls" | "tls") {
                return Err("smtp security must be none, starttls or tls".into());
            }
            let from = clean
                .get("from")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "smtp from is required".to_string())?;
            if from.len() > 320 || from.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return Err("invalid smtp from address".into());
            }
            let to = clean
                .get("to")
                .and_then(Value::as_array)
                .ok_or_else(|| "smtp to recipients are required".to_string())?;
            if to.is_empty() || to.len() > 50 {
                return Err("smtp to must contain 1-50 recipients".into());
            }
            for rcpt in to {
                let s = rcpt
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "smtp recipients must be non-empty strings".to_string())?;
                if s.len() > 320 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
                    return Err("invalid smtp recipient".into());
                }
            }
            if let Some(username) = clean.get("username") {
                if username.is_string() || username.is_null() {
                    if username
                        .as_str()
                        .is_some_and(|u| u.len() > 255 || u.chars().any(|c| c.is_control()))
                    {
                        return Err("invalid smtp username".into());
                    }
                } else {
                    return Err("smtp username must be a string".into());
                }
            }
            if let Some(pw) = clean.remove("password") {
                explicit_absent = false;
                if pw.is_null() || pw.as_str() == Some("") {
                    return Ok((Value::Object(clean), SecretChange::Clear));
                }
                let s = pw
                    .as_str()
                    .ok_or_else(|| "smtp password must be a string".to_string())?;
                if s.len() > 1024 {
                    return Err("smtp password too long".into());
                }
                secret_map.insert("password".into(), Value::String(s.to_string()));
            }
        }
        "webhook" => {
            let url = clean
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "webhook url is required".to_string())?;
            let parsed = parse_http_url(url)?;
            let allow_private = clean
                .get("allow_insecure_http")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if parsed.scheme == "http" && !allow_private {
                return Err("http webhook requires allow_insecure_http=true".into());
            }
            if let Some(headers) = clean.get("headers") {
                let map = headers
                    .as_object()
                    .ok_or_else(|| "webhook headers must be an object".to_string())?;
                if map.len() > 20 {
                    return Err("too many webhook headers".into());
                }
                for (key, value) in map {
                    let lk = key.to_ascii_lowercase();
                    if forbidden_header(&lk) {
                        return Err(format!("webhook header not allowed: {key}"));
                    }
                    if key.len() > 128 || key.chars().any(|c| !c.is_ascii_graphic() && c != '-') {
                        return Err("invalid webhook header name".into());
                    }
                    let val = value
                        .as_str()
                        .ok_or_else(|| "webhook header values must be strings".to_string())?;
                    if val.len() > 1024 || val.contains('\r') || val.contains('\n') {
                        return Err("invalid webhook header value".into());
                    }
                }
            }
            if let Some(secret) = clean.remove("secret") {
                explicit_absent = false;
                if secret.is_null() || secret.as_str() == Some("") {
                    return Ok((Value::Object(clean), SecretChange::Clear));
                }
                let s = secret
                    .as_str()
                    .ok_or_else(|| "webhook secret must be a string".to_string())?;
                if s.len() > 1024 {
                    return Err("webhook secret too long".into());
                }
                secret_map.insert("secret".into(), Value::String(s.to_string()));
            }
        }
        other => return Err(format!("unsupported channel kind: {other}")),
    }
    if explicit_absent {
        Ok((Value::Object(clean), SecretChange::Keep))
    } else if secret_map.is_empty() {
        Ok((Value::Object(clean), SecretChange::Clear))
    } else {
        Ok((
            Value::Object(clean),
            SecretChange::Set(Value::Object(secret_map)),
        ))
    }
}

pub fn forbidden_header(lower: &str) -> bool {
    matches!(
        lower,
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "upgrade"
            | "proxy-authorization"
            | "x-rspanel-signature"
            | "x-rspanel-timestamp"
            | "x-rspanel-event"
    )
}

pub async fn apply_channel_secret(
    state: &AppState,
    channel_id: &str,
    change: SecretChange,
    previous_secret_id: Option<&str>,
    created_by: Option<&str>,
) -> Result<Option<String>, String> {
    match change {
        SecretChange::Keep => Ok(previous_secret_id.map(str::to_string)),
        SecretChange::Clear => {
            if let Some(old) = previous_secret_id {
                let _ = state.store.delete_secret(old).await;
            }
            Ok(None)
        }
        SecretChange::Set(secret_json) => {
            let secret_id = new_id();
            let aad = channel_aad(&secret_id);
            let plaintext = secret_json.to_string();
            let (ciphertext, nonce) = totp::encrypt_secret(&state.master_key, &aad, &plaintext)?;
            state
                .store
                .create_secret(
                    &secret_id,
                    &format!("alert-channel:{channel_id}"),
                    "alert_channel",
                    &ciphertext,
                    &nonce,
                    1,
                    &aad,
                    created_by,
                )
                .await
                .map_err(|e| e.to_string())?;
            if let Some(old) = previous_secret_id {
                let _ = state.store.delete_secret(old).await;
            }
            Ok(Some(secret_id))
        }
    }
}

pub async fn load_channel_config(
    state: &AppState,
    channel: &AlertChannelRow,
) -> Result<Value, String> {
    let mut base = channel.config.as_object().cloned().unwrap_or_else(Map::new);
    if let Some(secret_id) = &channel.config_secret_id {
        let row = state
            .store
            .get_secret(secret_id)
            .await
            .map_err(|e| format!("load channel secret failed: {e}"))?
            .ok_or_else(|| "channel secret is missing".to_string())?;
        let expected_aad = channel_aad(secret_id);
        if row.kind != "alert_channel" || row.aad != expected_aad {
            return Err("channel secret binding mismatch".into());
        }
        let plaintext = totp::decrypt_secret(
            &state.master_key,
            &expected_aad,
            &row.ciphertext,
            &row.nonce,
        )?;
        let parsed: Value =
            serde_json::from_str(&plaintext).map_err(|e| format!("invalid secret payload: {e}"))?;
        if let Some(map) = parsed.as_object() {
            for (k, v) in map {
                base.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(Value::Object(base))
}

async fn evaluate_once(
    state: &Arc<AppState>,
    condition_since: &mut HashMap<String, i64>,
    offline_since: &mut Option<i64>,
    firing_state: &mut HashSet<String>,
) {
    let rules = match state.store.list_alert_rules().await {
        Ok(r) => r,
        Err(e) => {
            warn!("alert evaluator: list rules failed: {e}");
            return;
        }
    };
    let channels = state.store.list_alert_channels().await.unwrap_or_default();
    let mut active: HashMap<String, AlertEventRow> = state
        .store
        .list_active_alert_events()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.fingerprint.clone(), e))
        .collect();
    let now = now_ms();
    let need_offline = rules.iter().any(|r| r.enabled && r.kind == "agent_offline");
    let offline = if need_offline {
        !matches!(
            tokio::time::timeout(Duration::from_millis(1500), state.agent.health()).await,
            Ok(Ok(_))
        )
    } else {
        false
    };
    if need_offline {
        if offline {
            offline_since.get_or_insert(now);
        } else {
            *offline_since = None;
        }
    }

    let mut referenced: HashSet<String> = HashSet::new();
    for rule in rules.iter().filter(|r| r.enabled) {
        if !rspanel_alerts::host_matches(&rule.host_selector, "local") {
            continue;
        }
        let (firing, summary, observed) = match rule.kind.as_str() {
            "metric_threshold" => {
                let metric = rule
                    .target
                    .get("metric")
                    .and_then(Value::as_str)
                    .unwrap_or("cpu.usage_pct");
                let value = state
                    .store
                    .latest_metric_rollup("local", metric)
                    .await
                    .unwrap_or(None);
                let condition = value
                    .map(|v| rspanel_alerts::evaluate_metric(&rule.target, v).unwrap_or(false))
                    .unwrap_or(false);
                let duration_secs = rule
                    .target
                    .get("duration_secs")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let firing = if condition {
                    if duration_secs > 0 {
                        let since = *condition_since.entry(rule.id.clone()).or_insert(now);
                        now - since >= duration_secs * 1000
                    } else {
                        condition_since.remove(&rule.id);
                        true
                    }
                } else {
                    condition_since.remove(&rule.id);
                    false
                };
                let summary = format!(
                    "{metric} = {} (operator {}, threshold {})",
                    value
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "n/a".into()),
                    rule.target
                        .get("operator")
                        .and_then(Value::as_str)
                        .unwrap_or(">"),
                    rule.target
                        .get("threshold")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0)
                );
                let observed = json!({"metric": metric, "value": value, "target": rule.target});
                (firing, summary, observed)
            }
            "event" => {
                let event_type = rule
                    .target
                    .get("event_type")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let need = rule
                    .target
                    .get("count")
                    .and_then(Value::as_u64)
                    .unwrap_or(1) as usize;
                let window_secs = rule
                    .target
                    .get("window_secs")
                    .and_then(Value::as_i64)
                    .unwrap_or(60)
                    .clamp(1, 86_400);
                let count = state
                    .events
                    .recent_events(now - window_secs * 1000)
                    .iter()
                    .filter(|e| e.envelope.event_type == event_type)
                    .count();
                (
                    count >= need,
                    format!(
                        "event {event_type} occurred {count} times in {window_secs}s (threshold {need})"
                    ),
                    json!({"event_type": event_type, "count": count, "window_secs": window_secs}),
                )
            }
            "agent_offline" => {
                let after_secs = rule
                    .target
                    .get("after_secs")
                    .and_then(Value::as_i64)
                    .unwrap_or(30)
                    .max(1);
                let firing =
                    offline && offline_since.is_some_and(|since| now - since >= after_secs * 1000);
                (
                    firing,
                    format!("host local agent offline for at least {after_secs}s"),
                    json!({"offline": offline, "offline_since": *offline_since}),
                )
            }
            "cert_expiry" => {
                let days_before = rule
                    .target
                    .get("days_before")
                    .and_then(Value::as_i64)
                    .unwrap_or(7)
                    .clamp(1, 365);
                let cutoff = now + days_before * 86_400_000;
                let certs = state
                    .store
                    .list_certificate_expiries("local")
                    .await
                    .unwrap_or_default();
                let expiring: Vec<String> = certs
                    .iter()
                    .filter(|c| c.not_after <= cutoff)
                    .map(|c| format!("{} ({}d)", c.name, (c.not_after - now) / 86_400_000))
                    .collect();
                let firing = !expiring.is_empty();
                (
                    firing,
                    if firing {
                        format!(
                            "{} certificate(s) expiring within {days_before} days: {}",
                            expiring.len(),
                            expiring.join(", ")
                        )
                    } else {
                        format!("no certificates expiring within {days_before} days")
                    },
                    json!({"days_before": days_before, "expiring": expiring}),
                )
            }
            _ => (
                false,
                "unsupported alert rule kind".into(),
                json!({"kind": rule.kind}),
            ),
        };

        let fingerprint = rspanel_alerts::fingerprint(&rule.id, "local", &rule.target);
        referenced.insert(fingerprint.clone());
        if firing {
            if let Some(existing) = active.remove(&fingerprint) {
                // Acknowledged alerts stay silent until condition recovers.
                if existing.status != "acknowledged" {
                    let last = existing.last_notified_at.unwrap_or(0);
                    if rule.cooldown_secs <= 0 || now - last >= rule.cooldown_secs * 1000 {
                        let count = existing.notify_count + 1;
                        let _ = state
                            .store
                            .update_alert_event_notified(&existing.id, now, count)
                            .await;
                        let mut updated = existing.clone();
                        updated.notify_count = count;
                        updated.last_notified_at = Some(now);
                        dispatch(state, &updated, rule, &channels, "alert.triggered");
                    }
                }
            } else if firing_state.insert(fingerprint.clone()) {
                let event = AlertEventRow {
                    id: new_id(),
                    rule_id: Some(rule.id.clone()),
                    host_id: Some("local".into()),
                    fingerprint: fingerprint.clone(),
                    severity: rule.severity.clone(),
                    status: "active".into(),
                    title: rule.name.clone(),
                    summary: summary.clone(),
                    detail: Some(json!({"observed": observed, "target": rule.target})),
                    started_at: now,
                    resolved_at: None,
                    last_notified_at: Some(now),
                    notify_count: 1,
                };
                if let Err(e) = state.store.insert_alert_event(&event).await {
                    warn!("insert alert event failed: {e}");
                    continue;
                }
                publish(
                    state,
                    "alert.triggered",
                    json!({
                        "event_id": event.id,
                        "rule_id": rule.id,
                        "host_id": "local",
                        "severity": event.severity,
                        "status": "active",
                        "title": event.title,
                        "summary": event.summary,
                        "ts": now
                    }),
                );
                dispatch(state, &event, rule, &channels, "alert.triggered");
            }
            // If it is already firing but has no open event (e.g. manually resolved),
            // stay suppressed until the condition recovers to avoid immediate re-fire.
        } else {
            firing_state.remove(&fingerprint);
            if let Some(existing) = active.remove(&fingerprint) {
                resolve_event(state, &existing, Some(rule), &channels).await;
            }
        }
    }

    for (_, ev) in active {
        if !referenced.contains(&ev.fingerprint) {
            let rule = ev
                .rule_id
                .as_deref()
                .and_then(|rid| rules.iter().find(|r| r.id == rid));
            resolve_event(state, &ev, rule, &channels).await;
        }
    }
}

async fn resolve_event(
    state: &Arc<AppState>,
    event: &AlertEventRow,
    rule: Option<&rspanel_storage::AlertRuleRow>,
    channels: &[AlertChannelRow],
) {
    let now = now_ms();
    if let Err(e) = state.store.resolve_alert_event(&event.id, now).await {
        warn!("resolve alert event failed: {e}");
        return;
    }
    let mut resolved = event.clone();
    resolved.status = "resolved".into();
    resolved.resolved_at = Some(now);
    publish(
        state,
        "alert.resolved",
        json!({
            "event_id": event.id,
            "rule_id": event.rule_id,
            "host_id": event.host_id,
            "severity": event.severity,
            "status": "resolved",
            "title": event.title,
            "ts": now
        }),
    );
    if let Some(rule) = rule {
        dispatch(state, &resolved, rule, channels, "alert.resolved");
    }
}

fn dispatch(
    state: &Arc<AppState>,
    event: &AlertEventRow,
    rule: &rspanel_storage::AlertRuleRow,
    channels: &[AlertChannelRow],
    event_type: &str,
) {
    for channel_id in &rule.channel_ids {
        if let Some(channel) = channels.iter().find(|c| &c.id == channel_id && c.enabled) {
            let state = state.clone();
            let event = event.clone();
            let channel = channel.clone();
            let event_type = event_type.to_string();
            tokio::spawn(async move {
                deliver_with_retry(&state, &event, &channel, &event_type).await;
            });
        }
    }
}

async fn deliver_with_retry(
    state: &AppState,
    event: &AlertEventRow,
    channel: &AlertChannelRow,
    event_type: &str,
) {
    let base_ms = std::env::var("RSPANEL_ALERT_RETRY_BASE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_RETRY_BASE_MS)
        .max(1);
    for attempt in 1..=MAX_ATTEMPTS {
        let result = send_channel(state, channel, event, event_type).await;
        let now = now_ms();
        let (status, code, err, retryable) = match result {
            Ok(code) => ("success", Some(code as i64), None, false),
            Err(fail) => (
                "failed",
                fail.status_code.map(|c| c as i64),
                Some(fail.message),
                fail.retryable,
            ),
        };
        let _ = state
            .store
            .insert_alert_delivery(&AlertDeliveryRow {
                id: new_id(),
                event_id: event.id.clone(),
                channel_id: channel.id.clone(),
                status: status.into(),
                attempt,
                response_code: code,
                error_message: err.clone(),
                created_at: now,
                finished_at: Some(now),
            })
            .await;
        publish(
            state,
            "alert.delivery",
            json!({
                "event_id": event.id,
                "channel_id": channel.id,
                "attempt": attempt,
                "status": status,
                "response_code": code,
                "error": err,
                "ts": now
            }),
        );
        if status == "success" || !retryable || attempt >= MAX_ATTEMPTS {
            break;
        }
        let exp = 1u64
            .checked_shl((attempt - 1) as u32 * 2)
            .unwrap_or(u64::MAX);
        let delay = base_ms.saturating_mul(exp).min(600_000);
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}

#[derive(Debug)]
struct SendFailure {
    message: String,
    status_code: Option<u16>,
    retryable: bool,
}

impl SendFailure {
    fn retry(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status_code: None,
            retryable: true,
        }
    }
    fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status_code: None,
            retryable: false,
        }
    }
    fn http(code: u16, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status_code: Some(code),
            retryable: code == 429 || code >= 500,
        }
    }
}

async fn send_channel(
    state: &AppState,
    channel: &AlertChannelRow,
    event: &AlertEventRow,
    event_type: &str,
) -> Result<u16, SendFailure> {
    let config = load_channel_config(state, channel)
        .await
        .map_err(SendFailure::permanent)?;
    let kind = channel.kind.clone();
    let event = event.clone();
    let event_type = event_type.to_string();
    tokio::task::spawn_blocking(move || match kind.as_str() {
        "webhook" => send_webhook(&config, &event, &event_type),
        "smtp" => send_smtp(&config, &event),
        other => Err(SendFailure::permanent(format!(
            "unsupported channel kind: {other}"
        ))),
    })
    .await
    .map_err(|e| SendFailure::retry(format!("delivery task failed: {e}")))?
}

pub async fn test_channel(state: &AppState, channel: &AlertChannelRow) -> Result<u16, String> {
    let event = AlertEventRow {
        id: new_id(),
        rule_id: None,
        host_id: Some("local".into()),
        fingerprint: "test".into(),
        severity: "info".into(),
        status: "active".into(),
        title: "RsPanel test notification".into(),
        summary: "This is a test notification from RsPanel.".into(),
        detail: None,
        started_at: now_ms(),
        resolved_at: None,
        last_notified_at: None,
        notify_count: 0,
    };
    send_channel(state, channel, &event, "alert.test")
        .await
        .map_err(|e| {
            let mut msg = e.message;
            if let Some(code) = e.status_code {
                msg = format!("HTTP {code}: {msg}");
            }
            msg
        })
}

#[derive(Debug, PartialEq)]
pub struct ParsedHttpUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_http_url(url: &str) -> Result<ParsedHttpUrl, String> {
    let url = url.trim();
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| "URL must start with http:// or https://".to_string())?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err("only http/https URLs are supported".into());
    }
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("invalid URL".into());
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let authority = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    if authority.is_empty() {
        return Err("missing host".into());
    }
    let (host, port) = if let Some(rest6) = authority.strip_prefix('[') {
        let (h, tail) = rest6
            .split_once(']')
            .ok_or_else(|| "invalid IPv6 host".to_string())?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse::<u16>().map_err(|_| "invalid port".to_string())?,
            None => default_port,
        };
        (h.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (
            h.to_string(),
            p.parse::<u16>().map_err(|_| "invalid port".to_string())?,
        )
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() || port == 0 {
        return Err("invalid host/port".into());
    }
    Ok(ParsedHttpUrl {
        scheme,
        host,
        port,
        path: path.to_string(),
    })
}

pub fn ip_blocked(ip: IpAddr, allow_private: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() {
                return true;
            }
            !allow_private && (v4.is_loopback() || v4.is_private())
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            let link_local = (seg[0] & 0xffc0) == 0xfe80;
            let ula = (seg[0] & 0xfe00) == 0xfc00;
            if v6.is_unspecified() || v6.is_multicast() || link_local {
                return true;
            }
            !allow_private && (v6.is_loopback() || ula)
        }
    }
}

pub fn webhook_signature(secret: &str, body: &str, ts: i64) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(format!("{ts}.{body}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn send_webhook(
    config: &Value,
    event: &AlertEventRow,
    event_type: &str,
) -> Result<u16, SendFailure> {
    let url = config
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| SendFailure::permanent("webhook url is required"))?;
    let allow_private = config
        .get("allow_insecure_http")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let parsed = parse_http_url(url).map_err(SendFailure::permanent)?;
    if parsed.scheme == "http" && !allow_private {
        return Err(SendFailure::permanent(
            "http webhook requires allow_insecure_http=true",
        ));
    }
    let addrs: Vec<_> = (parsed.host.as_str(), parsed.port)
        .to_socket_addrs()
        .map_err(|e| SendFailure::retry(format!("resolve webhook host failed: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(SendFailure::retry("webhook host resolved to no addresses"));
    }
    for addr in &addrs {
        if ip_blocked(addr.ip(), allow_private) {
            return Err(SendFailure::permanent(format!(
                "webhook target IP blocked by SSRF policy: {}",
                addr.ip()
            )));
        }
    }
    let ts = now_ms();
    let body = json!({
        "event": event_type,
        "event_id": event.id,
        "rule_id": event.rule_id,
        "entity": "alert",
        "host_id": event.host_id,
        "severity": event.severity,
        "status": event.status,
        "title": event.title,
        "summary": event.summary,
        "ts": ts
    })
    .to_string();
    let secret = config.get("secret").and_then(Value::as_str).unwrap_or("");
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--max-time",
        "10",
        "--connect-timeout",
        "5",
        "--max-filesize",
        "65536",
        "--max-redirs",
        "0",
        "--proto",
        "=http,https",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-H",
        &format!("X-Rspanel-Event: {event_type}"),
    ]);
    if let Some(headers) = config.get("headers").and_then(Value::as_object) {
        for (key, value) in headers {
            if forbidden_header(&key.to_ascii_lowercase()) {
                return Err(SendFailure::permanent(format!(
                    "webhook header not allowed: {key}"
                )));
            }
            let val = value
                .as_str()
                .ok_or_else(|| SendFailure::permanent("valid webhook header value required"))?;
            if val.contains('\r') || val.contains('\n') {
                return Err(SendFailure::permanent("invalid webhook header value"));
            }
            cmd.arg("-H").arg(format!("{key}: {val}"));
        }
    }
    if !secret.is_empty() {
        let sig = webhook_signature(secret, &body, ts);
        cmd.arg("-H")
            .arg(format!("X-Rspanel-Signature: sha256={sig}"));
        cmd.arg("-H").arg(format!("X-Rspanel-Timestamp: {ts}"));
    }
    // Pin the resolved IP to prevent DNS rebinding between check and connect.
    if parsed.host.parse::<IpAddr>().is_err() {
        let pin = &addrs[0];
        let ip = if pin.is_ipv6() {
            format!("[{}]", pin.ip())
        } else {
            pin.ip().to_string()
        };
        cmd.arg("--resolve")
            .arg(format!("{}:{}:{ip}", parsed.host, parsed.port));
    }
    cmd.args([
        "--data-binary",
        "@-",
        "--write-out",
        "\n%{http_code}",
        "--url",
        url,
    ]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| SendFailure::retry(format!("spawn curl failed: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body.as_bytes())
            .map_err(|e| SendFailure::retry(format!("write webhook body failed: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| SendFailure::retry(format!("wait curl failed: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(SendFailure::retry(format!(
            "webhook request failed: {}",
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let code = stdout
        .lines()
        .last()
        .and_then(|l| l.trim().parse::<u16>().ok())
        .unwrap_or(0);
    if (200..300).contains(&code) {
        Ok(code)
    } else {
        Err(SendFailure::http(
            code,
            format!("webhook returned HTTP {code}"),
        ))
    }
}

fn send_smtp(config: &Value, event: &AlertEventRow) -> Result<u16, SendFailure> {
    let host = config
        .get("host")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SendFailure::permanent("smtp host is required"))?;
    let port = config.get("port").and_then(Value::as_u64).unwrap_or(587) as u16;
    if port == 0 {
        return Err(SendFailure::permanent("invalid smtp port"));
    }
    let security = config
        .get("security")
        .and_then(Value::as_str)
        .unwrap_or("starttls");
    if !matches!(security, "none" | "starttls" | "tls") {
        return Err(SendFailure::permanent(
            "smtp security must be none, starttls or tls",
        ));
    }
    let from = config
        .get("from")
        .and_then(Value::as_str)
        .ok_or_else(|| SendFailure::permanent("smtp from is required"))?;
    let recipients: Vec<String> = config
        .get("to")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if recipients.is_empty() {
        return Err(SendFailure::permanent("smtp to recipients are required"));
    }
    if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SendFailure::permanent("invalid smtp host"));
    }
    let scheme = if security == "tls" { "smtps" } else { "smtp" };
    let url = format!("{scheme}://{host}:{port}");
    let mut args: Vec<String> = vec![
        "-sS".into(),
        "--max-time".into(),
        "10".into(),
        "--url".into(),
        url,
        "--mail-from".into(),
        from.to_string(),
    ];
    for rcpt in &recipients {
        args.push("--mail-rcpt".into());
        args.push(rcpt.clone());
    }
    if security == "starttls" {
        args.push("--ssl-reqd".into());
    }
    let username = config.get("username").and_then(Value::as_str).unwrap_or("");
    let password = config.get("password").and_then(Value::as_str).unwrap_or("");
    let mut netrc_path = None;
    if !username.is_empty() {
        let path = std::env::temp_dir().join(format!("rspanel-smtp-{}.netrc", new_id()));
        std::fs::write(
            &path,
            format!("machine {host}\nlogin {username}\npassword {password}\n"),
        )
        .map_err(|e| SendFailure::permanent(format!("write netrc failed: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        args.push("--netrc-file".into());
        args.push(path.to_string_lossy().to_string());
        netrc_path = Some(path);
    }
    args.push("--upload-file".into());
    args.push("-".into());
    let body = format!(
        "From: {from}\r\nTo: {}\r\nSubject: [RsPanel][{}] {}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}\r\n",
        recipients.join(", "),
        event.severity,
        event.title,
        event.summary
    );
    let output = Command::new("curl")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(body.as_bytes());
            }
            child.wait_with_output()
        })
        .map_err(|e| SendFailure::retry(format!("send smtp failed: {e}")));
    if let Some(path) = netrc_path {
        let _ = std::fs::remove_file(path);
    }
    let out = output?;
    if out.status.success() {
        Ok(250)
    } else {
        Err(SendFailure::retry(format!(
            "smtp failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_webhook_urls() {
        let u = parse_http_url("https://example.com/hook?x=1").unwrap();
        assert_eq!(u.scheme, "https");
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.path, "/hook?x=1");
        let u = parse_http_url("http://127.0.0.1:8080/hook").unwrap();
        assert_eq!(u.host, "127.0.0.1");
        assert_eq!(u.port, 8080);
        assert!(parse_http_url("ftp://example.com/x").is_err());
        assert!(parse_http_url("not a url").is_err());
        assert!(parse_http_url("http://example.com:0/").is_err());
        let u = parse_http_url("https://[::1]:8443/x").unwrap();
        assert_eq!(u.host, "::1");
        assert_eq!(u.port, 8443);
    }

    #[test]
    fn blocks_ssrf_targets_and_signs_payloads() {
        use std::net::{Ipv4Addr, Ipv6Addr};
        assert!(ip_blocked(
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            true
        ));
        assert!(ip_blocked(IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)), true));
        assert!(ip_blocked(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), false));
        assert!(!ip_blocked(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), true));
        assert!(ip_blocked(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)), false));
        assert!(!ip_blocked(
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            false
        ));
        assert!(ip_blocked(IpAddr::V6(Ipv6Addr::LOCALHOST), false));
        assert!(!ip_blocked(IpAddr::V6(Ipv6Addr::LOCALHOST), true));
        let sig1 = webhook_signature("secret", "{\"a\":1}", 1000);
        let sig2 = webhook_signature("secret", "{\"a\":1}", 1000);
        let sig3 = webhook_signature("secret", "{\"a\":1}", 1001);
        assert_eq!(sig1, sig2);
        assert_ne!(sig1, sig3);
        assert_eq!(sig1.len(), 64);
    }

    #[test]
    fn validates_channel_config_and_extracts_secrets() {
        let (clean, change) = validate_channel_config(
            "webhook",
            &json!({"url": "https://example.com/hook", "secret": "s3cr3t", "headers": {"X-Token": "abc"}}),
        )
        .unwrap();
        assert!(clean.get("secret").is_none());
        assert_eq!(clean["headers"]["X-Token"], "abc");
        match change {
            SecretChange::Set(v) => assert_eq!(v["secret"], "s3cr3t"),
            _ => panic!("expected Set"),
        }
        assert!(
            validate_channel_config("webhook", &json!({"url": "http://example.com/hook"})).is_err()
        );
        assert!(
            validate_channel_config(
                "webhook",
                &json!({"url": "http://127.0.0.1/hook", "allow_insecure_http": true})
            )
            .is_ok()
        );
        assert!(
            validate_channel_config(
                "webhook",
                &json!({"url": "https://example.com", "headers": {"Host": "evil"}})
            )
            .is_err()
        );
        let (clean, change) = validate_channel_config(
            "smtp",
            &json!({"host": "smtp.example.com", "from": "a@example.com", "to": ["b@example.com"], "password": "pw"}),
        )
        .unwrap();
        assert!(clean.get("password").is_none());
        assert!(matches!(change, SecretChange::Set(_)));
        assert!(
            validate_channel_config(
                "smtp",
                &json!({"host": "smtp.example.com", "from": "a@example.com", "to": []})
            )
            .is_err()
        );
    }
}
