//! RsPanel privileged agent: local Unix socket JSON-RPC server.
mod logs;
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State as AxumState};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::serve::IncomingStream;
use axum::{Json, Router};
use rspanel_core::config::{AgentConfig, load_agent_config};
use rspanel_core::ids::now_ms;
use rspanel_host as host;
use rspanel_proto::*;
use rspanel_terminal::Terminal;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tracing::{error, info};

struct AppState {
    config: AgentConfig,
    host_id: String,
    host_collector: Mutex<host::HostCollector>,
    history: Mutex<VecDeque<HostOverview>>,
    terminals: tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<Terminal>>>>,
    uploads: Mutex<HashMap<String, rspanel_fs::UploadHandle>>,
    operations_lock: tokio::sync::Mutex<()>,
    runtime_dir: PathBuf,
    operations_dir: PathBuf,
    boot_id: String,
    allowed_uid: u32,
    socket_gid: u32,
}

type SharedState = Arc<AppState>;

#[derive(Debug, Clone, Copy)]
struct UdsPeerCred {
    uid: Option<u32>,
}

impl Connected<IncomingStream<'_, UnixListener>> for UdsPeerCred {
    fn connect_info(stream: IncomingStream<'_, UnixListener>) -> Self {
        match stream.io().peer_cred() {
            Ok(cred) => Self {
                uid: Some(cred.uid()),
            },
            Err(_) => Self { uid: None },
        }
    }
}

async fn peer_cred_middleware(
    AxumState(state): AxumState<SharedState>,
    req: Request,
    next: Next,
) -> Response {
    let peer_uid = req
        .extensions()
        .get::<ConnectInfo<UdsPeerCred>>()
        .and_then(|ci| ci.0.uid);
    match peer_uid {
        Some(uid) if uid == state.allowed_uid || uid == 0 => next.run(req).await,
        _ => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "forbidden", "code": "peer_uid_not_allowed"})),
        )
            .into_response(),
    }
}

fn init_tracing(config: &AgentConfig) {
    use tracing_subscriber::prelude::*;
    let level = config.log.level.clone();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
    let stderr_layer = tracing_subscriber::fmt::layer()
        .compact()
        .with_target(false)
        .with_writer(std::io::stderr);
    let store = if config.log.file_enabled {
        match rspanel_core::logging::LogStore::new(
            &config.log.dir,
            "agent",
            config.log.max_size_mb.max(1) * 1024 * 1024,
            config.log.retention_days,
            config.log.archive_max_mb * 1024 * 1024,
        ) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("agent file logging disabled ({}): {e}", config.log.dir);
                None
            }
        }
    } else {
        None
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

fn parse_args() -> PathBuf {
    let mut args = std::env::args().skip(1);
    let mut config = PathBuf::from("/etc/rspanel/agent.toml");
    while let Some(a) = args.next() {
        if a == "--config"
            && let Some(v) = args.next()
        {
            config = PathBuf::from(v);
        }
    }
    config
}

fn lookup_uid(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in text.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 3 && parts[0] == name {
            return parts[2].parse().ok();
        }
    }
    None
}

fn lookup_gid_for_uid(uid: u32) -> u32 {
    let Ok(text) = std::fs::read_to_string("/etc/passwd") else {
        return 0;
    };
    for line in text.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 4
            && parts[2].parse::<u32>().ok() == Some(uid)
            && let Ok(gid) = parts[3].parse::<u32>()
        {
            return gid;
        }
    }
    0
}

fn ensure_nginx_logrotate() {
    let content = "/var/log/nginx/rspanel-*.log /usr/local/openresty/nginx/logs/rspanel-*.log {\n    daily\n    rotate 14\n    compress\n    delaycompress\n    missingok\n    notifempty\n    sharedscripts\n    postrotate\n        systemctl reload nginx >/dev/null 2>&1 || systemctl reload openresty >/dev/null 2>&1 || true\n    endscript\n}\n";
    let path = Path::new("/etc/logrotate.d/rspanel-nginx");
    if std::fs::read_to_string(path).ok().as_deref() == Some(content) {
        return;
    }
    if std::fs::create_dir_all("/etc/logrotate.d").is_ok() && std::fs::write(path, content).is_ok()
    {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644));
    }
}

fn sites_managed_dir(state: &AppState) -> String {
    let configured = state.config.sites.managed_include_dir.trim();
    if !configured.is_empty() {
        return configured.to_string();
    }
    let servers = rspanel_sites::detect_servers(None);
    servers
        .iter()
        .find(|s| s.installed)
        .and_then(|s| s.managed_include_dir.clone())
        .unwrap_or_else(|| "/etc/nginx/conf.d".to_string())
}

fn runtime_dir_for(socket: &Path) -> PathBuf {
    socket
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/run/rspanel"))
}

#[tokio::main]
async fn main() {
    let config_path = parse_args();
    let config = match load_agent_config(&config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("failed to load agent config {}: {e}", config_path.display());
            std::process::exit(1);
        }
    };
    init_tracing(&config);

    let runtime_dir = runtime_dir_for(Path::new(&config.socket.path));
    let operations_dir = runtime_dir.join("operations");
    let _ = std::fs::create_dir_all(&runtime_dir);
    let _ = std::fs::create_dir_all(&operations_dir);
    let _ = std::fs::set_permissions(&operations_dir, std::fs::Permissions::from_mode(0o700));

    let allowed_uid = if config.socket.allowed_uid == 0 {
        match lookup_uid("rspanel") {
            Some(uid) => uid,
            None => {
                error!(
                    "allowed_uid=0 but system user 'rspanel' does not exist; set socket.allowed_uid explicitly"
                );
                std::process::exit(1);
            }
        }
    } else {
        config.socket.allowed_uid
    };
    info!(allowed_uid, socket = %config.socket.path, host_id = %config.host.host_id, "starting rspanel-agent");

    let host_id = config.host.host_id.clone();
    let socket_gid = lookup_gid_for_uid(allowed_uid);
    let boot_id = uuid::Uuid::now_v7().to_string();
    let state: SharedState = Arc::new(AppState {
        config: config.clone(),
        host_id,
        host_collector: Mutex::new(host::HostCollector::new()),
        history: Mutex::new(VecDeque::new()),
        terminals: tokio::sync::Mutex::new(HashMap::new()),
        uploads: Mutex::new(HashMap::new()),
        operations_lock: tokio::sync::Mutex::new(()),
        runtime_dir: runtime_dir.clone(),
        operations_dir,
        boot_id,
        allowed_uid,
        socket_gid,
    });

    // Recover any expired SSH confirmation transactions left from a previous process.
    match tokio::task::spawn_blocking(rspanel_security::recover_pending).await {
        Ok(results) => {
            for r in results {
                tracing::warn!(result = %r, "expired SSH change rolled back on startup");
            }
        }
        Err(e) => tracing::error!("ssh pending recovery task failed: {e}"),
    }
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            let results = match tokio::task::spawn_blocking(rspanel_security::recover_pending).await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::error!("ssh pending recovery task failed: {e}");
                    Vec::new()
                }
            };
            for r in results {
                tracing::warn!(result = %r, "expired SSH confirmation window rolled back");
            }
        }
    });

    // Background sampling for host metrics history.
    let sampler_state = state.clone();
    let interval = config.host.metric_sample_interval_ms.clamp(300, 30_000);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(interval));
        loop {
            tick.tick().await;
            let snap = {
                let mut c = sampler_state.host_collector.lock().unwrap();
                c.collect(&sampler_state.host_id)
            };
            if let Ok(snap) = snap {
                let mut h = sampler_state.history.lock().unwrap();
                h.push_back(snap);
                while h.len() > 300 {
                    h.pop_front();
                }
            }
        }
    });

    let socket_path = PathBuf::from(&config.socket.path);
    if socket_path.exists() {
        if UnixStream::connect(&socket_path).await.is_ok() {
            error!(
                "another agent is already listening on {}",
                socket_path.display()
            );
            std::process::exit(1);
        }
        let _ = std::fs::remove_file(&socket_path);
    }
    let listener = match UnixListener::bind(&socket_path) {
        Ok(l) => l,
        Err(e) => {
            error!("failed to bind {}: {e}", socket_path.display());
            std::process::exit(1);
        }
    };
    let _ = std::os::unix::fs::chown(&socket_path, Some(0), Some(socket_gid));
    let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o660));

    let app = Router::new()
        .route("/health/v1", get(health_handler))
        .route("/rpc/v1", axum::routing::post(rpc_handler))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            peer_cred_middleware,
        ))
        .with_state(state.clone());

    let shutdown = async move {
        let _ = tokio::signal::ctrl_c().await;
        info!("shutting down rspanel-agent");
        let _ = std::fs::remove_file(&socket_path);
    };
    if let Err(e) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<UdsPeerCred>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    {
        error!("agent server error: {e}");
    }
}

