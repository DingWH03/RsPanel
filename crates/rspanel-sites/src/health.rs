//! On-demand site HTTP/HTTPS health probes (curl against local loopback with Host/SNI).
use crate::{Result, SitesError};
use serde_json::{Value, json};
use std::process::Command;

fn probe_domain(domain: &str) -> Result<String> {
    let trimmed = domain.trim();
    let probe = if let Some(suffix) = trimmed.strip_prefix("*.") {
        format!("www.{suffix}")
    } else {
        trimmed.to_string()
    };
    if !crate::valid_domain(&probe) || probe.starts_with("*.") {
        return Err(SitesError::Validation(format!(
            "invalid site domain for health check: {domain}"
        )));
    }
    Ok(probe)
}

fn parse_curl_output(
    stdout: &str,
    success: bool,
    stderr: &str,
) -> (Option<u16>, f64, Option<String>) {
    let mut parts = stdout.split_whitespace();
    let code = parts
        .next()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|c| *c > 0);
    let time: f64 = parts
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);
    let error = if success && code.is_some() {
        None
    } else {
        let msg = stderr.trim();
        Some(if msg.is_empty() {
            "probe request failed".to_string()
        } else {
            msg.chars().take(300).collect()
        })
    };
    (code, time, error)
}

pub fn probe_site(domains: &[String], listen_port: u16, ssl_enabled: bool) -> Result<Value> {
    if listen_port == 0 {
        return Err(SitesError::Validation("invalid site listen port".into()));
    }
    if domains.is_empty() {
        return Err(SitesError::Validation(
            "site has no domains to probe".into(),
        ));
    }
    if domains.len() > 10 {
        return Err(SitesError::Validation(
            "too many site domains (max 10)".into(),
        ));
    }
    let curl =
        crate::find_bin("curl").ok_or_else(|| SitesError::DependencyMissing("curl".into()))?;
    let scheme = if ssl_enabled { "https" } else { "http" };
    let mut probes = Vec::new();
    let mut overall_ok = true;
    for raw in domains {
        let domain = probe_domain(raw)?;
        let url = format!("{scheme}://{domain}:{listen_port}/");
        let resolve = format!("{domain}:{listen_port}:127.0.0.1");
        let mut cmd = Command::new(&curl);
        cmd.args([
            "-sS",
            "-o",
            "/dev/null",
            "--max-time",
            "5",
            "--connect-timeout",
            "2",
            "--max-redirs",
            "0",
            "--proto",
            "=http,https",
            "--resolve",
            &resolve,
            "-w",
            "%{http_code} %{time_total}",
            "--url",
            &url,
        ]);
        if ssl_enabled {
            // Certificate trust/expiry is managed separately; probe reachability only.
            cmd.arg("-k");
        }
        let out = cmd.output()?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let (status_code, time, error) = parse_curl_output(&stdout, out.status.success(), &stderr);
        let reachable = error.is_none() && status_code.is_some();
        let ok = reachable && status_code.is_some_and(|c| (200..400).contains(&c));
        if !ok {
            overall_ok = false;
        }
        probes.push(json!({
            "domain": domain,
            "url": url,
            "reachable": reachable,
            "ok": ok,
            "status_code": status_code,
            "latency_ms": (time * 1000.0).round() as u64,
            "error": error
        }));
    }
    Ok(json!({
        "ok": overall_ok,
        "listen_port": listen_port,
        "ssl_enabled": ssl_enabled,
        "probes": probes,
        "checked_at_ms": crate::now_ms()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_probe_domains_ports_and_output() {
        assert_eq!(probe_domain("example.com").unwrap(), "example.com");
        assert_eq!(probe_domain("*.example.com").unwrap(), "www.example.com");
        assert!(probe_domain("../bad").is_err());
        assert!(probe_site(&[], 80, false).is_err());
        assert!(probe_site(&["example.com".into()], 0, false).is_err());
        assert_eq!(parse_curl_output("200 0.123\t", true, "").0, Some(200));
        let (code, _, err) = parse_curl_output("000 0.001", false, "connection refused");
        assert_eq!(code, None);
        assert!(err.unwrap().contains("connection refused"));
    }
}
