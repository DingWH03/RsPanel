#![allow(clippy::result_large_err)]
mod acme;
mod alerts;
mod appstacks;
mod appstore;
mod databases;
mod handlers;
mod http_util;
mod idempotency;
mod jobs;
mod plugins;
mod state;
mod totp;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rand::RngCore;
use rspanel_agent_client::AgentClient;
use rspanel_core::config::load_server_config;
use rspanel_proto::openapi_document;
use rspanel_storage::Store;
use rust_embed::RustEmbed;
use state::AppState;
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tracing::{error, info};

#[derive(RustEmbed)]
#[folder = "../../web/dist/"]
struct Assets;

fn init_tracing(config: &rspanel_core::config::ServerConfig) {
    use tracing_subscriber::prelude::*;
    let level = config.telemetry.log_level.clone();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
    let stderr_layer = tracing_subscriber::fmt::layer()
        .compact()
        .with_target(false)
        .with_writer(std::io::stderr);
    let store = match rspanel_core::logging::LogStore::new(
        &config.logging.dir,
        "server",
        config.logging.max_size_mb.max(1) * 1024 * 1024,
        config.logging.retention_days,
        config.logging.archive_max_mb * 1024 * 1024,
    ) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("server file logging disabled ({}): {e}", config.logging.dir);
            None
        }
    };
    if let Some(store) = store {
        let file_layer = tracing_subscriber::fmt::layer()
            .json()
            .with_target(true)
            .with_ansi(false)
            .with_writer(move || store.writer());
        tracing_subscriber::registry()
            .with(filter)
            .with(stderr_layer)
            .with(file_layer)
            .init();
    } else {
        tracing_subscriber::registry()
            .with(filter)
            .with(stderr_layer)
            .init();
    }
}

fn parse_config_arg() -> PathBuf {
    let mut args = std::env::args().skip(1);
    let mut config = PathBuf::from("/etc/rspanel/server.toml");
    while let Some(a) = args.next() {
        if a == "--config"
            && let Some(v) = args.next()
        {
            config = PathBuf::from(v);
        }
    }
    config
}