async fn health_handler(
    axum::extract::State(state): axum::extract::State<SharedState>,
) -> Json<AgentHealth> {
    let caps = json!({
        "systemd": host::command_exists("systemctl"),
        "pkg": rspanel_pkg::detect(),
        "sites": rspanel_sites::detect_servers(if state.config.sites.managed_include_dir.trim().is_empty() { None } else { Some(&state.config.sites.managed_include_dir) }),
        "components": {
            "nginx": rspanel_pkg::component_status("nginx").ok(),
            "docker": rspanel_container::status(&state.host_id),
            "fail2ban": rspanel_pkg::component_status("fail2ban").ok()
        },
        "databases": rspanel_database::capabilities(),
        "container": rspanel_container::status(&state.host_id),
        "firewall": rspanel_security::firewall(),
        "methods": {
            "host": 1, "files": 1, "terminal": 1, "pkg": 1, "components": 1, "sites": 1, "databases": 1, "containers": 1, "stacks": 1, "security": 1, "logs": 1
        }
    });
    Json(AgentHealth {
        protocol: "v1".into(),
        protocol_version: "1.0.0".into(),
        agent_version: env!("CARGO_PKG_VERSION").into(),
        build: format!("{} {}", env!("CARGO_PKG_VERSION"), env!("CARGO_PKG_NAME")),
        host_id: state.host_id.clone(),
        boot_id: state.boot_id.clone(),
        os: host::os_info_json(),
        arch: std::env::consts::ARCH.into(),
        min_server_version: "0.1.0".into(),
        max_server_version: "0.2.x".into(),
        capabilities: caps,
    })
}

async fn rpc_handler(
    axum::extract::State(state): axum::extract::State<SharedState>,
    Json(req): Json<RpcRequest>,
) -> Json<RpcResponse> {
    Json(dispatch(state, req).await)
}

fn rpc_error(id: &str, code: i32, err_code: &str, msg: &str) -> RpcResponse {
    RpcResponse::err(id, code, err_code, msg, None)
}

fn valid_operation_id(op: &str) -> bool {
    !op.is_empty()
        && op.len() <= 128
        && op
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn valid_fencing_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

fn params_hash(params: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(params).unwrap_or_default());
    format!("sha256:{}", hex::encode(h.finalize()))
}

fn op_path(dir: &Path, operation_id: &str) -> Option<PathBuf> {
    if !valid_operation_id(operation_id) {
        return None;
    }
    Some(dir.join(format!("{operation_id}.json")))
}

fn op_read(dir: &Path, operation_id: &str) -> Option<Value> {
    let path = op_path(dir, operation_id)?;
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&text).ok()
}

fn op_write(dir: &Path, operation_id: &str, doc: &Value) -> Result<(), std::io::Error> {
    let Some(path) = op_path(dir, operation_id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid operation_id",
        ));
    };
    let tmp = dir.join(format!(".{operation_id}.{}.tmp", uuid::Uuid::now_v7()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(doc).unwrap_or_default())?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

#[derive(Clone)]
struct ActiveOp {
    operation_id: String,
    fencing_token: String,
    created_at: i64,
}

enum OpPrepare {
    Execute(ActiveOp),
    ReplayOk(Value),
    ReplayErr(i32, String, String),
    Reject(RpcResponse),
}

fn prepare_operation(
    state: &AppState,
    id: &str,
    meta: &RpcMeta,
    method: &str,
    params: &Value,
) -> OpPrepare {
    prepare_operation_in(&state.operations_dir, id, meta, method, params)
}

fn prepare_operation_in(
    dir: &Path,
    id: &str,
    meta: &RpcMeta,
    method: &str,
    params: &Value,
) -> OpPrepare {
    let Some(op) = meta.operation_id.as_deref() else {
        return OpPrepare::Execute(ActiveOp {
            operation_id: String::new(),
            fencing_token: String::new(),
            created_at: now_ms(),
        });
    };
    if !valid_operation_id(op) {
        return OpPrepare::Reject(rpc_error(
            id,
            -32602,
            "invalid_argument",
            "invalid operation_id",
        ));
    }
    let Some(fence) = meta.fencing_token.as_deref() else {
        return OpPrepare::Reject(rpc_error(
            id,
            -32602,
            "invalid_argument",
            "missing fencing_token for mutating operation",
        ));
    };
    if !valid_fencing_token(fence) {
        return OpPrepare::Reject(rpc_error(
            id,
            -32602,
            "invalid_argument",
            "invalid fencing_token",
        ));
    }
    let hash = params_hash(params);
    let now = now_ms();
    if let Some(existing) = op_read(dir, op) {
        let ex_method = existing.get("method").and_then(Value::as_str).unwrap_or("");
        let ex_hash = existing
            .get("params_hash")
            .and_then(Value::as_str)
            .unwrap_or("");
        let ex_state = existing.get("state").and_then(Value::as_str).unwrap_or("");
        if ex_method != method || (!ex_hash.is_empty() && ex_hash != hash) {
            return OpPrepare::Reject(rpc_error(
                id,
                -32009,
                "operation_conflict",
                "operation_id already used with a different method or parameters",
            ));
        }
        let old_fence = existing
            .get("fencing_token")
            .and_then(Value::as_str)
            .unwrap_or("");
        if fence < old_fence {
            return OpPrepare::Reject(rpc_error(
                id,
                -32009,
                "stale_operation",
                "fencing_token is older than the recorded operation",
            ));
        }
        match ex_state {
            "succeeded" => {
                if fence == old_fence {
                    return OpPrepare::ReplayOk(
                        existing.get("result").cloned().unwrap_or(Value::Null),
                    );
                }
                return OpPrepare::Reject(rpc_error(
                    id,
                    -32009,
                    "operation_conflict",
                    "operation_id already completed with an older fencing_token",
                ));
            }
            "failed" => {
                if fence != old_fence {
                    return OpPrepare::Reject(rpc_error(
                        id,
                        -32009,
                        "operation_conflict",
                        "operation_id already completed with an older fencing_token",
                    ));
                }
                let code = existing
                    .get("error_code")
                    .and_then(Value::as_str)
                    .unwrap_or("operation_failed")
                    .to_string();
                let msg = existing
                    .get("error_message")
                    .and_then(Value::as_str)
                    .unwrap_or("operation failed")
                    .to_string();
                let rpc_code = existing
                    .get("error_rpc_code")
                    .and_then(Value::as_i64)
                    .unwrap_or(-32000) as i32;
                return OpPrepare::ReplayErr(rpc_code, code, msg);
            }
            "started" => {
                if fence <= old_fence {
                    return OpPrepare::Reject(rpc_error(
                        id,
                        -32009,
                        "stale_operation",
                        "fencing_token is not newer than the in-flight operation",
                    ));
                }
            }
            _ => {
                if fence <= old_fence {
                    return OpPrepare::Reject(rpc_error(
                        id,
                        -32009,
                        "stale_operation",
                        "fencing_token is not newer than the recorded operation",
                    ));
                }
            }
        }
    }
    let created_at = op_read(dir, op)
        .and_then(|v| v.get("created_at").and_then(Value::as_i64))
        .unwrap_or(now);
    let doc = json!({
        "operation_id": op,
        "job_id": meta.job_id,
        "host_id": meta.host_id,
        "fencing_token": fence,
        "method": method,
        "params_hash": hash,
        "state": "started",
        "created_at": created_at,
        "started_at": now,
        "updated_at": now,
        "deadline": now + 1_800_000,
        "result": null
    });
    if let Err(e) = op_write(dir, op, &doc) {
        return OpPrepare::Reject(rpc_error(
            id,
            -32603,
            "internal",
            &format!("failed to persist operation record: {e}"),
        ));
    }
    OpPrepare::Execute(ActiveOp {
        operation_id: op.to_string(),
        fencing_token: fence.to_string(),
        created_at,
    })
}

struct OpFinish<'a> {
    method: &'a str,
    state_name: &'a str,
    result: Option<&'a Value>,
    error_rpc_code: Option<i32>,
    error_code: Option<&'a str>,
    error_message: Option<&'a str>,
}

fn finish_operation(state: &AppState, active: &ActiveOp, finish: OpFinish<'_>) -> bool {
    finish_operation_in(&state.operations_dir, active, finish)
}

fn finish_operation_in(dir: &Path, active: &ActiveOp, finish: OpFinish<'_>) -> bool {
    if active.operation_id.is_empty() {
        return true;
    }
    let existing = op_read(dir, &active.operation_id);
    if let Some(ex) = &existing {
        let current_fence = ex
            .get("fencing_token")
            .and_then(Value::as_str)
            .unwrap_or("");
        if current_fence != active.fencing_token {
            // A newer fencing token took over; never overwrite its state.
            return false;
        }
    }
    let now = now_ms();
    let mut doc = existing.unwrap_or_else(|| {
        json!({
            "operation_id": active.operation_id,
            "method": finish.method,
            "fencing_token": active.fencing_token,
            "created_at": active.created_at
        })
    });
    if let Some(obj) = doc.as_object_mut() {
        obj.insert("operation_id".into(), json!(active.operation_id));
        obj.insert("method".into(), json!(finish.method));
        obj.insert("fencing_token".into(), json!(active.fencing_token));
        obj.insert("state".into(), json!(finish.state_name));
        obj.insert("created_at".into(), json!(active.created_at));
        obj.insert("updated_at".into(), json!(now));
        obj.insert("finished_at".into(), json!(now));
        obj.insert("result".into(), json!(finish.result));
        obj.insert("error_rpc_code".into(), json!(finish.error_rpc_code));
        obj.insert("error_code".into(), json!(finish.error_code));
        obj.insert("error_message".into(), json!(finish.error_message));
    }
    let _ = op_write(dir, &active.operation_id, &doc);
    true
}

