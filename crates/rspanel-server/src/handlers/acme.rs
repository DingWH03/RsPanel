//! ACME certificate issuance/renewal API handlers.
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rspanel_core::ids::{new_id, now_ms};
use rspanel_proto::EventEnvelope;
use rspanel_storage::{CertificateRow, JobRow};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::acme::LE_PRODUCTION_DIRECTORY;
use crate::handlers::job_row_to_dto;
use crate::http_util::*;
use crate::state::AppState;

fn ensure_local(host_id: &str) -> Result<(), ApiError> {
    if host_id == "local" {
        Ok(())
    } else {
        Err(ApiError::not_found("host not found").with_host(host_id))
    }
}

fn valid_domain(d: &str) -> bool {
    if d.is_empty() || d.len() > 253 || d.starts_with("*.") {
        return false;
    }
    !d.starts_with('.')
        && !d.ends_with('.')
        && !d.contains("..")
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.len() <= 64
        && email.len() <= 254
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
        && valid_domain(domain)
}

fn valid_directory_url(url: &str) -> bool {
    let u = url.trim();
    if u.is_empty() || u.len() > 1024 || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if u.starts_with("https://") {
        return true;
    }
    let allow_local = std::env::var("RSPANEL_ACME_ALLOW_LOCAL").ok().as_deref() == Some("1");
    allow_local
        && (u.starts_with("http://127.0.0.1:")
            || u.starts_with("http://localhost:")
            || u.starts_with("http://[::1]:"))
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

fn accepted_job(job: &JobRow) -> Response {
    let mut resp = (StatusCode::ACCEPTED, Json(job_row_to_dto(job))).into_response();
    if let Ok(v) = header::HeaderValue::from_str(&format!("/api/v1/jobs/{}", job.id)) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

async fn queue_cert_job(
    state: &AppState,
    cert_id: &str,
    domains: &[String],
    email: &str,
    directory_url: &str,
    site_id: Option<&str>,
    created_by: Option<&str>,
) -> Result<JobRow, ApiError> {
    let job_id = new_id();
    let ts = now_ms();
    let mut params = json!({
        "cert_id": cert_id,
        "domains": domains,
        "email": email,
        "directory_url": directory_url
    });
    if let Some(site) = site_id
        && let Some(obj) = params.as_object_mut()
    {
        obj.insert("site_id".into(), json!(site));
    }
    let job = JobRow {
        id: job_id.clone(),
        host_id: "local".into(),
        kind: "sites.cert_issue".into(),
        target_type: Some("certificate".into()),
        target_id: Some(cert_id.to_string()),
        status: "queued".into(),
        progress: Some(0),
        message: Some("issue ACME certificate".into()),
        result_json: None,
        error_json: None,
        created_by: created_by.map(str::to_string),
        created_at: ts,
        started_at: None,
        finished_at: None,
        params,
        operation_id: Some(new_id()),
        fencing_token: Some(uuid::Uuid::now_v7().to_string()),
        attempt: 1,
        cancel_requested_at: None,
        lease_expires_at: None,
    };
    state.store.create_job(&job).await.map_err(db_err)?;
    state.events.publish(EventEnvelope {
        topic: "job".into(),
        event_type: "job.created".into(),
        ts,
        payload: json!({
            "job_id": job_id,
            "host_id": "local",
            "kind": "sites.cert_issue",
            "target_id": cert_id,
            "status": "queued",
            "actor": created_by.unwrap_or("system")
        }),
    });
    Ok(job)
}

#[derive(Debug, Deserialize)]
pub struct AcmeRequest {
    #[serde(default = "default_local")]
    pub host_id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub domains: Vec<String>,
    pub email: String,
    #[serde(default)]
    pub directory_url: Option<String>,
    #[serde(default)]
    pub auto_renew: Option<bool>,
    #[serde(default)]
    pub site_id: Option<String>,
}

fn default_local() -> String {
    "local".into()
}

pub async fn certificates_acme_issue(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<AcmeRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    ensure_local(&req.host_id)?;
    let email = req.email.trim().to_string();
    if !valid_email(&email) {
        return Err(ApiError::bad_request("valid contact email is required"));
    }
    if req.domains.is_empty() || req.domains.len() > 100 {
        return Err(ApiError::bad_request("domains must contain 1..100 entries"));
    }
    let mut domains = Vec::new();
    for d in &req.domains {
        let d = d.trim().to_ascii_lowercase();
        if !valid_domain(&d) {
            return Err(ApiError::bad_request(format!(
                "invalid ACME HTTP-01 domain (wildcards are not supported): {d}"
            )));
        }
        if !domains.contains(&d) {
            domains.push(d);
        }
    }
    let directory_url = req
        .directory_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(LE_PRODUCTION_DIRECTORY)
        .to_string();
    if !valid_directory_url(&directory_url) {
        return Err(ApiError::bad_request(
            "directory_url must be an https:// ACME directory URL",
        ));
    }
    let name = match req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => n.to_string(),
        None => format!("acme-{}", domains[0].replace('.', "-"))
            .chars()
            .take(100)
            .collect(),
    };
    if name.is_empty()
        || name.len() > 100
        || name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(ApiError::bad_request("invalid certificate name"));
    }
    let existing = state
        .store
        .list_certificates(Some(&req.host_id))
        .await
        .map_err(db_err)?;
    if existing.iter().any(|c| c.name == name) {
        return Err(ApiError::conflict(
            "already_exists",
            "certificate name already exists",
        ));
    }
    let site_id = req
        .site_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(sid) = &site_id {
        let site = state
            .store
            .get_site(sid)
            .await
            .map_err(db_err)?
            .ok_or_else(|| ApiError::not_found("site not found"))?;
        if site.host_id != req.host_id {
            return Err(ApiError::bad_request("site belongs to a different host"));
        }
        let covered = site
            .domains
            .iter()
            .all(|d| domains.iter().any(|c| domain_covered(c, d)));
        if !covered {
            return Err(ApiError::bad_request(
                "requested ACME domains must cover the bound site's domains",
            ));
        }
    }
    let now = now_ms();
    let cert_id = new_id();
    let row = CertificateRow {
        id: cert_id.clone(),
        host_id: req.host_id.clone(),
        name: name.clone(),
        domains: domains.clone(),
        source: "acme".into(),
        issuer: None,
        not_before: None,
        not_after: None,
        key_secret_id: None,
        acme_config: Some(json!({
            "email": email,
            "directory_url": directory_url,
            "site_id": site_id
        })),
        auto_renew: req.auto_renew.unwrap_or(true),
        status: "issuing".into(),
        observed: Some(json!({"pending": true})),
        created_at: now,
        updated_at: now,
    };
    state.store.insert_certificate(&row).await.map_err(db_err)?;
    let job = queue_cert_job(
        &state,
        &cert_id,
        &domains,
        &email,
        &directory_url,
        site_id.as_deref(),
        Some(&auth.user_id),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "certificates.issue",
        Some(&req.host_id),
        Some("certificate"),
        Some(&cert_id),
        "success",
        None,
        Some(json!({
            "name": name,
            "domains": domains,
            "directory_url": directory_url,
            "auto_renew": row.auto_renew,
            "site_id": site_id,
            "job_id": job.id
        })),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}

pub async fn certificates_acme_renew(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "sites:manage")?;
    check_csrf(&auth, &headers)?;
    let cert = state
        .store
        .get_certificate(&id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| ApiError::not_found("certificate not found"))?;
    if cert.source != "acme" {
        return Err(ApiError::conflict(
            "not_acme_certificate",
            "only ACME certificates can be reissued",
        ));
    }
    let Some(config) = &cert.acme_config else {
        return Err(ApiError::conflict(
            "no_acme_config",
            "certificate has no ACME configuration",
        ));
    };
    let email = config
        .get("email")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::conflict("no_acme_config", "ACME email is missing"))?;
    let directory_url = config
        .get("directory_url")
        .and_then(Value::as_str)
        .unwrap_or(LE_PRODUCTION_DIRECTORY);
    let jobs = state
        .store
        .list_jobs(200, Some("local"))
        .await
        .map_err(db_err)?;
    if jobs.iter().any(|j| {
        j.kind == "sites.cert_issue"
            && j.target_id.as_deref() == Some(id.as_str())
            && matches!(
                j.status.as_str(),
                "queued" | "running" | "cancelling" | "reconciling"
            )
    }) {
        return Err(ApiError::conflict(
            "already_running",
            "certificate issuance/renewal is already running",
        ));
    }
    let job = queue_cert_job(
        &state,
        &cert.id,
        &cert.domains,
        email,
        directory_url,
        config.get("site_id").and_then(Value::as_str),
        Some(&auth.user_id),
    )
    .await?;
    audit(
        &state,
        Some(&auth),
        "certificates.renew",
        Some(&cert.host_id),
        Some("certificate"),
        Some(&cert.id),
        "success",
        None,
        Some(json!({"name": cert.name, "job_id": job.id})),
        Some(&headers),
    )
    .await;
    Ok(accepted_job(&job))
}