fn load_or_create_master_key(path: &Path) -> Result<Vec<u8>, String> {
    if let Ok(bytes) = std::fs::read(path) {
        if bytes.len() == 32 {
            return Ok(bytes);
        }
        return Err(format!(
            "master key {} must be exactly 32 bytes",
            path.display()
        ));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut key = vec![0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    std::fs::write(path, &key).map_err(|e| e.to_string())?;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    Ok(key)
}

#[tokio::main]
async fn main() {
    let config_path = parse_config_arg();
    let config = match load_server_config(&config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "failed to load server config {}: {e}",
                config_path.display()
            );
            std::process::exit(1);
        }
    };
    init_tracing(&config);

    let master_key = match load_or_create_master_key(Path::new(&config.secrets.master_key_file)) {
        Ok(k) => k,
        Err(e) => {
            error!("master key error: {e}");
            std::process::exit(1);
        }
    };
    let store = match Store::connect(&config.database.url, config.database.max_connections).await {
        Ok(s) => s,
        Err(e) => {
            error!("database connect failed: {e}");
            std::process::exit(1);
        }
    };
    if config.database.run_migrations {
        if let Err(e) = store.migrate().await {
            error!("database migration failed: {e}");
            std::process::exit(1);
        }
    } else if let Err(e) = store.ping().await {
        error!("database unreachable: {e}");
        std::process::exit(1);
    }
    let agent = AgentClient::new(
        &config.agent.socket,
        "local",
        config.agent.request_timeout_ms,
    );
    let bind = config.server.bind.clone();
    let security_entrance = store
        .get_setting("security_entrance")
        .await
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let plugin_max_memory_mb = config.plugin.max_memory_mb;
    let plugin_max_execution_ms = config.plugin.max_execution_ms;
    let state = Arc::new(AppState {
        config: Arc::new(config),
        config_path,
        security_entrance: std::sync::RwLock::new(security_entrance),
        store,
        agent,
        master_key: Arc::new(master_key),
        events: Arc::new(state::EventBus::new(1024)),
        plugins: match plugins::PluginManager::new(plugin_max_memory_mb, plugin_max_execution_ms) {
            Ok(m) => Arc::new(m),
            Err(e) => {
                error!("plugin runtime init failed: {e}");
                std::process::exit(1);
            }
        },
        terminals: Arc::new(Mutex::new(HashMap::new())),
        login_limiter: std::sync::Mutex::new(HashMap::new()),
    });
    if let Err(e) = appstore::seed_official_source(&state).await {
        tracing::warn!("failed to seed official app store source: {e}");
    }
    {
        let plugin_state = state.clone();
        tokio::spawn(async move {
            plugins::reload_enabled_on_startup(plugin_state).await;
        });
    }
    jobs::spawn(state.clone());
    alerts::spawn(state.clone());
    acme::spawn_renewal_scheduler(state.clone());
    appstore::spawn_auto_sync_scheduler(state.clone());
    tokio::spawn(handlers::run_metrics_collector(state.clone()));
    tokio::spawn(handlers::run_terminal_reaper(state.clone()));

    // Background retention pruning (SQL minimal logs + panel log archives).
    {
        let cleanup_state = state.clone();
        tokio::spawn(async move {
            loop {
                handlers::run_retention_cleanup(&cleanup_state).await;
                tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
            }
        });
    }
    // Background SSH authentication event collector -> SQL access_events (batched, deduplicated).
    tokio::spawn(handlers::run_ssh_event_collector(state.clone()));

    let app = Router::new()
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route("/api-docs/openapi.json", get(openapi))
        .route("/api/v1/auth/status", get(handlers::auth_status))
        .route("/api/v1/auth/setup", post(handlers::auth_setup))
        .route("/api/v1/auth/login", post(handlers::auth_login))
        .route("/api/v1/auth/logout", post(handlers::auth_logout))
        .route("/api/v1/auth/totp/setup", post(handlers::totp_setup))
        .route("/api/v1/auth/totp/enable", post(handlers::totp_enable))
        .route("/api/v1/auth/totp/disable", post(handlers::totp_disable))
        .route("/api/v1/auth/me", get(handlers::auth_me))
        .route("/api/v1/auth/csrf", get(handlers::auth_csrf))
        .route(
            "/api/v1/auth/password",
            post(handlers::auth_password_change),
        )
        .route(
            "/api/v1/auth/profile",
            axum::routing::patch(handlers::auth_profile_update),
        )
        .route("/api/v1/auth/sessions", get(handlers::auth_sessions_list))
        .route(
            "/api/v1/auth/sessions/{id}",
            axum::routing::delete(handlers::auth_session_revoke),
        )
        .route("/api/v1/auth/logout-all", post(handlers::auth_logout_all))
        .route(
            "/api/v1/tokens",
            get(handlers::tokens_list).post(handlers::tokens_create),
        )
        .route(
            "/api/v1/tokens/{id}",
            axum::routing::delete(handlers::token_revoke),
        )
        .route(
            "/api/v1/users",
            get(handlers::users_list).post(handlers::users_create),
        )
        .route(
            "/api/v1/users/{id}",
            get(handlers::user_get)
                .patch(handlers::user_update)
                .delete(handlers::user_delete),
        )
        .route(
            "/api/v1/users/{id}/reset-password",
            post(handlers::user_reset_password),
        )
        .route(
            "/api/v1/roles",
            get(handlers::roles_list).post(handlers::roles_create),
        )
        .route("/api/v1/hosts", get(handlers::hosts_list))
        .route(
            "/api/v1/hosts/{host_id}/overview",
            get(handlers::host_overview),
        )
        .route("/api/v1/hosts/{host_id}/health", get(handlers::host_health))
        .route(
            "/api/v1/hosts/{host_id}/system/toolbox",
            get(handlers::toolbox_info),
        )
        .route(
            "/api/v1/hosts/{host_id}/system/timezone",
            post(handlers::toolbox_timezone_set),
        )
        .route(
            "/api/v1/hosts/{host_id}/system/journal/vacuum",
            post(handlers::toolbox_journal_vacuum),
        )
        .route(
            "/api/v1/hosts/{host_id}/system/docker/prune",
            post(handlers::toolbox_docker_prune),
        )
        .route(
            "/api/v1/hosts/{host_id}/system/updates",
            get(handlers::toolbox_updates),
        )
        .route(
            "/api/v1/hosts/{host_id}/logs/panel",
            get(handlers::panel_logs),
        )
        .route(
            "/api/v1/hosts/{host_id}/logs/panel/archives",
            get(handlers::panel_archives),
        )
        .route(
            "/api/v1/hosts/{host_id}/logs/panel/archives/{name}",
            get(handlers::panel_archive_download),
        )
        .route(
            "/api/v1/hosts/{host_id}/logs/units/{unit}",
            get(handlers::unit_logs),
        )
        .route(
            "/api/v1/hosts/{host_id}/logs/cleanup",
            post(handlers::logs_cleanup),
        )
        .route(
            "/api/v1/hosts/{host_id}/access-events",
            get(handlers::access_events_list),
        )
        .route(
            "/api/v1/hosts/{host_id}/ssh-sessions",
            get(handlers::ssh_sessions),
        )
        .route(
            "/api/v1/hosts/{host_id}/logs/stream",
            get(handlers::logs_stream),
        )
        .route(
            "/api/v1/hosts/{host_id}/access-events/stats",
            get(handlers::access_events_stats),
        )
        .route(
            "/api/v1/hosts/{host_id}/metrics",
            get(handlers::host_metrics),
        )
        .route(
            "/api/v1/hosts/{host_id}/processes",
            get(handlers::host_processes),
        )
        .route(
            "/api/v1/hosts/{host_id}/processes/{pid}/kill",
            post(handlers::host_process_kill),
        )
        .route(
            "/api/v1/hosts/{host_id}/services",
            get(handlers::host_services),
        )
        .route(
            "/api/v1/hosts/{host_id}/services/{unit}/action",
            post(handlers::host_service_action),
        )
        .route(
            "/api/v1/hosts/{host_id}/services/{unit}/logs",
            get(handlers::host_service_logs),
        )
        .route(
            "/api/v1/hosts/{host_id}/security",
            get(handlers::security_overview),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/firewall",
            get(handlers::firewall_get),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/firewall/apply",
            post(handlers::firewall_apply),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/firewall/enable",
            post(handlers::firewall_enable),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/firewall/disable",
            post(handlers::firewall_disable),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/ssh",
            get(handlers::ssh_get),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/ssh/apply",
            post(handlers::ssh_apply),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/ssh/confirm",
            post(handlers::ssh_confirm),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/fail2ban",
            get(handlers::fail2ban_get),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/fail2ban/install",
            post(handlers::fail2ban_install),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/fail2ban/jails/{jail}",
            patch(handlers::fail2ban_jail_set),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/fail2ban/jails/{jail}/unban",
            post(handlers::fail2ban_unban),
        )
        .route(
            "/api/v1/hosts/{host_id}/security/baseline",
            get(handlers::baseline_check),
        )
        .route("/api/v1/files/list", get(handlers::files_list))
        .route("/api/v1/files/stat", get(handlers::files_stat))
        .route("/api/v1/files/read", get(handlers::files_read))
        .route(
            "/api/v1/files/content",
            get(handlers::files_download).put(handlers::files_upload),
        )
        .route("/api/v1/files/mkdir", post(handlers::files_mkdir))
        .route("/api/v1/files/rename", post(handlers::files_rename))
        .route("/api/v1/files/remove", post(handlers::files_remove))
        .route("/api/v1/files/chmod", post(handlers::files_chmod))
        .route("/api/v1/files/archive", post(handlers::files_archive))
        .route("/api/v1/files/extract", post(handlers::files_extract))
        .route("/api/v1/terminal/sessions", post(handlers::terminal_create))
        .route(
            "/api/v1/terminal/sessions/{id}",
            axum::routing::delete(handlers::terminal_close),
        )
        .route(
            "/api/v1/ws/terminal/{session_id}",
            get(handlers::terminal_ws),
        )
        .route("/api/v1/jobs", get(handlers::jobs_list))
        .route("/api/v1/jobs/{id}", get(handlers::job_get))
        .route("/api/v1/jobs/{id}/cancel", post(handlers::job_cancel))
        .route("/api/v1/jobs/{id}/logs", get(handlers::job_logs))
        .route("/api/v1/events", get(handlers::events_sse))
        .route(
            "/api/v1/sites",
            get(handlers::sites_list).post(handlers::sites_create),
        )
        .route(
            "/api/v1/sites/{id}",
            get(handlers::sites_get)
                .patch(handlers::sites_update)
                .delete(handlers::sites_delete),
        )
        .route("/api/v1/sites/{id}/reapply", post(handlers::sites_reapply))
        .route("/api/v1/sites/{id}/status", get(handlers::sites_status))
        .route("/api/v1/sites/{id}/health", get(handlers::sites_health))
        .route("/api/v1/sites/{id}/versions", get(handlers::sites_versions))
        .route(
            "/api/v1/sites/{id}/rollback",
            post(handlers::sites_rollback),
        )
        .route("/api/v1/sites/{id}/logs", get(handlers::site_logs))
        .route(
            "/api/v1/certificates",
            get(handlers::certificates_list).post(handlers::certificates_create),
        )
        .route(
            "/api/v1/certificates/acme",
            post(handlers::certificates_acme_issue),
        )
        .route(
            "/api/v1/certificates/{id}",
            axum::routing::patch(handlers::certificates_update)
                .delete(handlers::certificates_delete),
        )
        .route(
            "/api/v1/certificates/{id}/renew",
            post(handlers::certificates_acme_renew),
        )
        .route("/api/v1/database-instances", get(handlers::databases_list))
        .route(
            "/api/v1/database-instances/install",
            post(handlers::databases_install),
        )
        .route(
            "/api/v1/database-instances/adopt",
            post(handlers::databases_adopt),
        )
        .route(
            "/api/v1/database-instances/test-connection",
            post(handlers::databases_test_connection),
        )
        .route(
            "/api/v1/database-instances/{id}",
            get(handlers::database_instance_get).delete(handlers::database_instance_delete),
        )
        .route(
            "/api/v1/database-instances/{id}/actions",
            post(handlers::database_instance_action),
        )
        .route(
            "/api/v1/database-instances/{id}/databases",
            get(handlers::database_databases_list).post(handlers::database_database_create),
        )
        .route(
            "/api/v1/database-instances/{id}/databases/{name}",
            axum::routing::delete(handlers::database_database_delete),
        )
        .route(
            "/api/v1/database-instances/{id}/users",
            get(handlers::database_users_list).post(handlers::database_user_create),
        )
        .route(
            "/api/v1/database-instances/{id}/users/{user}",
            axum::routing::patch(handlers::database_user_update)
                .delete(handlers::database_user_delete),
        )
        .route(
            "/api/v1/database-instances/{id}/reveal-credential",
            post(handlers::database_reveal_credential),
        )
        .route(
            "/api/v1/database-instances/{id}/test-connection",
            post(handlers::database_instance_test_connection),
        )
        .route(
            "/api/v1/hosts/{host_id}/components",
            get(handlers::components_list),
        )
        .route(
            "/api/v1/hosts/{host_id}/components/install",
            post(handlers::components_install),
        )
        .route(
            "/api/v1/containers/status",
            get(handlers::containers_status),
        )
        .route("/api/v1/containers", get(handlers::containers_list))
        .route(
            "/api/v1/containers/{id}/actions",
            post(handlers::containers_action),
        )
        .route(
            "/api/v1/containers/{id}/logs",
            get(handlers::container_logs),
        )
        .route(
            "/api/v1/containers/daemon-config",
            get(handlers::daemon_config_get).post(handlers::daemon_config_apply),
        )
        .route(
            "/api/v1/containers/registries/login",
            post(handlers::registry_login),
        )
        .route(
            "/api/v1/containers/registries/logout",
            post(handlers::registry_logout),
        )
        .route(
            "/api/v1/containers/{id}",
            get(handlers::container_detail).delete(handlers::container_delete),
        )
        .route(
            "/api/v1/containers/{id}/stats",
            get(handlers::container_stats),
        )
        .route(
            "/api/v1/containers/{id}/exec",
            post(handlers::container_exec),
        )
        .route("/api/v1/images", get(handlers::images_list))
        .route("/api/v1/images/pull", post(handlers::image_pull))
        .route("/api/v1/images/prune", post(handlers::images_prune))
        .route(
            "/api/v1/images/{*image}",
            axum::routing::delete(handlers::image_delete),
        )
        .route(
            "/api/v1/networks",
            get(handlers::networks_list).post(handlers::networks_create),
        )
        .route(
            "/api/v1/networks/{id}",
            axum::routing::delete(handlers::networks_remove),
        )
        .route(
            "/api/v1/volumes",
            get(handlers::volumes_list).post(handlers::volumes_create),
        )
        .route(
            "/api/v1/volumes/{name}",
            axum::routing::delete(handlers::volumes_remove),
        )
        .route(
            "/api/v1/app-stacks",
            get(handlers::stacks_list).post(handlers::stacks_create),
        )
        .route(
            "/api/v1/app-stacks/{id}",
            get(handlers::stacks_get).delete(handlers::stacks_delete),
        )
        .route(
            "/api/v1/app-stacks/{id}/actions",
            post(handlers::stacks_action),
        )
        .route("/api/v1/app-stacks/{id}/logs", get(handlers::stacks_logs))
        .route("/api/v1/audit-logs", get(handlers::audit_list))
        .route("/api/v1/audit-logs/export", post(handlers::audit_export))
        .route(
            "/api/v1/alert-rules",
            get(handlers::alert_rules_list).post(handlers::alert_rules_create),
        )
        .route(
            "/api/v1/alert-rules/{id}",
            patch(handlers::alert_rules_update).delete(handlers::alert_rules_delete),
        )
        .route(
            "/api/v1/alert-channels",
            get(handlers::alert_channels_list).post(handlers::alert_channels_create),
        )
        .route(
            "/api/v1/alert-channels/{id}",
            patch(handlers::alert_channels_update).delete(handlers::alert_channels_delete),
        )
        .route(
            "/api/v1/alert-channels/{id}/test",
            post(handlers::alert_channel_test),
        )
        .route("/api/v1/alert-events", get(handlers::alert_events_list))
        .route(
            "/api/v1/alert-events/{id}",
            get(handlers::alert_event_detail),
        )
        .route(
            "/api/v1/alert-events/{id}/ack",
            post(handlers::alert_event_ack),
        )
        .route(
            "/api/v1/alert-events/{id}/resolve",
            post(handlers::alert_event_resolve),
        )
        .route(
            "/api/v1/alert-deliveries",
            get(handlers::alert_deliveries_list),
        )
        .route("/api/v1/app-store/catalog", get(handlers::catalog_list))
        .route(
            "/api/v1/app-store/catalog/{source_id}/{app_id}",
            get(handlers::catalog_detail),
        )
        .route(
            "/api/v1/app-store/snapshots/{snapshot_id}/apps/{app_id}/{version}/icon",
            get(handlers::catalog_icon),
        )
        .route(
            "/api/v1/app-store/sources",
            get(handlers::sources_list).post(handlers::sources_create),
        )
        .route(
            "/api/v1/app-store/sources/{id}",
            patch(handlers::sources_update).delete(handlers::sources_delete),
        )
        .route(
            "/api/v1/app-store/sources/{id}/sync",
            post(handlers::sources_sync),
        )
        .route(
            "/api/v1/app-store/sources/{id}/trust",
            post(handlers::sources_trust),
        )
        .route(
            "/api/v1/app-store/install",
            post(handlers::appstore_install),
        )
        .route(
            "/api/v1/app-store/install/{stack_id}/upgrade",
            post(handlers::appstore_upgrade),
        )
        .route("/api/v1/plugins", get(handlers::plugins_list))
        .route("/api/v1/plugins/inspect", post(handlers::plugin_inspect))
        .route(
            "/api/v1/plugins/install",
            post(handlers::plugin_install)
                .layer(axum::extract::DefaultBodyLimit::max(48 * 1024 * 1024)),
        )
        .route(
            "/api/v1/plugins/{id}/upgrade",
            post(handlers::plugin_upgrade)
                .layer(axum::extract::DefaultBodyLimit::max(48 * 1024 * 1024)),
        )
        .route("/api/v1/plugins/{id}/enable", post(handlers::plugin_enable))
        .route(
            "/api/v1/plugins/{id}/disable",
            post(handlers::plugin_disable),
        )
        .route("/api/v1/plugins/{id}/reload", post(handlers::plugin_reload))
        .route(
            "/api/v1/plugins/{id}/permissions",
            patch(handlers::plugin_permissions_update),
        )
        .route("/api/v1/plugins/{id}/rpc", post(handlers::plugin_rpc))
        .route(
            "/api/v1/plugins/{id}/ui-ticket",
            post(handlers::plugin_ui_ticket),
        )
        .route(
            "/api/v1/plugins/{id}",
            axum::routing::delete(handlers::plugin_uninstall),
        )
        .route(
            "/plugin-ui/{plugin_id}/{version}/{*path}",
            get(handlers::plugin_ui_file),
        )
        .route("/api/v1/system/info", get(handlers::system_info))
        .route("/api/v1/system/ops-info", get(handlers::system_ops_info))
        .route(
            "/api/v1/system/upgrade-info",
            get(handlers::system_upgrade_info),
        )
        .route(
            "/api/v1/system/backup/export",
            post(handlers::system_backup_export),
        )
        .route(
            "/api/v1/settings",
            get(handlers::settings_get).patch(handlers::settings_update),
        )
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            idempotency::idempotency_middleware,
        ))
        .layer(middleware::from_fn(security_headers))
        .fallback(static_handler)
        .with_state(state.clone());
    let app = Router::new()
        .fallback_service(app)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_entrance_middleware,
        ));

    let listener = match TcpListener::bind(&bind).await {
        Ok(l) => l,
        Err(e) => {
            error!("failed to bind {bind}: {e}");
            std::process::exit(1);
        }
    };
    info!("rspanel-server listening on http://{bind}");
    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
    {
        error!("server error: {e}");
    }
}