fn mutating_method(m: &str) -> bool {
    matches!(
        m,
        "host.process.kill"
            | "host.service.action"
            | "host.timezone.set"
            | "host.journal.vacuum"
            | "host.docker.prune"
            | "files.write"
            | "files.mkdir"
            | "files.rename"
            | "files.remove"
            | "files.chmod"
            | "files.archive"
            | "files.extract"
            | "files.upload.begin"
            | "files.upload.chunk"
            | "files.upload.finish"
            | "files.upload.abort"
            | "terminal.open"
            | "terminal.close"
            | "sites.apply"
            | "sites.remove"
            | "sites.cert_upload"
            | "sites.cert_delete"
            | "sites.cert_issue"
            | "containers.action"
            | "containers.pull"
            | "containers.remove"
            | "containers.images.remove"
            | "containers.images.prune"
            | "containers.networks.create"
            | "containers.networks.remove"
            | "containers.volumes.create"
            | "containers.volumes.remove"
            | "containers.daemon_config.apply"
            | "containers.registry_login"
            | "containers.registry_logout"
            | "containers.stacks.apply"
            | "containers.stacks.up"
            | "containers.stacks.down"
            | "containers.stacks.restart"
            | "containers.stacks.remove"
            | "components.install"
            | "databases.install"
            | "databases.instance_action"
            | "databases.create_database"
            | "databases.drop_database"
            | "databases.create_user"
            | "databases.drop_user"
            | "databases.grant"
            | "databases.change_password"
            | "logs.panel.prune"
            | "logs.site.prune"
            | "security.firewall.apply"
            | "security.firewall.set_enabled"
            | "security.ssh.apply"
            | "security.ssh.confirm"
            | "security.fail2ban.jail_set"
            | "security.fail2ban.unban"
    )
}

async fn dispatch(state: SharedState, req: RpcRequest) -> RpcResponse {
    let id = req.id.clone();
    if req.method.is_empty() {
        return rpc_error(&id, -32600, "invalid_argument", "missing method");
    }
    if let Some(meta) = &req.meta
        && meta.host_id != state.host_id
    {
        return rpc_error(
            &id,
            -32003,
            "host_mismatch",
            "request host_id does not match agent identity",
        );
    }
    let params = req.params.clone();
    let mutating = mutating_method(&req.method);
    let active = if mutating {
        if let Some(meta) = &req.meta {
            let _guard = state.operations_lock.lock().await;
            match prepare_operation(&state, &id, meta, &req.method, &params) {
                OpPrepare::Execute(a) => Some(a),
                OpPrepare::ReplayOk(v) => return RpcResponse::ok(&id, v),
                OpPrepare::ReplayErr(code, err_code, msg) => {
                    return rpc_error(&id, code, &err_code, &msg);
                }
                OpPrepare::Reject(resp) => return resp,
            }
        } else {
            None
        }
    } else {
        None
    };
    match dispatch_inner(&state, &req.method, params).await {
        Ok(result) => {
            if let Some(active) = active {
                let _guard = state.operations_lock.lock().await;
                let ok = finish_operation(
                    &state,
                    &active,
                    OpFinish {
                        method: &req.method,
                        state_name: "succeeded",
                        result: Some(&result),
                        error_rpc_code: None,
                        error_code: None,
                        error_message: None,
                    },
                );
                if !ok {
                    return rpc_error(
                        &id,
                        -32009,
                        "stale_operation",
                        "fencing_token superseded before completion",
                    );
                }
            }
            RpcResponse::ok(&id, result)
        }
        Err((code, err_code, msg)) => {
            if let Some(active) = active {
                let _guard = state.operations_lock.lock().await;
                let err_result = json!({"code": err_code, "message": msg});
                let ok = finish_operation(
                    &state,
                    &active,
                    OpFinish {
                        method: &req.method,
                        state_name: "failed",
                        result: Some(&err_result),
                        error_rpc_code: Some(code),
                        error_code: Some(&err_code),
                        error_message: Some(&msg),
                    },
                );
                if !ok {
                    return rpc_error(
                        &id,
                        -32009,
                        "stale_operation",
                        "fencing_token superseded before completion",
                    );
                }
            }
            rpc_error(&id, code, &err_code, &msg)
        }
    }
}

type RpcResult = Result<Value, (i32, String, String)>;

fn invalid(msg: impl Into<String>) -> (i32, String, String) {
    (-32602, "invalid_argument".into(), msg.into())
}
fn internal(msg: impl Into<String>) -> (i32, String, String) {
    (-32603, "internal".into(), msg.into())
}
fn fs_err(e: rspanel_fs::FsError) -> (i32, String, String) {
    match e {
        rspanel_fs::FsError::Invalid(m) => (-32602, "invalid_argument".into(), m),
        rspanel_fs::FsError::NotFound(m) => (-32004, "not_found".into(), m),
        rspanel_fs::FsError::AlreadyExists(m) => (-32009, "already_exists".into(), m),
        rspanel_fs::FsError::PermissionDenied(m) => (-32003, "permission_denied".into(), m),
        rspanel_fs::FsError::Conflict { expected, actual } => (
            -32009,
            "file_changed".into(),
            format!("expected etag {expected}, actual {actual}"),
        ),
        rspanel_fs::FsError::Io(e) => (-32000, "permission_denied".into(), e.to_string()),
    }
}
fn host_err(e: host::HostError) -> (i32, String, String) {
    match e {
        host::HostError::Invalid(m) => (-32602, "invalid_argument".into(), m),
        host::HostError::Command(m) => (-32000, "operation_failed".into(), m),
        host::HostError::Io(e) => (-32000, "internal".into(), e.to_string()),
    }
}
fn pkg_err(e: rspanel_pkg::PkgError) -> (i32, String, String) {
    match e {
        rspanel_pkg::PkgError::Unsupported => (
            -32012,
            "dependency_missing".into(),
            "no supported package manager available".into(),
        ),
        rspanel_pkg::PkgError::UnknownComponent(m) => (-32602, "invalid_argument".into(), m),
        rspanel_pkg::PkgError::NotAvailable(m) => (-32012, "dependency_missing".into(), m),
        rspanel_pkg::PkgError::InvalidName(m) => (-32602, "invalid_argument".into(), m),
        rspanel_pkg::PkgError::Command(m) => (-32000, "operation_failed".into(), m),
        rspanel_pkg::PkgError::Io(e) => (-32000, "operation_failed".into(), e.to_string()),
    }
}

fn sec_err(e: rspanel_security::SecurityError) -> (i32, String, String) {
    use rspanel_security::SecurityError as E;
    match e {
        E::Invalid(m) => (-32602, "invalid_argument".into(), m),
        E::NotSupported(m) => (-32012, "not_supported".into(), m),
        E::DependencyMissing(m) => (-32012, "dependency_missing".into(), m),
        E::Conflict(m) => (-32009, "conflict".into(), m),
        E::ConfigValidation(m) => (-32009, "config_validation_failed".into(), m),
        E::Confirmation(m) => (-32009, "confirmation_failed".into(), m),
        E::NotFound(m) => (-32004, "not_found".into(), m),
        E::ApplyFailedRolledBack(m) => (-32000, "apply_failed_rolled_back".into(), m),
        E::ReloadFailed(m) => (-32000, "reload_failed".into(), m),
        E::Command(m) => (-32000, "operation_failed".into(), m),
        E::Io(e) => (-32000, "operation_failed".into(), e.to_string()),
    }
}

fn db_err(e: rspanel_database::DbError) -> (i32, String, String) {
    use rspanel_database::DbError as E;
    match e {
        E::Unsupported(m) => (-32012, "not_supported".into(), m),
        E::Connection(m) => (-32000, "connection_failed".into(), m),
        E::DependencyMissing(m) => (-32012, "dependency_missing".into(), m),
        E::Validation(m) => (-32602, "invalid_argument".into(), m),
        E::Command(m) => (-32000, "operation_failed".into(), m),
        E::Io(e) => (-32000, "operation_failed".into(), e.to_string()),
    }
}

