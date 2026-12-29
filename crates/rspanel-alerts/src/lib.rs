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
