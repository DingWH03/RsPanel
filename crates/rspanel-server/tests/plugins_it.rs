use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use base64::Engine;
use rand::RngCore;
use rspanel_plugin::package::pack_directory;
use rspanel_proto::RpcResponse;
use rspanel_storage::Store;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&str>,
) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(180))).unwrap();
    let payload = body.unwrap_or("");
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        ));
    }
    req.push_str("\r\n");
    req.push_str(payload);
    let _ = s.write_all(req.as_bytes());
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Resp {
            status: 0,
            headers: vec![],
            body: String::from_utf8_lossy(&raw).to_string(),
        };
    };
    let head = String::from_utf8_lossy(&raw[..pos]).to_string();
    let body = String::from_utf8_lossy(&raw[pos + 4..]).to_string();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        })
        .collect();
    Resp {
        status,
        headers,
        body,
    }
}

fn json(r: &Resp) -> Value {
    serde_json::from_str(&r.body)
        .unwrap_or_else(|e| panic!("bad json {e}: status={} body={}", r.status, r.body))
}

fn header<'a>(r: &'a Resp, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

struct FakeState {
    calls: Vec<(String, Value)>,
}

fn start_agent(socket: PathBuf) -> Arc<Mutex<FakeState>> {
    let listener = UnixListener::bind(&socket).unwrap();
    let state = Arc::new(Mutex::new(FakeState { calls: Vec::new() }));
    let st = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = handle_conn(&mut stream, &st);
        }
    });
    state
}

fn read_req(stream: &mut UnixStream) -> Option<(String, String, Vec<u8>)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            }
            Err(_) => return None,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    while buf.len() < header_end + 4 + content_length {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    let body = buf[header_end + 4..buf.len().min(header_end + 4 + content_length)].to_vec();
    Some((method, path, body))
}

fn write_resp(stream: &mut UnixStream, body: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn handle_conn(stream: &mut UnixStream, state: &Arc<Mutex<FakeState>>) -> std::io::Result<()> {
    let Some((method, path, body)) = read_req(stream) else {
        return Ok(());
    };
    if method == "GET" && path == "/health/v1" {
        write_resp(stream, "{}");
        return Ok(());
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
    let id = req["id"].as_str().unwrap_or("").to_string();
    let rpc_method = req["method"].as_str().unwrap_or("").to_string();
    let params = req["params"].clone();
    state
        .lock()
        .unwrap()
        .calls
        .push((rpc_method.clone(), params.clone()));
    let ok = |v: Value| serde_json::to_string(&RpcResponse::ok(&id, v)).unwrap();
    let err = |code: i32, name: &str, msg: &str| {
        serde_json::to_string(&RpcResponse::err(&id, code, name, msg, None)).unwrap()
    };
    let response = match rpc_method.as_str() {
        "host.metrics.snapshot" => ok(json!({
            "host_id": "local",
            "cpu_percent": 1.5,
            "memory_percent": 20.0,
            "uptime_secs": 123
        })),
        "containers.list" => ok(json!({"items": []})),
        _ => err(-32601, "method_not_found", "unknown method"),
    };
    write_resp(stream, &response);
    Ok(())
}

fn hash_password(pw: &str) -> String {
    let mut salt_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes).unwrap();
    Argon2::default()
        .hash_password(pw.as_bytes(), &salt)
        .unwrap()
        .to_string()
}

fn example_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/hello")
}