fn stack_err(e: rspanel_container::ContainerError) -> (i32, String, String) {
    use rspanel_container::ContainerError as E;
    match e {
        E::DependencyMissing(m) => (-32012, "dependency_missing".into(), m),
        E::Invalid(m) => (-32602, "invalid_argument".into(), m),
        E::Validation(m) => (-32009, "config_validation_failed".into(), m),
        E::NotFound(m) => (-32004, "not_found".into(), m),
        E::Conflict(m) => (-32009, "conflict".into(), m),
        E::ApplyFailedRolledBack(m) => (-32000, "apply_failed_rolled_back".into(), m),
        E::Command(m) => (-32000, "operation_failed".into(), m),
        E::Io(e) => (-32000, "operation_failed".into(), e.to_string()),
    }
}

fn sites_err(e: rspanel_sites::SitesError) -> (i32, String, String) {
    use rspanel_sites::SitesError as E;
    match e {
        E::DependencyMissing(m) => (-32012, "dependency_missing".into(), m),
        E::Validation(m) => (-32602, "invalid_argument".into(), m),
        E::ConfigTest(m) => (-32009, "config_validation_failed".into(), m),
        E::ApplyFailedRolledBack(m) => (-32000, "apply_failed_rolled_back".into(), m),
        E::Acme(m) => (-32000, "acme_failed".into(), m),
        E::Io(e) => (-32000, "operation_failed".into(), e.to_string()),
    }
}

fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, (i32, String, String)> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("missing string parameter '{key}'")))
}

