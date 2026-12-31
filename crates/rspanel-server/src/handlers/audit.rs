//! Audit log query and export handlers.
use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use rspanel_proto::*;
use rspanel_storage::AuditRow;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::http_util::*;
use crate::state::AppState;

pub async fn audit_list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "audit:read")?;
    let rows = state
        .store
        .list_audit_filtered(
            q.limit.unwrap_or(100).min(500) as i64,
            q.host_id.as_deref().filter(|s| !s.is_empty()),
            q.action.as_deref().filter(|s| !s.is_empty()),
            q.actor.as_deref().filter(|s| !s.is_empty()),
            q.result.as_deref().filter(|s| !s.is_empty()),
            q.from_ms,
            q.to_ms,
        )
        .await
        .map_err(db_err)?;
    let items: Vec<AuditLogDto> = rows.into_iter().map(audit_row_to_dto).collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize, Default)]
pub struct AuditQuery {
    pub limit: Option<u32>,
    pub host_id: Option<String>,
    pub action: Option<String>,
    pub actor: Option<String>,
    pub result: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct AuditExportRequest {
    pub format: Option<String>,
    pub host_id: Option<String>,
    pub action: Option<String>,
    pub actor: Option<String>,
    pub result: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub limit: Option<u32>,
}

fn csv_escape(value: &str) -> String {
    // Mitigate spreadsheet formula injection without altering the raw NDJSON export.
    let guarded = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if guarded.contains(',')
        || guarded.contains('"')
        || guarded.contains('\n')
        || guarded.contains('\r')
    {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

pub async fn audit_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<AuditExportRequest>,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "audit:read")?;
    check_csrf(&auth, &headers)?;
    let format = req.format.as_deref().unwrap_or("csv");
    if !matches!(format, "csv" | "ndjson") {
        return Err(ApiError::bad_request("format must be csv or ndjson"));
    }
    let limit = req.limit.unwrap_or(10_000).clamp(1, 100_000) as i64;
    let rows = state
        .store
        .list_audit_filtered(
            limit,
            req.host_id.as_deref().filter(|s| !s.is_empty()),
            req.action.as_deref().filter(|s| !s.is_empty()),
            req.actor.as_deref().filter(|s| !s.is_empty()),
            req.result.as_deref().filter(|s| !s.is_empty()),
            req.from_ms,
            req.to_ms,
        )
        .await
        .map_err(db_err)?;
    let count = rows.len();
    let (body, content_type, filename) = if format == "csv" {
        let mut out = String::from(
            "id,ts,host_id,actor_type,actor_id,actor_name,action,resource_type,resource_id,result,error_code,source_ip,request_id,job_id,detail_json\n",
        );
        for r in &rows {
            let ts = r.ts.to_string();
            let detail = r.detail.as_ref().map(|v| v.to_string()).unwrap_or_default();
            let cols = [
                r.id.as_str(),
                ts.as_str(),
                r.host_id.as_deref().unwrap_or(""),
                r.actor_type.as_str(),
                r.actor_id.as_deref().unwrap_or(""),
                r.actor_name.as_str(),
                r.action.as_str(),
                r.resource_type.as_deref().unwrap_or(""),
                r.resource_id.as_deref().unwrap_or(""),
                r.result.as_str(),
                r.error_code.as_deref().unwrap_or(""),
                r.source_ip.as_deref().unwrap_or(""),
                r.request_id.as_deref().unwrap_or(""),
                r.job_id.as_deref().unwrap_or(""),
                detail.as_str(),
            ];
            let line: Vec<String> = cols.iter().map(|v| csv_escape(v)).collect();
            out.push_str(&line.join(","));
            out.push('\n');
        }
        (out, "text/csv; charset=utf-8", "rspanel-audit.csv")
    } else {
        let mut out = String::new();
        for r in &rows {
            out.push_str(&serde_json::to_string(r).map_err(|e| ApiError::internal(e.to_string()))?);
            out.push('\n');
        }
        (
            out,
            "application/x-ndjson; charset=utf-8",
            "rspanel-audit.ndjson",
        )
    };
    if body.len() > 100 * 1024 * 1024 {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "audit export exceeds 100 MiB; narrow the filter",
        ));
    }
    audit(
        &state,
        Some(&auth),
        "audit.export",
        req.host_id.as_deref(),
        Some("audit_logs"),
        None,
        "success",
        None,
        Some(json!({"format": format, "count": count})),
        Some(&headers),
    )
    .await;
    let mut resp = Response::new(axum::body::Body::from(body));
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    if let Ok(v) =
        axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
    {
        resp.headers_mut()
            .insert(axum::http::header::CONTENT_DISPOSITION, v);
    }
    Ok(resp)
}

fn audit_row_to_dto(a: AuditRow) -> AuditLogDto {
    AuditLogDto {
        id: a.id,
        ts: a.ts,
        host_id: a.host_id,
        actor_type: a.actor_type,
        actor_id: a.actor_id,
        actor_name: a.actor_name,
        action: a.action,
        resource_type: a.resource_type,
        resource_id: a.resource_id,
        result: a.result,
        error_code: a.error_code,
        source_ip: a.source_ip,
        request_id: a.request_id,
        job_id: a.job_id,
        detail: a.detail,
    }
}

#[cfg(test)]
mod tests {
    use super::csv_escape;

    #[test]
    fn csv_escape_quotes_and_guards_formula_injection() {
        assert_eq!(csv_escape("plain"), "plain");
        assert_eq!(csv_escape("a,b"), "\"a,b\"");
        assert_eq!(csv_escape("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_escape("line1\nline2"), "\"line1\nline2\"");
        assert_eq!(csv_escape("=SUM(A1:A2)"), "'=SUM(A1:A2)");
        assert_eq!(csv_escape("@cmd"), "'@cmd");
        assert_eq!(csv_escape("+1"), "'+1");
    }
}
