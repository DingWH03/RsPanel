use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use flate2::Compression;
use flate2::write::GzEncoder;
use rspanel_core::ids::now_ms;
use serde_json::{Value, json};
use std::io::Write;
use std::sync::Arc;

use crate::http_util::*;
use crate::state::AppState;

fn append_tar_file<W: Write>(
    tar: &mut tar::Builder<W>,
    path: &str,
    data: &[u8],
) -> Result<(), ApiError> {
    let mut header = tar::Header::new_gnu();
    header
        .set_path(path)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    header.set_size(data.len() as u64);
    header.set_mode(0o600);
    header.set_mtime(0);
    header.set_cksum();
    tar.append(&header, data)
        .map_err(|e| ApiError::internal(e.to_string()))
}

pub async fn system_ops_info(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "settings:read")?;
    let db_kind = match state.store.kind() {
        rspanel_storage::DbKind::Sqlite => "sqlite",
        rspanel_storage::DbKind::Postgres => "postgres",
        rspanel_storage::DbKind::MySql => "mysql",
    };
    let ret = &state.config.retention;
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "build": format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        "bind": state.config.server.bind,
        "public_url": state.config.server.public_url,
        "trusted_proxies": state.config.server.trusted_proxies,
        "security_entrance_configured": !state.security_entrance.read().map(|v| v.is_empty()).unwrap_or(true),
        "cookie_secure": state.config.security.cookie_secure,
        "database_backend": db_kind,
        "logging_dir": state.config.logging.dir,
        "log_retention_days": state.config.logging.retention_days,
        "retention": {
            "audit_days": ret.audit_days,
            "job_days": ret.job_days,
            "job_log_days": ret.job_log_days,
            "access_event_days": ret.access_event_days,
            "metric_1m_days": ret.metric_1m_days,
            "metric_5m_days": ret.metric_5m_days
        },
        "backup": {
            "format": "tar.gz",
            "endpoint": "/api/v1/system/backup/export",
            "sqlite_supported": db_kind == "sqlite",
            "includes_master_key": false
        }
    })))
}

pub async fn system_upgrade_info(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "settings:read")?;
    Ok(Json(json!({
        "current_version": env!("CARGO_PKG_VERSION"),
        "latest_version": null,
        "update_available": null,
        "online_check": false,
        "release_url": "https://github.com/DingWH03/RsPanel/releases",
        "backup_recommended": true,
        "upgrade_steps": [
            "下载并保存面板备份（数据库与 server.toml；master.key 需单独安全备份）",
            "从发布页获取与发行版/架构匹配的安装包（deb/rpm/pacman）",
            "使用系统包管理器安装/升级；服务自动重启，数据库迁移在启动时执行",
            "运行 sudo rspanel-ctl doctor 并检查服务状态与日志中心"
        ]
    })))
}

pub async fn system_backup_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let auth = authenticate(&state, &headers).await?;
    require_perm(&auth, "settings:manage")?;
    check_csrf(&auth, &headers)?;
    if state.store.kind() != rspanel_storage::DbKind::Sqlite {
        return Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "not_supported",
            "panel backup export currently supports the SQLite metadata backend only",
        ));
    }
    let now = now_ms();
    let stamp = chrono::DateTime::from_timestamp_millis(now)
        .map(|d| d.format("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_else(|| now.to_string());
    let db_tmp = std::env::temp_dir().join(format!(
        "rspanel-backup-{}-{}.db",
        std::process::id(),
        uuid::Uuid::now_v7()
    ));
    let db_path = db_tmp.to_string_lossy().to_string();
    if let Err(e) = state.store.vacuum_into(&db_path).await {
        return Err(db_err(e));
    }
    let db_bytes = match std::fs::read(&db_tmp) {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_file(&db_tmp);
            return Err(ApiError::internal(format!(
                "read backup snapshot failed: {e}"
            )));
        }
    };
    let _ = std::fs::remove_file(&db_tmp);
    let config_bytes = std::fs::read(&state.config_path)
        .ok()
        .filter(|b| b.len() <= 512 * 1024);
    let manifest = json!({
        "format": "rspanel-panel-backup",
        "format_version": 1,
        "rspanel_version": env!("CARGO_PKG_VERSION"),
        "created_at_ms": now,
        "database_backend": "sqlite",
        "includes": ["manifest.json", "server/rspanel.db", "config/server.toml"],
        "excludes": ["master.key"],
        "notes": "master.key is intentionally not included; back it up separately. Restore with: rspanel-ctl restore-backup --file <archive> --config /etc/rspanel/server.toml --yes"
    });
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|e| ApiError::internal(e.to_string()))?;
    let gz = GzEncoder::new(Vec::new(), Compression::default());
    let mut tar = tar::Builder::new(gz);
    append_tar_file(&mut tar, "manifest.json", &manifest_bytes)?;
    append_tar_file(&mut tar, "server/rspanel.db", &db_bytes)?;
    if let Some(cfg) = &config_bytes {
        append_tar_file(&mut tar, "config/server.toml", cfg)?;
    }
    let gz = tar
        .into_inner()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let archive = gz.finish().map_err(|e| ApiError::internal(e.to_string()))?;
    let size = archive.len();
    audit(
        &state,
        Some(&auth),
        "system.backup_export",
        None,
        Some("system"),
        Some("backup"),
        "success",
        None,
        Some(json!({"size_bytes": size, "includes_config": config_bytes.is_some()})),
        Some(&headers),
    )
    .await;
    let filename = format!("rspanel-backup-{stamp}.tar.gz");
    let mut resp = Response::new(axum::body::Body::from(archive));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/gzip"),
    );
    if let Ok(v) = header::HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(resp.into_response())
}