async fn dispatch_inner(state: &SharedState, method: &str, params: Value) -> RpcResult {
    if let Some(res) = logs::handle(state, method, &params) {
        return res;
    }
    match method {
        "host.toolbox.info" => {
            let mut info = tokio::task::spawn_blocking(rspanel_host::toolbox::toolbox_info)
                .await
                .map_err(|e| internal(format!("toolbox info task failed: {e}")))?
                .map_err(host_err)?;
            if let Some(obj) = info.as_object_mut() {
                obj.insert("package_manager".into(), json!(rspanel_pkg::detect()));
            }
            Ok(info)
        }
        "host.timezone.set" => {
            let tz = str_param(&params, "timezone")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_host::toolbox::set_timezone(&tz))
                .await
                .map_err(|e| internal(format!("timezone set task failed: {e}")))?
                .map_err(host_err)
        }
        "host.journal.vacuum" => {
            let days = params
                .get("days")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| invalid("days must be 1..=365"))?;
            tokio::task::spawn_blocking(move || rspanel_host::toolbox::journal_vacuum(days))
                .await
                .map_err(|e| internal(format!("journal vacuum task failed: {e}")))?
                .map_err(host_err)
        }
        "host.docker.prune" => {
            let kind = str_param(&params, "kind")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_container::prune_docker(&kind))
                .await
                .map_err(|e| internal(format!("docker prune task failed: {e}")))?
                .map_err(stack_err)
        }
        "host.updates.check" => tokio::task::spawn_blocking(rspanel_host::toolbox::updates_check)
            .await
            .map_err(|e| internal(format!("updates check task failed: {e}")))?
            .map_err(host_err),
        "host.info" => Ok(json!({
            "host_id": state.host_id,
            "os": host::os_info_json(),
            "capabilities": {
                "systemd": host::command_exists("systemctl"),
                "pkg": rspanel_pkg::detect()
            }
        })),
        "host.metrics.snapshot" => {
            let snap = {
                state
                    .host_collector
                    .lock()
                    .unwrap()
                    .collect(&state.host_id)
                    .map_err(host_err)?
            };
            Ok(serde_json::to_value(snap).map_err(|e| internal(e.to_string()))?)
        }
        "host.metrics.range" => {
            let h = state.history.lock().unwrap();
            let items: Vec<Value> = h
                .iter()
                .map(|x| serde_json::to_value(x).unwrap_or(Value::Null))
                .collect();
            Ok(json!({ "snapshots": items }))
        }
        "host.process.list" => {
            let sort = params.get("sort").and_then(Value::as_str);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(100) as usize;
            let res = host::list_processes(sort, limit).map_err(host_err)?;
            Ok(serde_json::to_value(res).map_err(|e| internal(e.to_string()))?)
        }
        "host.process.kill" => {
            let pid = params
                .get("pid")
                .and_then(Value::as_i64)
                .ok_or_else(|| invalid("missing pid"))? as i32;
            let signal = params
                .get("signal")
                .and_then(Value::as_str)
                .unwrap_or("TERM");
            host::kill_process(pid, signal).map_err(host_err)?;
            Ok(json!({ "pid": pid, "signal": signal, "ok": true }))
        }
        "host.service.list" => {
            let res = host::list_services().map_err(host_err)?;
            Ok(serde_json::to_value(res).map_err(|e| internal(e.to_string()))?)
        }
        "host.service.action" => {
            let unit = str_param(&params, "unit")?;
            let action = str_param(&params, "action")?;
            let msg = host::service_action(unit, action).map_err(host_err)?;
            Ok(json!({ "unit": unit, "action": action, "message": msg }))
        }
        "host.service.logs" => {
            let unit = str_param(&params, "unit")?;
            let lines = params.get("lines").and_then(Value::as_u64).unwrap_or(200) as usize;
            let text = host::service_logs(unit, lines).map_err(host_err)?;
            Ok(json!({ "unit": unit, "text": text }))
        }
        "files.list" => {
            let path = str_param(&params, "path")?;
            let show_hidden = params
                .get("show_hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let sort = params.get("sort").and_then(Value::as_str);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(500) as usize;
            let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            let res =
                rspanel_fs::list_dir(path, show_hidden, sort, limit, offset).map_err(fs_err)?;
            Ok(serde_json::to_value(res).map_err(|e| internal(e.to_string()))?)
        }
        "files.stat" => {
            let path = str_param(&params, "path")?;
            let res = rspanel_fs::stat(path).map_err(fs_err)?;
            Ok(serde_json::to_value(res).map_err(|e| internal(e.to_string()))?)
        }
        "files.read" => {
            let path = str_param(&params, "path")?;
            let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let length = params
                .get("length")
                .and_then(Value::as_u64)
                .unwrap_or(2 * 1024 * 1024);
            let res = rspanel_fs::read_file(
                path,
                offset,
                length,
                state.config.files.max_edit_bytes.max(8 * 1024 * 1024),
            )
            .map_err(fs_err)?;
            Ok(serde_json::to_value(res).map_err(|e| internal(e.to_string()))?)
        }
        "files.write" => {
            let path = str_param(&params, "path")?;
            let b64 = str_param(&params, "content_base64")?;
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| invalid("invalid base64 content"))?;
            if bytes.len() as u64 > state.config.files.max_edit_bytes.max(8 * 1024 * 1024) {
                return Err(invalid("content exceeds edit size limit"));
            }
            let expected = params.get("expected_etag").and_then(Value::as_str);
            let res = rspanel_fs::write_file(path, &bytes, expected).map_err(fs_err)?;
            Ok(serde_json::to_value(res).map_err(|e| internal(e.to_string()))?)
        }
        "files.upload.begin" => {
            let path = str_param(&params, "path")?.to_string();
            let expected = params
                .get("expected_etag")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let handle = rspanel_fs::begin_upload(&path, expected.as_deref()).map_err(fs_err)?;
            let id = handle.id.clone();
            state.uploads.lock().unwrap().insert(id.clone(), handle);
            Ok(json!({
                "upload_id": id,
                "max_bytes": state.config.files.max_upload_bytes
            }))
        }
        "files.upload.chunk" => {
            let upload_id = str_param(&params, "upload_id")?.to_string();
            let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let content = str_param(&params, "content_base64")?;
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(content)
                .map_err(|_| invalid("invalid base64 chunk"))?;
            if bytes.len() > 1024 * 1024 {
                return Err(invalid("upload chunk too large (max 1 MiB)"));
            }
            let max_bytes = state.config.files.max_upload_bytes;
            let written = {
                let mut map = state.uploads.lock().unwrap();
                let handle = map.get_mut(&upload_id).ok_or_else(|| {
                    (
                        -32004,
                        "not_found".into(),
                        "upload session not found".into(),
                    )
                })?;
                rspanel_fs::upload_chunk(handle, offset, &bytes, max_bytes).map_err(fs_err)?
            };
            Ok(json!({"upload_id": upload_id, "received": written}))
        }
        "files.upload.finish" => {
            let upload_id = str_param(&params, "upload_id")?.to_string();
            let handle = state
                .uploads
                .lock()
                .unwrap()
                .remove(&upload_id)
                .ok_or_else(|| {
                    (
                        -32004,
                        "not_found".into(),
                        "upload session not found".into(),
                    )
                })?;
            let stat = rspanel_fs::finish_upload(handle, state.config.files.max_upload_bytes)
                .map_err(fs_err)?;
            Ok(serde_json::to_value(stat).map_err(|e| internal(e.to_string()))?)
        }
        "files.upload.abort" => {
            let upload_id = str_param(&params, "upload_id")?.to_string();
            if let Some(handle) = state.uploads.lock().unwrap().remove(&upload_id) {
                rspanel_fs::abort_upload(&handle);
            }
            Ok(json!({"upload_id": upload_id, "ok": true}))
        }
        "files.mkdir" => {
            let path = str_param(&params, "path")?;
            let parents = params
                .get("parents")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            rspanel_fs::mkdir(path, parents).map_err(fs_err)?;
            Ok(json!({ "path": path, "ok": true }))
        }
        "files.rename" => {
            let from = str_param(&params, "from")?;
            let to = str_param(&params, "to")?;
            rspanel_fs::rename(from, to).map_err(fs_err)?;
            Ok(json!({ "from": from, "to": to, "ok": true }))
        }
        "files.remove" => {
            let path = str_param(&params, "path")?;
            let recursive = params
                .get("recursive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let confirm = params.get("confirm_name").and_then(Value::as_str);
            rspanel_fs::remove(path, recursive, confirm).map_err(fs_err)?;
            Ok(json!({ "path": path, "ok": true }))
        }
        "files.chmod" => {
            let path = str_param(&params, "path")?;
            let mode = params.get("mode").and_then(Value::as_str).unwrap_or("0644");
            rspanel_fs::chmod(path, mode).map_err(fs_err)?;
            Ok(json!({ "path": path, "mode": mode, "ok": true }))
        }
        "files.archive" => {
            let paths: Vec<String> = params
                .get("paths")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let dest = str_param(&params, "destination")?;
            rspanel_fs::archive_tar_gz(&paths, dest).map_err(fs_err)?;
            Ok(json!({ "destination": dest, "ok": true }))
        }
        "files.extract" => {
            let archive = str_param(&params, "archive")?;
            let destination = str_param(&params, "destination")?;
            rspanel_fs::extract_tar_gz(archive, destination).map_err(fs_err)?;
            Ok(json!({ "destination": destination, "ok": true }))
        }
        "terminal.open" => {
            let cols = params.get("cols").and_then(Value::as_u64).unwrap_or(80);
            let rows = params.get("rows").and_then(Value::as_u64).unwrap_or(24);
            if !(2..=500).contains(&cols) || !(2..=500).contains(&rows) {
                return Err(invalid("terminal size out of range (2..=500)"));
            }
            let max_active = state.config.terminal.max_sessions_per_user.max(1) * 8;
            if state.terminals.lock().await.len() >= max_active as usize {
                return Err((
                    -32009,
                    "operation_conflict".into(),
                    "maximum active terminal sessions reached".into(),
                ));
            }
            let shell = params
                .get("shell")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let default_shell = if state.config.terminal.default_shell.is_empty() {
                None
            } else {
                Some(state.config.terminal.default_shell.as_str())
            };
            let cwd = params.get("cwd").and_then(Value::as_str);
            let term = if let Some(container_id) = params
                .get("container_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                if cwd.is_some() {
                    return Err(invalid("cwd is not supported for container exec"));
                }
                Terminal::spawn_docker_exec(
                    container_id,
                    shell.unwrap_or("/bin/sh"),
                    cols as u16,
                    rows as u16,
                )
            } else {
                Terminal::spawn_with_config(shell, default_shell, cwd, cols as u16, rows as u16)
            }
            .map_err(|e| match e {
                rspanel_terminal::TerminalError::Invalid(m) => {
                    (-32602, "invalid_argument".into(), m)
                }
                rspanel_terminal::TerminalError::NotFound(m) => (-32004, "not_found".into(), m),
                other => (-32000, "operation_failed".into(), other.to_string()),
            })?;
            let stream_id = uuid::Uuid::now_v7().to_string();
            let sock_path = state.runtime_dir.join(format!("term-{stream_id}.sock"));
            let _ = std::fs::remove_file(&sock_path);
            let listener = UnixListener::bind(&sock_path).map_err(|e| internal(e.to_string()))?;
            let _ = std::os::unix::fs::chown(&sock_path, Some(0), Some(state.socket_gid));
            let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o660));
            let term_arc = Arc::new(tokio::sync::Mutex::new(term));
            state
                .terminals
                .lock()
                .await
                .insert(stream_id.clone(), term_arc.clone());
            let idle_ms =
                (state.config.terminal.idle_timeout_minutes as i64).saturating_mul(60_000);
            let max_ms = (state.config.terminal.max_session_hours as i64).saturating_mul(3_600_000);
            // Accept exactly one bridge connection (server) in background.
            let st = state.clone();
            let sid = stream_id.clone();
            let sp = sock_path.clone();
            let tarc = term_arc.clone();
            tokio::spawn(async move {
                if let Ok(Ok((stream, _))) =
                    tokio::time::timeout(Duration::from_secs(60), listener.accept()).await
                {
                    let _ = bridge_terminal(stream, tarc.clone(), idle_ms, max_ms).await;
                }
                let _ = std::fs::remove_file(&sp);
                let mut t = tarc.lock().await;
                t.kill();
                st.terminals.lock().await.remove(&sid);
            });
            Ok(
                json!({ "stream_id": stream_id, "socket_path": sock_path.to_string_lossy(), "cols": cols, "rows": rows }),
            )
        }
        "terminal.close" => {
            let stream_id = str_param(&params, "stream_id")?.to_string();
            if let Some(t) = state.terminals.lock().await.remove(&stream_id) {
                t.lock().await.kill();
            }
            let _ = std::fs::remove_file(state.runtime_dir.join(format!("term-{stream_id}.sock")));
            Ok(json!({ "stream_id": stream_id, "ok": true }))
        }
        "pkg.info" => {
            Ok(serde_json::to_value(rspanel_pkg::detect()).map_err(|e| internal(e.to_string()))?)
        }
        "pkg.install" | "pkg.remove" => Err((
            -32013,
            "not_supported".into(),
            "package mutation via pkg.* is reserved for M2 modules".into(),
        )),
        "pkg.list_installed" => {
            let out = rspanel_pkg::list_installed()
                .map_err(|e| (-32000, "operation_failed".into(), e.to_string()))?;
            Ok(json!({ "raw": out }))
        }
        "components.status" => {
            let nginx = rspanel_pkg::component_status("nginx").map_err(pkg_err)?;
            let fail2ban = rspanel_pkg::component_status("fail2ban").map_err(pkg_err)?;
            let docker = rspanel_container::status(&state.host_id);
            Ok(json!({
                "items": [
                    {
                        "id": "nginx",
                        "name": nginx.name,
                        "installed": nginx.installed,
                        "running": nginx.running,
                        "version": nginx.version,
                        "service": nginx.service,
                        "managed_include_dir": sites_managed_dir(state),
                        "message": nginx.message
                    },
                    {
                        "id": "docker",
                        "name": "Docker",
                        "installed": docker.installed,
                        "running": docker.running,
                        "version": docker.version,
                        "service": "docker",
                        "compose_available": docker.compose_available,
                        "message": docker.message
                    },
                    {
                        "id": "fail2ban",
                        "name": fail2ban.name,
                        "installed": fail2ban.installed,
                        "running": fail2ban.running,
                        "version": fail2ban.version,
                        "service": fail2ban.service,
                        "message": fail2ban.message
                    }
                ]
            }))
        }
        "components.install" => {
            let component = str_param(&params, "component")?.to_string();
            if !rspanel_pkg::valid_component(&component) {
                return Err((
                    -32602,
                    "invalid_argument".into(),
                    format!("unsupported component: {component}"),
                ));
            }
            let result =
                tokio::task::spawn_blocking(move || rspanel_pkg::ensure_component(&component))
                    .await
                    .map_err(|e| internal(format!("install task failed: {e}")))?
                    .map_err(pkg_err)?;
            Ok(serde_json::to_value(result).map_err(|e| internal(e.to_string()))?)
        }
        "sites.list_servers" => Ok(
            json!({ "servers": rspanel_sites::detect_servers(Some(&state.config.sites.managed_include_dir)) }),
        ),
        "sites.apply" => {
            let spec: rspanel_sites::SiteSpec =
                serde_json::from_value(params.get("site").cloned().unwrap_or(Value::Null))
                    .map_err(|e| invalid(e.to_string()))?;
            let version = params.get("version").and_then(Value::as_i64).unwrap_or(0);
            let dir = sites_managed_dir(state);
            let backup_dir = state.config.sites.backup_dir.clone();
            let cert_dir = state.config.sites.cert_dir.clone();
            let acme_root = state.config.sites.acme_root.clone();
            let res = rspanel_sites::apply_versioned_paths(
                &spec,
                &dir,
                true,
                Some(std::path::Path::new(&backup_dir)),
                &cert_dir,
                &acme_root,
                version,
            )
            .map_err(sites_err)?;
            ensure_nginx_logrotate();
            Ok(serde_json::to_value(res).map_err(|e| internal(e.to_string()))?)
        }
        "sites.status" => {
            let dir = sites_managed_dir(state);
            let names: Vec<String> = params
                .get("names")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let items: Vec<rspanel_sites::SiteStatusInfo> = names
                .iter()
                .map(|n| rspanel_sites::status(n, &dir))
                .collect();
            Ok(json!({ "items": items }))
        }
        "sites.health_check" => {
            let domains: Vec<String> = params
                .get("domains")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let listen_port = params
                .get("listen_port")
                .and_then(Value::as_u64)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0);
            let ssl_enabled = params
                .get("ssl_enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            tokio::task::spawn_blocking(move || {
                rspanel_sites::health::probe_site(&domains, listen_port, ssl_enabled)
            })
            .await
            .map_err(|e| internal(format!("site health task failed: {e}")))?
            .map_err(sites_err)
        }
        "sites.remove" => {
            let name = str_param(&params, "name")?;
            rspanel_sites::remove_site(name, &sites_managed_dir(state)).map_err(sites_err)?;
            Ok(json!({ "name": name, "ok": true }))
        }
        "sites.cert_upload" => {
            let cert_id = str_param(&params, "cert_id")?.to_string();
            let cert_pem = str_param(&params, "cert_pem")?.to_string();
            let key_pem = str_param(&params, "key_pem")?.to_string();
            let cert_dir = state.config.sites.cert_dir.clone();
            let info = tokio::task::spawn_blocking(move || {
                rspanel_sites::upload_certificate(&cert_dir, &cert_id, &cert_pem, &key_pem)
            })
            .await
            .map_err(|e| internal(format!("certificate upload task failed: {e}")))?
            .map_err(sites_err)?;
            Ok(serde_json::to_value(info).map_err(|e| internal(e.to_string()))?)
        }
        "sites.cert_issue" => {
            let cert_id = str_param(&params, "cert_id")?.to_string();
            let domains: Vec<String> = params
                .get("domains")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .ok_or_else(|| invalid("missing domains array"))?;
            let email = str_param(&params, "email")?.to_string();
            let directory_url = str_param(&params, "directory_url")?.to_string();
            let cfg = rspanel_sites::acme::AcmeIssueConfig {
                cert_id,
                domains,
                email,
                directory_url,
                cert_dir: state.config.sites.cert_dir.clone(),
                acme_root: state.config.sites.acme_root.clone(),
                account_key_path: state.config.sites.acme_account_key.clone(),
                allow_local: state.config.sites.acme_allow_local,
            };
            let result = tokio::task::spawn_blocking(move || rspanel_sites::acme::issue(cfg))
                .await
                .map_err(|e| internal(format!("acme task failed: {e}")))?
                .map_err(sites_err)?;
            Ok(serde_json::to_value(result).map_err(|e| internal(e.to_string()))?)
        }
        "sites.cert_delete" => {
            let cert_id = str_param(&params, "cert_id")?.to_string();
            let cert_dir = state.config.sites.cert_dir.clone();
            let cert_id_for_task = cert_id.clone();
            tokio::task::spawn_blocking(move || {
                rspanel_sites::delete_certificate(&cert_dir, &cert_id_for_task)
            })
            .await
            .map_err(|e| internal(format!("certificate delete task failed: {e}")))?
            .map_err(sites_err)?;
            Ok(json!({ "cert_id": cert_id, "ok": true }))
        }
        "databases.capabilities" => Ok(json!({ "engines": rspanel_database::capabilities() })),
        "databases.test_connection" => {
            let host = params
                .get("host")
                .and_then(Value::as_str)
                .unwrap_or("127.0.0.1");
            let port = params.get("port").and_then(Value::as_u64).unwrap_or(3306) as u16;
            rspanel_database::test_connection(host, port, 1000)
                .map_err(|e| (-32000, "connection_failed".into(), e.to_string()))?;
            Ok(json!({ "host": host, "port": port, "ok": true }))
        }
        "databases.test_auth" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let username = str_param(&params, "username")?.to_string();
            let password = params
                .get("password")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::test_auth(&engine, &host, port, &username, &password)
            })
            .await
            .map_err(|e| internal(format!("database test task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.install" => {
            let engine = str_param(&params, "engine")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::install_engine(&engine, port, &admin_user, &admin_password)
            })
            .await
            .map_err(|e| internal(format!("database install task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.instance_action" => {
            let service_name = str_param(&params, "service_name")?.to_string();
            let action = str_param(&params, "action")?.to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::instance_action(&service_name, &action)
            })
            .await
            .map_err(|e| internal(format!("database action task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.list_databases" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::list_databases(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                )
            })
            .await
            .map_err(|e| internal(format!("database list task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.create_database" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            let name = str_param(&params, "name")?.to_string();
            let charset = params
                .get("charset")
                .and_then(Value::as_str)
                .map(str::to_string);
            let collation = params
                .get("collation")
                .and_then(Value::as_str)
                .map(str::to_string);
            let owner = params
                .get("owner")
                .and_then(Value::as_str)
                .map(str::to_string);
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::create_database(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                    &name,
                    charset.as_deref(),
                    collation.as_deref(),
                    owner.as_deref(),
                )
            })
            .await
            .map_err(|e| internal(format!("database create task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.drop_database" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            let name = str_param(&params, "name")?.to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::drop_database(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                    &name,
                )
            })
            .await
            .map_err(|e| internal(format!("database drop task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.list_users" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::list_users(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                )
            })
            .await
            .map_err(|e| internal(format!("database users task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.create_user" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            let username = str_param(&params, "username")?.to_string();
            let password = str_param(&params, "password")?.to_string();
            let user_host = params
                .get("user_host")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("localhost")
                .to_string();
            let grants: Vec<rspanel_database::ops::GrantSpec> = params
                .get("grants")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| invalid(format!("invalid grants: {e}")))?
                .unwrap_or_default();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::create_user(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                    &username,
                    &password,
                    &user_host,
                    &grants,
                )
            })
            .await
            .map_err(|e| internal(format!("database create user task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.drop_user" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            let username = str_param(&params, "username")?.to_string();
            let user_host = params
                .get("user_host")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("localhost")
                .to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::drop_user(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                    &username,
                    &user_host,
                )
            })
            .await
            .map_err(|e| internal(format!("database drop user task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.grant" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            let username = str_param(&params, "username")?.to_string();
            let user_host = params
                .get("user_host")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("localhost")
                .to_string();
            let database = str_param(&params, "database")?.to_string();
            let privileges: Vec<String> = params
                .get("privileges")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .ok_or_else(|| invalid("missing privileges array"))?;
            let revoke = params
                .get("revoke")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::grant(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                    &username,
                    &user_host,
                    &database,
                    &privileges,
                    revoke,
                )
            })
            .await
            .map_err(|e| internal(format!("database grant task failed: {e}")))?
            .map_err(db_err)
        }
        "databases.change_password" => {
            let engine = str_param(&params, "engine")?.to_string();
            let host = str_param(&params, "host")?.to_string();
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .ok_or_else(|| invalid("missing port"))? as u16;
            let admin_user = str_param(&params, "admin_user")?.to_string();
            let admin_password = str_param(&params, "admin_password")?.to_string();
            let username = str_param(&params, "username")?.to_string();
            let user_host = params
                .get("user_host")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("localhost")
                .to_string();
            let new_password = str_param(&params, "new_password")?.to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_database::ops::change_password(
                    &engine,
                    &host,
                    port,
                    &admin_user,
                    &admin_password,
                    &username,
                    &user_host,
                    &new_password,
                )
            })
            .await
            .map_err(|e| internal(format!("database password task failed: {e}")))?
            .map_err(db_err)
        }
        "containers.status" => Ok(
            serde_json::to_value(rspanel_container::status(&state.host_id))
                .map_err(|e| internal(e.to_string()))?,
        ),
        "containers.list" => {
            let list = match rspanel_container::list_containers() {
                Ok(l) => l,
                Err(rspanel_container::ContainerError::DependencyMissing(m)) => {
                    return Err((-32012, "dependency_missing".into(), m));
                }
                Err(e) => return Err((-32000, "operation_failed".into(), e.to_string())),
            };
            Ok(json!({ "items": list }))
        }
        "containers.images.list" => {
            let list = match rspanel_container::list_images() {
                Ok(l) => l,
                Err(rspanel_container::ContainerError::DependencyMissing(m)) => {
                    return Err((-32012, "dependency_missing".into(), m));
                }
                Err(e) => return Err((-32000, "operation_failed".into(), e.to_string())),
            };
            Ok(json!({ "items": list }))
        }
        "containers.action" => {
            let id = str_param(&params, "id")?;
            let action = str_param(&params, "action")?;
            let out = rspanel_container::container_action(id, action)
                .map_err(|e| (-32000, "operation_failed".into(), e.to_string()))?;
            Ok(json!({ "id": id, "action": action, "output": out }))
        }
        "containers.pull" => {
            let image = str_param(&params, "image")?;
            let out = rspanel_container::pull_image(image)
                .map_err(|e| (-32000, "operation_failed".into(), e.to_string()))?;
            Ok(json!({ "image": image, "output": out }))
        }
        "containers.stats" => {
            let id = str_param(&params, "id")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_container::container_stats(&id))
                .await
                .map_err(|e| internal(format!("container stats task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.inspect" => {
            let id = str_param(&params, "id")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_container::container_detail(&id))
                .await
                .map_err(|e| internal(format!("container inspect task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.remove" => {
            let id = str_param(&params, "id")?.to_string();
            let force = params
                .get("force")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let id_for_call = id.clone();
            tokio::task::spawn_blocking(move || {
                rspanel_container::remove_container(&id_for_call, force)
            })
            .await
            .map_err(|e| internal(format!("container remove task failed: {e}")))?
            .map_err(stack_err)?;
            Ok(json!({"id": id, "removed": true}))
        }
        "containers.images.remove" => {
            let image = str_param(&params, "image")?.to_string();
            let force = params
                .get("force")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let image_for_call = image.clone();
            tokio::task::spawn_blocking(move || {
                rspanel_container::remove_image(&image_for_call, force)
            })
            .await
            .map_err(|e| internal(format!("image remove task failed: {e}")))?
            .map_err(stack_err)?;
            Ok(json!({"image": image, "removed": true}))
        }
        "containers.images.prune" => tokio::task::spawn_blocking(rspanel_container::prune_images)
            .await
            .map_err(|e| internal(format!("image prune task failed: {e}")))?
            .map_err(stack_err),
        "containers.networks.list" => {
            let items = tokio::task::spawn_blocking(rspanel_container::list_networks)
                .await
                .map_err(|e| internal(format!("network list task failed: {e}")))?
                .map_err(stack_err)?;
            Ok(json!({"items": items}))
        }
        "containers.networks.create" => {
            let name = str_param(&params, "name")?.to_string();
            let driver = params
                .get("driver")
                .and_then(Value::as_str)
                .map(str::to_string);
            tokio::task::spawn_blocking(move || {
                rspanel_container::create_network(&name, driver.as_deref())
            })
            .await
            .map_err(|e| internal(format!("network create task failed: {e}")))?
            .map_err(stack_err)
        }
        "containers.networks.remove" => {
            let name = str_param(&params, "name")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_container::remove_network(&name))
                .await
                .map_err(|e| internal(format!("network remove task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.volumes.list" => {
            let items = tokio::task::spawn_blocking(rspanel_container::list_volumes)
                .await
                .map_err(|e| internal(format!("volume list task failed: {e}")))?
                .map_err(stack_err)?;
            Ok(json!({"items": items}))
        }
        "containers.volumes.create" => {
            let name = str_param(&params, "name")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_container::create_volume(&name))
                .await
                .map_err(|e| internal(format!("volume create task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.volumes.remove" => {
            let name = str_param(&params, "name")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_container::remove_volume(&name))
                .await
                .map_err(|e| internal(format!("volume remove task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.daemon_config.get" => {
            tokio::task::spawn_blocking(rspanel_container::get_daemon_config)
                .await
                .map_err(|e| internal(format!("daemon config task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.daemon_config.apply" => {
            let patch = params.get("patch").cloned().unwrap_or(Value::Null);
            tokio::task::spawn_blocking(move || rspanel_container::apply_daemon_config(&patch))
                .await
                .map_err(|e| internal(format!("daemon config apply task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.registry_login" => {
            let registry = str_param(&params, "registry")?.to_string();
            let username = str_param(&params, "username")?.to_string();
            let password = str_param(&params, "password")?.to_string();
            tokio::task::spawn_blocking(move || {
                rspanel_container::registry_login(&registry, &username, &password)
            })
            .await
            .map_err(|e| internal(format!("registry login task failed: {e}")))?
            .map_err(stack_err)
        }
        "containers.registry_logout" => {
            let registry = str_param(&params, "registry")?.to_string();
            tokio::task::spawn_blocking(move || rspanel_container::registry_logout(&registry))
                .await
                .map_err(|e| internal(format!("registry logout task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.stacks.status" => {
            let stack_id = str_param(&params, "stack_id")?.to_string();
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || rspanel_container::stack::status(&root, &stack_id))
                .await
                .map_err(|e| internal(format!("stack status task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.stacks.list" => {
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || rspanel_container::stack::list(&root))
                .await
                .map_err(|e| internal(format!("stack list task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.stacks.apply" => {
            let stack_id = str_param(&params, "stack_id")?.to_string();
            let compose_yaml = str_param(&params, "compose_yaml")?.to_string();
            let primary_service = params
                .get("primary_service")
                .and_then(Value::as_str)
                .map(str::to_string);
            let template_meta = params.get("template_meta").cloned();
            let mut env = std::collections::BTreeMap::new();
            match params.get("env") {
                Some(Value::Object(map)) => {
                    for (k, v) in map {
                        let s = v
                            .as_str()
                            .ok_or_else(|| invalid("env values must be strings"))?;
                        env.insert(k.clone(), s.to_string());
                    }
                }
                None | Some(Value::Null) => {}
                _ => return Err(invalid("env must be an object")),
            }
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || {
                rspanel_container::stack::apply(
                    &root,
                    &stack_id,
                    &compose_yaml,
                    &env,
                    primary_service.as_deref(),
                    template_meta,
                )
            })
            .await
            .map_err(|e| internal(format!("stack apply task failed: {e}")))?
            .map_err(stack_err)
        }
        "containers.stacks.up" => {
            let stack_id = str_param(&params, "stack_id")?.to_string();
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || rspanel_container::stack::up(&root, &stack_id))
                .await
                .map_err(|e| internal(format!("stack up task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.stacks.down" => {
            let stack_id = str_param(&params, "stack_id")?.to_string();
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || rspanel_container::stack::down(&root, &stack_id))
                .await
                .map_err(|e| internal(format!("stack down task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.stacks.restart" => {
            let stack_id = str_param(&params, "stack_id")?.to_string();
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || rspanel_container::stack::restart(&root, &stack_id))
                .await
                .map_err(|e| internal(format!("stack restart task failed: {e}")))?
                .map_err(stack_err)
        }
        "containers.stacks.remove" => {
            let stack_id = str_param(&params, "stack_id")?.to_string();
            let remove_volumes = params
                .get("remove_volumes")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || {
                rspanel_container::stack::remove(&root, &stack_id, remove_volumes)
            })
            .await
            .map_err(|e| internal(format!("stack remove task failed: {e}")))?
            .map_err(stack_err)
        }
        "containers.stacks.logs" => {
            let stack_id = str_param(&params, "stack_id")?.to_string();
            let service = params
                .get("service")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let tail = params
                .get("tail")
                .and_then(Value::as_u64)
                .unwrap_or(200)
                .clamp(1, 2000) as usize;
            let q = params
                .get("q")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let root = state.config.stacks.root.clone();
            tokio::task::spawn_blocking(move || {
                rspanel_container::stack::logs(
                    &root,
                    &stack_id,
                    service.as_deref(),
                    tail,
                    q.as_deref(),
                )
            })
            .await
            .map_err(|e| internal(format!("stack logs task failed: {e}")))?
            .map_err(stack_err)
        }
        "security.ssh.sessions" => {
            let items = tokio::task::spawn_blocking(rspanel_security::ssh_active_sessions)
                .await
                .map_err(|e| internal(format!("ssh session scan failed: {e}")))?
                .map_err(|e| (-32000, "operation_failed".into(), e.to_string()))?;
            Ok(json!({ "items": items }))
        }
        "security.ssh.events" => {
            let since_ms = params.get("since_ms").and_then(Value::as_i64).unwrap_or(0);
            let events =
                tokio::task::spawn_blocking(move || rspanel_security::ssh_events(since_ms))
                    .await
                    .map_err(|e| internal(format!("ssh event scan failed: {e}")))?
                    .map_err(|e| (-32000, "operation_failed".into(), e.to_string()))?;
            Ok(json!({ "items": events }))
        }
        "security.overview" => Ok(
            serde_json::to_value(rspanel_security::overview(&state.host_id))
                .map_err(|e| internal(e.to_string()))?,
        ),
        "security.firewall.capabilities" => {
            let ctx = rspanel_security::SecurityContext::default();
            Ok(rspanel_security::firewall_capabilities(&ctx))
        }
        "security.firewall.status" => Ok(rspanel_security::firewall()),
        "security.firewall.apply" => {
            let p = params.clone();
            let result = tokio::task::spawn_blocking(move || rspanel_security::firewall_apply(&p))
                .await
                .map_err(|e| internal(format!("firewall apply task failed: {e}")))?
                .map_err(sec_err)?;
            Ok(result)
        }
        "security.firewall.set_enabled" => {
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| invalid("enabled boolean is required"))?;
            let confirm = params
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let result = tokio::task::spawn_blocking(move || {
                rspanel_security::firewall_set_enabled(enabled, confirm)
            })
            .await
            .map_err(|e| internal(format!("firewall toggle task failed: {e}")))?
            .map_err(sec_err)?;
            Ok(result)
        }
        "security.ssh.status" => Ok(rspanel_security::ssh_status()),
        "security.ssh.apply" => {
            let host_id = state.host_id.clone();
            let p = params.clone();
            let result =
                tokio::task::spawn_blocking(move || rspanel_security::ssh_apply(&host_id, &p))
                    .await
                    .map_err(|e| internal(format!("ssh apply task failed: {e}")))?
                    .map_err(sec_err)?;
            Ok(result)
        }
        "security.ssh.confirm" => {
            let token = str_param(&params, "confirm_token")?.to_string();
            let host_id = state.host_id.clone();
            let result = tokio::task::spawn_blocking(move || {
                rspanel_security::ssh_confirm(&host_id, &token)
            })
            .await
            .map_err(|e| internal(format!("ssh confirm task failed: {e}")))?
            .map_err(sec_err)?;
            Ok(result)
        }
        "security.fail2ban.status" => Ok(rspanel_security::fail2ban_status()),
        "security.fail2ban.jail_set" => {
            let p = params.clone();
            let result =
                tokio::task::spawn_blocking(move || rspanel_security::fail2ban_jail_set(&p))
                    .await
                    .map_err(|e| internal(format!("fail2ban jail task failed: {e}")))?
                    .map_err(sec_err)?;
            Ok(result)
        }
        "security.fail2ban.unban" => {
            let p = params.clone();
            let result = tokio::task::spawn_blocking(move || rspanel_security::fail2ban_unban(&p))
                .await
                .map_err(|e| internal(format!("fail2ban unban task failed: {e}")))?
                .map_err(sec_err)?;
            Ok(result)
        }
        "security.baseline.check" => Ok(json!({ "checks": rspanel_security::baseline() })),
        "operations.list" => {
            let mut items = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&state.operations_dir) {
                for e in rd.flatten() {
                    if e.path().extension().and_then(|x| x.to_str()) != Some("json") {
                        continue;
                    }
                    if let Ok(t) = std::fs::read_to_string(e.path())
                        && let Ok(v) = serde_json::from_str::<Value>(&t)
                    {
                        items.push(v);
                    }
                }
            }
            Ok(json!({ "items": items }))
        }
        "operations.status" => {
            let op = str_param(&params, "operation_id")?;
            let Some(path) = op_path(&state.operations_dir, op) else {
                return Err(invalid("invalid operation_id"));
            };
            match std::fs::read_to_string(path) {
                Ok(t) => Ok(serde_json::from_str(&t)
                    .unwrap_or_else(|_| json!({"operation_id": op, "state": "unknown"}))),
                Err(_) => Ok(json!({ "operation_id": op, "state": "not_found" })),
            }
        }
        other => Err((
            -32601,
            "unknown_method".into(),
            format!("unknown method: {other}"),
        )),
    }
}

async fn write_frame<W: AsyncWriteExt + Unpin>(
    w: &mut W,
    kind: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    w.write_all(&[kind]).await?;
    w.write_all(&(payload.len() as u32).to_be_bytes()).await?;
    w.write_all(payload).await?;
    w.flush().await
}

async fn read_frame<R: AsyncReadExt + Unpin>(r: &mut R) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match r.read_exact(&mut head).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok(Some((head[0], payload)))
}

async fn bridge_terminal(
    stream: UnixStream,
    term: Arc<tokio::sync::Mutex<Terminal>>,
    idle_ms: i64,
    max_ms: i64,
) -> std::io::Result<()> {
    let (mut rd, mut wr) = tokio::io::split(stream);
    let reader = term.lock().await.take_reader();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    if let Some(mut reader) = reader {
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    let created_at = now_ms();
    let mut last_activity = created_at;
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if let Some(reason) = rspanel_terminal::timeout_reason(created_at, last_activity, now_ms(), idle_ms, max_ms) {
                    let payload = json!({"reason": reason}).to_string();
                    let _ = write_frame(&mut wr, 4, payload.as_bytes()).await;
                    break;
                }
            }
            chunk = rx.recv() => {
                match chunk {
                    Some(data) => { write_frame(&mut wr, 2, &data).await?; }
                    None => { let _ = write_frame(&mut wr, 4, b"").await; break; }
                }
            }
            frame = read_frame(&mut rd) => {
                match frame? {
                    Some((1, data)) => {
                        if data.len() > 64 * 1024 {
                            let _ = write_frame(&mut wr, 4, br#"{"reason":"frame_too_large"}"#).await;
                            break;
                        }
                        last_activity = now_ms();
                        term.lock().await.write(&data).map_err(|e| std::io::Error::other(e.to_string()))?;
                    }
                    Some((3, data)) => {
                        if let Ok(v) = serde_json::from_slice::<Value>(&data) {
                            let cols = v.get("cols").and_then(Value::as_u64).unwrap_or(80).clamp(2, 500) as u16;
                            let rows = v.get("rows").and_then(Value::as_u64).unwrap_or(24).clamp(2, 500) as u16;
                            let _ = term.lock().await.resize(cols, rows);
                        }
                    }
                    Some((4, _)) | None => break,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(op: &str, fence: &str) -> RpcMeta {
        RpcMeta {
            request_id: "req".into(),
            host_id: "local".into(),
            actor: Value::Null,
            job_id: Some("job-1".into()),
            operation_id: Some(op.into()),
            fencing_token: Some(fence.into()),
        }
    }

    #[test]
    fn operation_records_replay_conflict_and_fence() {
        let dir = std::env::temp_dir().join(format!("rspanel-agent-ops-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let params = json!({"unit": "nginx", "action": "restart"});
        let active = match prepare_operation_in(
            &dir,
            "r1",
            &meta("op-1", "00000000-0000-7000-8000-000000000001"),
            "host.service.action",
            &params,
        ) {
            OpPrepare::Execute(a) => a,
            _ => panic!("expected execute"),
        };
        assert!(finish_operation_in(
            &dir,
            &active,
            OpFinish {
                method: "host.service.action",
                state_name: "succeeded",
                result: Some(&json!({"ok": true})),
                error_rpc_code: None,
                error_code: None,
                error_message: None,
            }
        ));
        let recorded = op_read(&dir, "op-1").unwrap();
        assert_eq!(recorded["state"], "succeeded");
        assert_eq!(recorded["job_id"], "job-1");
        assert_eq!(recorded["params_hash"], params_hash(&params));
        // Same token + params replays the stored result without re-executing.
        match prepare_operation_in(
            &dir,
            "r2",
            &meta("op-1", "00000000-0000-7000-8000-000000000001"),
            "host.service.action",
            &params,
        ) {
            OpPrepare::ReplayOk(v) => assert_eq!(v["ok"], true),
            _ => panic!("expected replay"),
        }
        // Different parameters with same operation_id conflicts.
        match prepare_operation_in(
            &dir,
            "r3",
            &meta("op-1", "00000000-0000-7000-8000-000000000001"),
            "host.service.action",
            &json!({"unit": "nginx", "action": "stop"}),
        ) {
            OpPrepare::Reject(r) => {
                assert_eq!(r.error.unwrap().data.unwrap()["code"], "operation_conflict")
            }
            _ => panic!("expected conflict"),
        }
        // An older fencing token is rejected as stale.
        match prepare_operation_in(
            &dir,
            "r4",
            &meta("op-2", "00000000-0000-7000-8000-000000000001"),
            "host.service.action",
            &params,
        ) {
            OpPrepare::Execute(a) => {
                assert!(finish_operation_in(
                    &dir,
                    &a,
                    OpFinish {
                        method: "host.service.action",
                        state_name: "succeeded",
                        result: Some(&json!({"ok": true})),
                        error_rpc_code: None,
                        error_code: None,
                        error_message: None,
                    }
                ));
            }
            _ => panic!("expected execute"),
        }
        // Newer token takes over an in-flight operation; the old token becomes stale.
        let _ = prepare_operation_in(
            &dir,
            "r5",
            &meta("op-3", "00000000-0000-7000-8000-000000000001"),
            "host.service.action",
            &params,
        );
        match prepare_operation_in(
            &dir,
            "r6",
            &meta("op-3", "00000000-0000-7000-8000-000000000002"),
            "host.service.action",
            &params,
        ) {
            OpPrepare::Execute(_) => {}
            _ => panic!("expected newer fence takeover"),
        }
        match prepare_operation_in(
            &dir,
            "r7",
            &meta("op-3", "00000000-0000-7000-8000-000000000001"),
            "host.service.action",
            &params,
        ) {
            OpPrepare::Reject(r) => {
                assert_eq!(r.error.unwrap().data.unwrap()["code"], "stale_operation")
            }
            _ => panic!("expected stale"),
        }
        // Invalid IDs cannot escape the operations directory.
        match prepare_operation_in(
            &dir,
            "r8",
            &meta("../escape", "00000000-0000-7000-8000-000000000001"),
            "host.service.action",
            &params,
        ) {
            OpPrepare::Reject(r) => {
                assert_eq!(r.error.unwrap().data.unwrap()["code"], "invalid_argument")
            }
            _ => panic!("expected invalid operation id"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
