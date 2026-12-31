//! Alert rule evaluation and fingerprint helpers.
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AlertError {
    #[error("invalid rule: {0}")]
    Invalid(String),
}

pub fn valid_severity(s: &str) -> bool {
    matches!(s, "info" | "warning" | "critical")
}
pub fn valid_kind(k: &str) -> bool {
    matches!(
        k,
        "metric_threshold" | "event" | "cert_expiry" | "agent_offline"
    )
}

pub fn compare(operator: &str, threshold: f64, value: f64) -> Result<bool, AlertError> {
    Ok(match operator {
        ">" => value > threshold,
        ">=" => value >= threshold,
        "<" => value < threshold,
        "<=" => value <= threshold,
        "==" => (value - threshold).abs() < f64::EPSILON,
        _ => {
            return Err(AlertError::Invalid(format!(
                "unsupported operator: {operator}"
            )));
        }
    })
}

pub fn evaluate_metric(target: &Value, value: f64) -> Result<bool, AlertError> {
    let op = target
        .get("operator")
        .and_then(Value::as_str)
        .ok_or_else(|| AlertError::Invalid("missing operator".into()))?;
    let threshold = target
        .get("threshold")
        .and_then(Value::as_f64)
        .ok_or_else(|| AlertError::Invalid("missing threshold".into()))?;
    compare(op, threshold, value)
}

pub fn validate_target(kind: &str, target: &Value) -> Result<(), AlertError> {
    let bad = |msg: &str| AlertError::Invalid(msg.to_string());
    if !target.is_object() {
        return Err(bad("target must be an object"));
    }
    match kind {
        "metric_threshold" => {
            let metric = target
                .get("metric")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| bad("target.metric is required"))?;
            if metric.len() > 128 {
                return Err(bad("target.metric is too long"));
            }
            let op = target
                .get("operator")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("target.operator is required"))?;
            if !matches!(op, ">" | ">=" | "<" | "<=" | "==") {
                return Err(bad("target.operator is not supported"));
            }
            let threshold = target
                .get("threshold")
                .and_then(Value::as_f64)
                .ok_or_else(|| bad("target.threshold must be a number"))?;
            if !threshold.is_finite() {
                return Err(bad("target.threshold must be finite"));
            }
            if let Some(d) = target.get("duration_secs")
                && !d.as_i64().is_some_and(|v| (0..=86_400).contains(&v))
            {
                return Err(bad("target.duration_secs must be between 0 and 86400"));
            }
        }
        "event" => {
            if !target
                .get("event_type")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && s.len() <= 128)
            {
                return Err(bad("target.event_type is required"));
            }
            if let Some(c) = target.get("count")
                && !c.as_u64().is_some_and(|v| (1..=10_000).contains(&v))
            {
                return Err(bad("target.count must be between 1 and 10000"));
            }
            if let Some(w) = target.get("window_secs")
                && !w.as_i64().is_some_and(|v| (1..=86_400).contains(&v))
            {
                return Err(bad("target.window_secs must be between 1 and 86400"));
            }
        }
        "cert_expiry" => {
            if let Some(d) = target.get("days_before")
                && !d.as_i64().is_some_and(|v| (1..=365).contains(&v))
            {
                return Err(bad("target.days_before must be between 1 and 365"));
            }
        }
        "agent_offline" => {
            if let Some(a) = target.get("after_secs")
                && !a.as_i64().is_some_and(|v| (1..=86_400).contains(&v))
            {
                return Err(bad("target.after_secs must be between 1 and 86400"));
            }
        }
        _ => return Err(bad("unsupported alert rule kind")),
    }
    Ok(())
}

pub fn fingerprint(rule_id: &str, host_id: &str, target: &Value) -> String {
    let mut h = Sha256::new();
    h.update(rule_id.as_bytes());
    h.update(b"|");
    h.update(host_id.as_bytes());
    h.update(b"|");
    h.update(target.to_string().as_bytes());
    hex::encode(&h.finalize()[..16])
}

pub fn host_matches(selector: &Value, host_id: &str) -> bool {
    match selector.get("type").and_then(Value::as_str) {
        Some("all") | None => true,
        Some("host") => selector
            .get("id")
            .and_then(Value::as_str)
            .map(|h| h == host_id)
            .unwrap_or(false),
        Some("group") => false, // host group resolution is M8
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn validates_targets() {
        assert!(validate_target(
            "metric_threshold",
            &json!({"metric": "cpu.usage_pct", "operator": ">", "threshold": 90, "duration_secs": 60})
        )
        .is_ok());
        assert!(
            validate_target(
                "metric_threshold",
                &json!({"metric": "cpu", "operator": "~", "threshold": 1})
            )
            .is_err()
        );
        assert!(
            validate_target(
                "metric_threshold",
                &json!({"metric": "cpu", "operator": ">", "threshold": "x"})
            )
            .is_err()
        );
        assert!(
            validate_target(
                "event",
                &json!({"event_type": "host.metrics", "count": 2, "window_secs": 30})
            )
            .is_ok()
        );
        assert!(validate_target("event", &json!({})).is_err());
        assert!(validate_target("cert_expiry", &json!({"days_before": 14})).is_ok());
        assert!(validate_target("cert_expiry", &json!({"days_before": 0})).is_err());
        assert!(validate_target("agent_offline", &json!({"after_secs": 30})).is_ok());
        assert!(validate_target("agent_offline", &json!({"after_secs": -1})).is_err());
        assert!(validate_target("bogus", &json!({})).is_err());
    }

    #[test]
    fn metric_ops_and_fingerprint() {
        let t = json!({"operator": ">", "threshold": 90.0});
        assert!(evaluate_metric(&t, 95.0).unwrap());
        assert!(!evaluate_metric(&t, 10.0).unwrap());
        assert!(evaluate_metric(&json!({"operator": ">=", "threshold": 1.0}), 1.0).unwrap());
        assert!(evaluate_metric(&t, 0.0).is_ok());
        assert!(evaluate_metric(&json!({"operator": "~", "threshold": 1}), 1.0).is_err());
        let f1 = fingerprint("r1", "local", &t);
        let f2 = fingerprint("r1", "other", &t);
        assert_ne!(f1, f2);
        assert!(host_matches(&json!({"type":"host","id":"local"}), "local"));
        assert!(!host_matches(&json!({"type":"host","id":"local"}), "other"));
    }
}