async fn openapi() -> Json<serde_json::Value> {
    Json(openapi_document())
}

async fn security_entrance_middleware(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let entrance = state
        .security_entrance
        .read()
        .map(|v| v.clone())
        .unwrap_or_default();
    if entrance.is_empty() {
        return next.run(req).await;
    }
    let path = req.uri().path().to_string();
    if matches!(path.as_str(), "/healthz" | "/readyz") || path.starts_with("/assets/") {
        return next.run(req).await;
    }
    let prefix = format!("/{entrance}");
    if path == prefix {
        let query = req
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        let mut resp = StatusCode::PERMANENT_REDIRECT.into_response();
        if let Ok(v) = HeaderValue::from_str(&format!("{prefix}/{query}")) {
            resp.headers_mut().insert(header::LOCATION, v);
        }
        return resp;
    }
    let prefix_slash = format!("{prefix}/");
    if let Some(rest) = path.strip_prefix(&prefix_slash) {
        let new_path = format!("/{rest}");
        let new_pq = match req.uri().query() {
            Some(q) => format!("{new_path}?{q}"),
            None => new_path,
        };
        if let Ok(uri) = new_pq.parse() {
            *req.uri_mut() = uri;
        }
        return next.run(req).await;
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}

async fn security_headers(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let is_api = path.starts_with("/api/");
    let rid = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    if path.starts_with("/plugin-ui/") {
        // Plugin UI runs in a sandboxed same-origin-hosted iframe with strict
        // per-response CSP set by the handler; never deny same-origin framing here.
        h.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
        h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    } else {
        h.insert("x-frame-options", HeaderValue::from_static("DENY"));
        h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
        h.insert(
            "content-security-policy",
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws: wss:; frame-ancestors 'none'",
            ),
        );
    }
    if is_api {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if let Ok(v) = HeaderValue::from_str(&rid) {
        h.insert("x-request-id", v);
    }
    res
}

async fn static_handler(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let raw = uri.path().trim_start_matches('/');
    if raw.starts_with("api/") || raw == "api" {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"code":"not_found","detail":"API route not found"})),
        )
            .into_response();
    }
    let path = if raw.is_empty() { "index.html" } else { raw };
    let file = Assets::get(path).or_else(|| {
        if !path.contains('.') {
            Assets::get("index.html")
        } else {
            None
        }
    });
    match file {
        Some(content) => {
            let is_index = path == "index.html" || !path.contains('.');
            let mime = mime_guess::from_path(path)
                .first_or_octet_stream()
                .to_string();
            let cache = if is_index {
                "no-cache"
            } else {
                "public, max-age=31536000, immutable"
            };
            let body = if is_index {
                let entrance = state
                    .security_entrance
                    .read()
                    .map(|v| v.clone())
                    .unwrap_or_default();
                let base = if entrance.is_empty() {
                    String::new()
                } else {
                    format!("/{entrance}")
                };
                let text =
                    String::from_utf8_lossy(&content.data).replace("__RSPANEL_BASE__", &base);
                axum::body::Body::from(text)
            } else {
                axum::body::Body::from(content.data.into_owned())
            };
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, cache.to_string()),
                ],
                body,
            )
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}
