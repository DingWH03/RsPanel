//! ACME HTTP-01 issuance/renewal jobs, bound-site reapply and renewal scheduler.
use crate::state::AppState;
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{AuditRow, CertificateRow, JobRow, SiteRow, SiteStateRow, SiteVersionRow};
use serde_json::{Value, json};
use std::time::Duration;

pub const LE_PRODUCTION_DIRECTORY: &str = "https://acme-v02.api.letsencrypt.org/directory";
#[allow(dead_code)]
pub const LE_STAGING_DIRECTORY: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";

pub fn certificate_status(not_after: Option<i64>) -> &'static str {
    match not_after {
        Some(t) if t <= now_ms() => "expired",
        Some(t) if t <= now_ms() + 30 * 86_400_000 => "expiring",
        _ => "valid",
    }
}

fn job_err(code: &str, msg: impl Into<String>) -> Value {
    json!({"code": code, "message": msg.into()})
}

fn site_spec_json(row: &SiteRow, certificate_id: Option<&str>, options: &Value) -> Value {
    json!({
        "name": row.name,
        "kind": row.kind,
        "domains": row.domains,
        "listen_port": row.listen_port,
        "root_path": row.root_path,
        "upstream": row.upstream,
        "ssl_enabled": row.ssl_enabled,
        "certificate_id": certificate_id,
        "options": options,
    })
}

fn domain_covered(cert_domain: &str, host: &str) -> bool {
    let c = cert_domain.trim().to_ascii_lowercase();
    let h = host.trim().to_ascii_lowercase();
    if c == h {
        return true;
    }
    if let Some(suffix) = c.strip_prefix("*.")
        && let Some(prefix) = h.strip_suffix(suffix)
        && let Some(label) = prefix.strip_suffix('.')
        && !label.is_empty()
        && !label.contains('.')
    {
        return true;
    }
    false
}

fn covers(cert_domains: &[String], site_domains: &[String]) -> bool {
    site_domains
        .iter()
        .all(|s| cert_domains.iter().any(|c| domain_covered(c, s)))
}

fn publish(state: &AppState, event: &str, payload: Value) {
    state.events.publish(EventEnvelope {
        topic: "resources".into(),
        event_type: event.into(),
        ts: now_ms(),
        payload,
    });
}

async fn record_system_audit(state: &AppState, action: &str, cert_id: &str, detail: Value) {
    let row = AuditRow {
        id: new_id(),
        ts: now_ms(),
        host_id: Some("local".into()),
        actor_type: "system".into(),
        actor_id: None,
        actor_name: "system".into(),
        action: action.into(),
        resource_type: Some("certificate".into()),
        resource_id: Some(cert_id.into()),
        result: "success".into(),
        error_code: None,
        source_ip: None,
        request_id: None,
        job_id: None,
        detail: Some(detail),
    };
    let _ = state.store.insert_audit(&row).await;
}