fn make_v110_dir() -> PathBuf {
    let src = example_dir();
    let dst = std::env::temp_dir().join(format!("rspanel-plugin-v110-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(dst.join("ui")).unwrap();
    std::fs::copy(src.join("plugin.wasm"), dst.join("plugin.wasm")).unwrap();
    for name in ["index.html", "app.js", "style.css"] {
        std::fs::copy(src.join("ui").join(name), dst.join("ui").join(name)).unwrap();
    }
    let manifest = std::fs::read_to_string(src.join("manifest.yaml")).unwrap();
    let manifest = manifest
        .replace("version: 1.0.0", "version: 1.1.0")
        .replace(
            "  - capability:host.metrics.read@all",
            "  - capability:host.metrics.read@all\n  - capability:sites.read@all",
        );
    std::fs::write(dst.join("manifest.yaml"), manifest).unwrap();
    dst
}

#[test]
fn plugin_package_lifecycle_rpc_ui_and_audit_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-plugins-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("plugins.db").display());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user(
                "u-admin",
                "padmin",
                "P Admin",
                None,
                &hash_password("InitPass!234"),
                "active",
            )
            .await
            .unwrap();
        store
            .assign_role("u-admin", "role-super-admin")
            .await
            .unwrap();
        store
            .create_user(
                "u-viewer",
                "pviewer",
                "P Viewer",
                None,
                &hash_password("ViewPass!234"),
                "active",
            )
            .await
            .unwrap();
        store.assign_role("u-viewer", "role-viewer").await.unwrap();
    });
    drop(rt);
    let socket = dir.join("agent.sock");
    let agent = start_agent(socket.clone());
    let plugin_root = dir.join("plugins");
    let config_path = dir.join("server.toml");
    std::fs::write(
        &config_path,
        format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
             [database]\nurl = \"{db_url}\"\n\
             [agent]\nsocket = \"{}\"\n\
             [secrets]\nmaster_key_file = \"{}\"\n\
             [logging]\ndir = \"{}\"\n\
             [plugin]\nenabled = true\nroot = \"{}\"\nmax_memory_mb = 64\nmax_execution_ms = 3000\n",
            socket.display(),
            dir.join("master.key").display(),
            dir.join("logs").display(),
            plugin_root.display()
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_rspanel-server"))
        .arg("--config")
        .arg(&config_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _guard = ChildGuard(child);
    let started = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(started.elapsed() < Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(50));
    }

    let login = http(
        port,
        "POST",
        "/api/v1/auth/login",
        &[],
        Some("{\"username\":\"padmin\",\"password\":\"InitPass!234\"}"),
    );
    assert_eq!(login.status, 200, "login: {}", login.body);
    let cookie = header(&login, "set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let csrf = json(&login)["csrf_token"].as_str().unwrap().to_string();
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())];
    let vlogin = http(
        port,
        "POST",
        "/api/v1/auth/login",
        &[],
        Some("{\"username\":\"pviewer\",\"password\":\"ViewPass!234\"}"),
    );
    assert_eq!(vlogin.status, 200);
    let vcookie = header(&vlogin, "set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let vcsrf = json(&vlogin)["csrf_token"].as_str().unwrap().to_string();
    let vauth = [("Cookie", vcookie), ("X-Rspanel-CSRF", vcsrf)];

    let list = http(
        port,
        "GET",
        "/api/v1/plugins",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(list.status, 200, "list: {}", list.body);
    assert_eq!(json(&list)["runtime_enabled"], true);
    assert!(json(&list)["items"].as_array().unwrap().is_empty());

    // Package built from the example plugin source/files.
    let pkg_bytes = pack_directory(&example_dir(), None).unwrap();
    let pkg_b64 = base64::engine::general_purpose::STANDARD.encode(&pkg_bytes);
    let inspect = http(
        port,
        "POST",
        "/api/v1/plugins/inspect",
        &auth,
        Some(&json!({"package_base64": pkg_b64}).to_string()),
    );
    assert_eq!(inspect.status, 200, "inspect: {}", inspect.body);
    assert_eq!(json(&inspect)["signature_status"], "unsigned");
    assert_eq!(json(&inspect)["manifest"]["id"], "com.example.hello");

    // Viewer cannot install.
    let viewer_install = http(
        port,
        "POST",
        "/api/v1/plugins/install",
        &vauth,
        Some(
            &json!({
                "package_base64": pkg_b64,
                "confirm_unsigned": true,
                "granted_permissions": ["kv"]
            })
            .to_string(),
        ),
    );
    assert_eq!(
        viewer_install.status, 403,
        "viewer install: {}",
        viewer_install.body
    );

    // Unsigned requires confirmation.
    let no_confirm = http(
        port,
        "POST",
        "/api/v1/plugins/install",
        &auth,
        Some(
            &json!({
                "package_base64": pkg_b64,
                "granted_permissions": ["kv"]
            })
            .to_string(),
        ),
    );
    assert_eq!(no_confirm.status, 400, "no confirm: {}", no_confirm.body);
    assert_eq!(json(&no_confirm)["code"], "unsigned_confirmation_required");

    // Install with subset permissions.
    let install = http(
        port,
        "POST",
        "/api/v1/plugins/install",
        &auth,
        Some(
            &json!({
                "package_base64": pkg_b64,
                "confirm_unsigned": true,
                "granted_permissions": ["kv"]
            })
            .to_string(),
        ),
    );
    assert_eq!(install.status, 201, "install: {}", install.body);
    let installed = json(&install);
    assert_eq!(installed["status"], "installed");
    assert_eq!(installed["permissions"], json!(["kv"]));
    assert_eq!(
        installed["declared_permissions"].as_array().unwrap().len(),
        4
    );

    // RPC requires enable.
    let rpc_disabled = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "ping"}).to_string()),
    );
    assert_eq!(
        rpc_disabled.status, 409,
        "rpc disabled: {}",
        rpc_disabled.body
    );

    // Enable compiles and initializes the component.
    let enable = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/enable",
        &auth,
        None,
    );
    assert_eq!(enable.status, 200, "enable: {}", enable.body);
    assert_eq!(json(&enable)["status"], "enabled");

    // RPC ping/kv.
    let ping = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "ping", "host_id": "local"}).to_string()),
    );
    assert_eq!(ping.status, 200, "ping: {}", ping.body);
    assert_eq!(json(&ping)["status"], 200);
    assert_eq!(json(&ping)["payload"]["plugin"], "com.example.hello");
    let kv_set = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(
            &json!({"method": "kv.set", "payload": {"key": "greeting", "value": "hi"}}).to_string(),
        ),
    );
    assert_eq!(kv_set.status, 200, "kv set: {}", kv_set.body);
    assert_eq!(json(&kv_set)["payload"]["data"]["saved"], true);
    let kv_get = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "kv.get", "payload": {"key": "greeting"}}).to_string()),
    );
    assert_eq!(json(&kv_get)["payload"]["data"]["value"], "hi");

    // Notify is denied until granted.
    let notify_denied = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "notify"}).to_string()),
    );
    assert_eq!(notify_denied.status, 200);
    assert_eq!(json(&notify_denied)["status"], 403);
    assert!(
        json(&notify_denied)["payload"]["error"]
            .as_str()
            .unwrap()
            .contains("notify permission")
    );

    // Grant additional permissions.
    let grant = http(
        port,
        "PATCH",
        "/api/v1/plugins/com.example.hello/permissions",
        &auth,
        Some(
            &json!({
                "permissions": [
                    "kv", "log", "notify", "capability:host.metrics.read@all"
                ]
            })
            .to_string(),
        ),
    );
    assert_eq!(grant.status, 200, "grant: {}", grant.body);
    assert_eq!(json(&grant)["permissions"].as_array().unwrap().len(), 4);
    let bad_grant = http(
        port,
        "PATCH",
        "/api/v1/plugins/com.example.hello/permissions",
        &auth,
        Some(&json!({"permissions": ["kv", "capability:containers.read@all"]}).to_string()),
    );
    assert_eq!(bad_grant.status, 422, "bad grant: {}", bad_grant.body);

    let notify = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "notify", "host_id": "local"}).to_string()),
    );
    assert_eq!(notify.status, 200, "notify: {}", notify.body);
    assert_eq!(json(&notify)["status"], 200);
    assert_eq!(json(&notify)["payload"]["data"]["notified"], true);

    // Capability call proxies to Agent and audits plugin actor.
    let metrics = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "metrics", "host_id": "local"}).to_string()),
    );
    assert_eq!(metrics.status, 200, "metrics: {}", metrics.body);
    assert_eq!(json(&metrics)["status"], 200);
    assert_eq!(json(&metrics)["payload"]["data"]["host_id"], "local");
    {
        let st = agent.lock().unwrap();
        assert!(st.calls.iter().any(|(m, _)| m == "host.metrics.snapshot"));
    }
    let bad_host = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "metrics", "host_id": "remote-1"}).to_string()),
    );
    assert_eq!(bad_host.status, 404, "remote host: {}", bad_host.body);

    // UI ticket and static serving (no cookie required).
    let ticket_resp = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/ui-ticket",
        &auth,
        None,
    );
    assert_eq!(ticket_resp.status, 200, "ticket: {}", ticket_resp.body);
    let ticket = json(&ticket_resp)["ticket"].as_str().unwrap().to_string();
    let no_ticket = http(
        port,
        "GET",
        "/plugin-ui/com.example.hello/1.0.0/ui/index.html",
        &[],
        None,
    );
    assert_eq!(no_ticket.status, 403);
    let bad_file = http(
        port,
        "GET",
        &format!("/plugin-ui/com.example.hello/1.0.0/plugin.wasm?ticket={ticket}"),
        &[],
        None,
    );
    assert_eq!(bad_file.status, 400, "bad ui path: {}", bad_file.body);
    let ui = http(
        port,
        "GET",
        &format!("/plugin-ui/com.example.hello/1.0.0/ui/index.html?ticket={ticket}"),
        &[],
        None,
    );
    assert_eq!(ui.status, 200, "ui: {}", ui.body);
    assert!(ui.body.contains("Hello Plugin"));
    assert_eq!(header(&ui, "cache-control"), Some("no-store"));
    assert!(
        header(&ui, "content-security-policy")
            .unwrap_or("")
            .contains("frame-ancestors 'self'")
    );
    assert!(header(&ui, "x-frame-options").is_some());
    let etag = header(&ui, "etag").unwrap().to_string();
    let ui_css = http(
        port,
        "GET",
        &format!("/plugin-ui/com.example.hello/1.0.0/ui/style.css?ticket={ticket}"),
        &[("If-None-Match", etag.clone())],
        None,
    );
    assert_eq!(ui_css.status, 200, "different resource etag differs");

    // Upgrade: new permission must be explicitly granted.
    let v110_dir = make_v110_dir();
    let v110_bytes = pack_directory(&v110_dir, None).unwrap();
    let v110_b64 = base64::engine::general_purpose::STANDARD.encode(&v110_bytes);
    let missing_perm = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/upgrade",
        &auth,
        Some(
            &json!({
                "package_base64": v110_b64,
                "confirm_unsigned": true,
                "granted_permissions": ["kv", "log", "notify", "capability:host.metrics.read@all"]
            })
            .to_string(),
        ),
    );
    assert_eq!(
        missing_perm.status, 422,
        "missing new perm: {}",
        missing_perm.body
    );
    assert_eq!(
        json(&missing_perm)["code"],
        "plugin_new_permissions_require_grant"
    );
    let upgrade = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/upgrade",
        &auth,
        Some(
            &json!({
                "package_base64": v110_b64,
                "confirm_unsigned": true,
                "granted_permissions": [
                    "kv", "log", "notify", "capability:host.metrics.read@all", "capability:sites.read@all"
                ]
            })
            .to_string(),
        ),
    );
    assert_eq!(upgrade.status, 200, "upgrade: {}", upgrade.body);
    assert_eq!(json(&upgrade)["version"], "1.1.0");
    let kv_after_upgrade = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "kv.get", "payload": {"key": "greeting"}}).to_string()),
    );
    assert_eq!(json(&kv_after_upgrade)["payload"]["data"]["value"], "hi");
    let _ = std::fs::remove_dir_all(&v110_dir);

    // Runtime resource limit traps and auto-disables the plugin.
    let loop_rpc = http(
        port,
        "POST",
        "/api/v1/plugins/com.example.hello/rpc",
        &auth,
        Some(&json!({"method": "loop"}).to_string()),
    );
    assert_eq!(loop_rpc.status, 422, "loop rpc: {}", loop_rpc.body);
    assert_eq!(json(&loop_rpc)["code"], "plugin_resource_limit");
    let after = http(
        port,
        "GET",
        "/api/v1/plugins",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&after)["items"][0]["status"], "error");
    assert!(json(&after)["items"][0]["last_error"].is_string());

    // Audit trail includes lifecycle, rpc, capability and auto-disable.
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=500",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(audits.status, 200);
    let items = json(&audits)["items"].as_array().unwrap().clone();
    let actions: Vec<&str> = items.iter().filter_map(|i| i["action"].as_str()).collect();
    for expected in [
        "plugins.install",
        "plugins.enable",
        "plugins.grant",
        "plugins.rpc",
        "plugins.capability_call",
        "plugins.upgrade",
        "plugins.disable",
    ] {
        assert!(
            actions.contains(&expected),
            "missing audit {expected}: {actions:?}"
        );
    }
    let cap_audit = items
        .iter()
        .find(|i| i["action"] == "plugins.capability_call")
        .unwrap();
    assert_eq!(cap_audit["actor_type"], "plugin");
    assert_eq!(cap_audit["resource_id"], "host.metrics.read");

    // Disable/re-enable and uninstall lifecycle.
    let uninstall_no_confirm = http(
        port,
        "DELETE",
        "/api/v1/plugins/com.example.hello",
        &auth,
        None,
    );
    assert_eq!(uninstall_no_confirm.status, 400);
    let uninstall = http(
        port,
        "DELETE",
        "/api/v1/plugins/com.example.hello?confirm=true&purge_data=true",
        &auth,
        None,
    );
    assert_eq!(uninstall.status, 204, "uninstall: {}", uninstall.body);
    assert!(!plugin_root.join("com.example.hello").exists());
    let empty = http(
        port,
        "GET",
        "/api/v1/plugins",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert!(json(&empty)["items"].as_array().unwrap().is_empty());
}