async fn reapply_sites_for_cert(
    state: &AppState,
    cert: &CertificateRow,
    explicit_site_id: Option<&str>,
    job_id: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut targets: Vec<(SiteRow, Option<SiteStateRow>, String)> = Vec::new();
    if let Some(site_id) = explicit_site_id
        && let Some(site) = state
            .store
            .get_site(site_id)
            .await
            .map_err(|e| e.to_string())?
        && site.host_id == cert.host_id
    {
        if !covers(&cert.domains, &site.domains) {
            return Err(format!(
                "issued certificate does not cover site {} domains",
                site.name
            ));
        }
        let st = state
            .store
            .get_site_state(site_id)
            .await
            .map_err(|e| e.to_string())?;
        let mut site = site;
        site.ssl_enabled = true;
        targets.push((site, st, "certificate_acme".into()));
    }
    for site in state
        .store
        .list_sites(Some(&cert.host_id))
        .await
        .map_err(|e| e.to_string())?
    {
        if targets.iter().any(|(t, _, _)| t.id == site.id) {
            continue;
        }
        if let Some(st) = state
            .store
            .get_site_state(&site.id)
            .await
            .map_err(|e| e.to_string())?
            && st.certificate_id.as_deref() == Some(cert.id.as_str())
        {
            targets.push((site, Some(st), "certificate_renew".into()));
        }
    }
    let mut applied = Vec::new();
    for (mut site, st, action) in targets {
        let options = st
            .as_ref()
            .map(|s| s.options.clone())
            .unwrap_or_else(|| json!({}));
        let version = state
            .store
            .list_site_versions(&site.id, 1)
            .await
            .map_err(|e| e.to_string())?
            .first()
            .map(|v| v.version)
            .unwrap_or(0)
            + 1;
        let spec = site_spec_json(&site, Some(&cert.id), &options);
        let result = state
            .agent
            .with_timeout(Duration::from_secs(120))
            .call_with_meta(
                "sites.apply",
                json!({"site": spec, "version": version}),
                job_id,
                None,
                None,
            )
            .await;
        match result {
            Ok(v) => {
                let config_hash = v
                    .get("config_hash")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                site.ssl_enabled = true;
                site.status = "synced".into();
                site.last_error = None;
                site.updated_at = now_ms();
                state
                    .store
                    .update_site(&site)
                    .await
                    .map_err(|e| e.to_string())?;
                state
                    .store
                    .insert_site_version(&SiteVersionRow {
                        id: new_id(),
                        site_id: site.id.clone(),
                        version,
                        config_hash: config_hash.clone(),
                        spec: spec.clone(),
                        action: action.clone(),
                        created_by: None,
                        created_at: now_ms(),
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                state
                    .store
                    .upsert_site_state(&SiteStateRow {
                        site_id: site.id.clone(),
                        certificate_id: Some(cert.id.clone()),
                        options,
                        desired_config_hash: Some(config_hash.clone()),
                        observed_config_hash: Some(config_hash),
                        drift: false,
                        updated_at: now_ms(),
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                applied.push(site.id.clone());
                publish(
                    state,
                    "site.status",
                    json!({
                        "host_id": site.host_id,
                        "site_id": site.id,
                        "name": site.name,
                        "status": "synced",
                        "action": action
                    }),
                );
            }
            Err(e) => {
                let msg = e.to_string();
                let _ = state
                    .store
                    .set_site_status(&site.id, "error", Some(&msg))
                    .await;
                return Err(format!("failed to reapply site {}: {msg}", site.name));
            }
        }
    }
    Ok(applied)
}

pub async fn execute_cert_issue_job(state: &AppState, job: &JobRow) -> Result<Value, Value> {
    let cert_id = job
        .params
        .get("cert_id")
        .and_then(Value::as_str)
        .ok_or_else(|| job_err("invalid_argument", "cert_id missing"))?;
    let mut cert = state
        .store
        .get_certificate(cert_id)
        .await
        .map_err(|e| job_err("storage_error", e.to_string()))?
        .ok_or_else(|| job_err("not_found", "certificate not found"))?;
    let domains: Vec<String> = job
        .params
        .get("domains")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_else(|| cert.domains.clone());
    let email = job
        .params
        .get("email")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            cert.acme_config
                .as_ref()
                .and_then(|c| c.get("email"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .ok_or_else(|| job_err("acme_failed", "ACME contact email is missing"))?;
    let directory_url = job
        .params
        .get("directory_url")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            cert.acme_config
                .as_ref()
                .and_then(|c| c.get("directory_url"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| LE_PRODUCTION_DIRECTORY.to_string());
    let explicit_site = job
        .params
        .get("site_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let result = state
        .agent
        .with_timeout(Duration::from_secs(300))
        .call_with_meta(
            "sites.cert_issue",
            json!({
                "cert_id": cert.id,
                "domains": domains,
                "email": email,
                "directory_url": directory_url
            }),
            Some(&job.id),
            job.operation_id.as_deref(),
            job.fencing_token.as_deref(),
        )
        .await;

    match result {
        Ok(value) => {
            let new_domains: Vec<String> = value
                .get("domains")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_else(|| domains.clone());
            cert.domains = new_domains;
            cert.source = "acme".into();
            cert.issuer = value
                .get("issuer")
                .and_then(Value::as_str)
                .map(str::to_string);
            cert.not_before = value.get("not_before").and_then(Value::as_i64);
            cert.not_after = value.get("not_after").and_then(Value::as_i64);
            cert.status = certificate_status(cert.not_after).into();
            cert.observed = Some(json!({
                "fingerprint": value.get("fingerprint"),
                "has_private_key": value.get("has_private_key").and_then(Value::as_bool).unwrap_or(true),
                "account_url": value.get("account_url"),
                "directory_url": value.get("directory_url").cloned().unwrap_or(json!(directory_url)),
                "last_error": null
            }));
            cert.updated_at = now_ms();
            state
                .store
                .update_certificate(&cert)
                .await
                .map_err(|e| job_err("storage_error", e.to_string()))?;
            publish(
                state,
                "certificate.status",
                json!({
                    "host_id": cert.host_id,
                    "certificate_id": cert.id,
                    "name": cert.name,
                    "status": cert.status,
                    "not_after": cert.not_after,
                    "issuer": cert.issuer
                }),
            );
            let applied =
                reapply_sites_for_cert(state, &cert, explicit_site.as_deref(), Some(&job.id))
                    .await
                    .map_err(|msg| job_err("site_apply_failed", msg))?;
            record_system_audit(
                state,
                "certificates.issue_succeeded",
                &cert.id,
                json!({
                    "domains": cert.domains,
                    "not_after": cert.not_after,
                    "issuer": cert.issuer,
                    "sites_applied": applied
                }),
            )
            .await;
            Ok(json!({
                "cert_id": cert.id,
                "domains": cert.domains,
                "issuer": cert.issuer,
                "not_after": cert.not_after,
                "status": cert.status,
                "sites_applied": applied,
                "message": format!("certificate {} issued/renewed", cert.name)
            }))
        }
        Err(err) => {
            let msg = err.to_string();
            if cert.not_after.is_some() {
                // Keep existing certificate metadata usable on failed renewal.
                cert.status = certificate_status(cert.not_after).into();
                let mut observed = cert.observed.clone().unwrap_or_else(|| json!({}));
                if let Some(obj) = observed.as_object_mut() {
                    obj.insert(
                        "last_error".into(),
                        json!(msg.chars().take(500).collect::<String>()),
                    );
                }
                cert.observed = Some(observed);
            } else {
                cert.status = "error".into();
                cert.observed = Some(json!({
                    "pending": false,
                    "last_error": msg.chars().take(500).collect::<String>()
                }));
            }
            cert.updated_at = now_ms();
            let _ = state.store.update_certificate(&cert).await;
            publish(
                state,
                "certificate.status",
                json!({
                    "host_id": cert.host_id,
                    "certificate_id": cert.id,
                    "name": cert.name,
                    "status": cert.status,
                    "error": msg.chars().take(500).collect::<String>()
                }),
            );
            record_system_audit(
                state,
                "certificates.issue_failed",
                &cert.id,
                json!({"error": msg.chars().take(500).collect::<String>()}),
            )
            .await;
            Err(job_err(
                "acme_failed",
                format!("ACME issuance failed: {msg}"),
            ))
        }
    }
}

async fn check_renewals(state: &AppState, days_before: i64) {
    let now = now_ms();
    let cutoff = now + days_before.clamp(1, 365) * 86_400_000;
    let certs = match state.store.list_certificates(Some("local")).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("certificate renewal scan failed: {e}");
            return;
        }
    };
    let jobs = state
        .store
        .list_jobs(200, Some("local"))
        .await
        .unwrap_or_default();
    for cert in certs {
        if cert.source != "acme" || !cert.auto_renew {
            continue;
        }
        let Some(not_after) = cert.not_after else {
            continue;
        };
        if not_after > cutoff {
            continue;
        }
        let active = jobs.iter().any(|j| {
            j.kind == "sites.cert_issue"
                && j.target_id.as_deref() == Some(cert.id.as_str())
                && matches!(
                    j.status.as_str(),
                    "queued" | "running" | "cancelling" | "reconciling"
                )
        });
        if active {
            continue;
        }
        let Some(config) = cert.acme_config.as_ref() else {
            continue;
        };
        let Some(email) = config.get("email").and_then(Value::as_str) else {
            continue;
        };
        let directory_url = config
            .get("directory_url")
            .and_then(Value::as_str)
            .unwrap_or(LE_PRODUCTION_DIRECTORY);
        let job_id = new_id();
        let ts = now_ms();
        let job = JobRow {
            id: job_id.clone(),
            host_id: "local".into(),
            kind: "sites.cert_issue".into(),
            target_type: Some("certificate".into()),
            target_id: Some(cert.id.clone()),
            status: "queued".into(),
            progress: Some(0),
            message: Some(format!("auto renew certificate {}", cert.name)),
            result_json: None,
            error_json: None,
            created_by: None,
            created_at: ts,
            started_at: None,
            finished_at: None,
            params: json!({
                "cert_id": cert.id,
                "domains": cert.domains,
                "email": email,
                "directory_url": directory_url
            }),
            operation_id: Some(new_id()),
            fencing_token: Some(uuid::Uuid::now_v7().to_string()),
            attempt: 1,
            cancel_requested_at: None,
            lease_expires_at: None,
        };
        if let Err(e) = state.store.create_job(&job).await {
            tracing::warn!("queue certificate renewal failed: {e}");
            continue;
        }
        state.events.publish(EventEnvelope {
            topic: "job".into(),
            event_type: "job.created".into(),
            ts,
            payload: json!({
                "job_id": job_id,
                "host_id": "local",
                "kind": "sites.cert_issue",
                "target_id": cert.id,
                "status": "queued",
                "actor": "system"
            }),
        });
        record_system_audit(
            state,
            "certificates.auto_renew",
            &cert.id,
            json!({"job_id": job_id, "not_after": not_after}),
        )
        .await;
    }
}

pub fn spawn_renewal_scheduler(state: std::sync::Arc<AppState>) {
    tokio::spawn(async move {
        let interval_secs = std::env::var("RSPANEL_CERT_RENEW_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(86_400)
            .max(1);
        let days = std::env::var("RSPANEL_CERT_RENEW_BEFORE_DAYS")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(30)
            .clamp(1, 365);
        loop {
            check_renewals(&state, days).await;
            tokio::time::sleep(Duration::from_secs(interval_secs)).await;
        }
    });
}
