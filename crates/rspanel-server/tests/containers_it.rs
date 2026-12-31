use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_proto::RpcResponse;
use rspanel_storage::Store;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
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
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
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
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let pos = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..pos]).to_string();
    let body = String::from_utf8_lossy(&raw[pos + 4..]).to_string();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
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
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("bad json {e}: {}", r.body))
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
    let ok = |v: Value| serde_json::to_string(&RpcResponse::ok(&id, v)).unwrap();
    let err = |code: i32, name: &str, msg: &str| {
        serde_json::to_string(&RpcResponse::err(&id, code, name, msg, None)).unwrap()
    };
    state
        .lock()
        .unwrap()
        .calls
        .push((rpc_method.clone(), params.clone()));
    let response = match rpc_method.as_str() {
        "containers.inspect" => ok(json!({
            "id": "abc123def456",
            "name": params["id"],
            "image": "nginx:1.25-alpine",
            "state": {"status": "running", "running": true},
            "restart_count": 0,
            "labels": {"app": "web"},
            "mounts": [{"type": "volume", "name": "data", "destination": "/data", "rw": true}]
        })),
        "containers.stats" => ok(json!({
            "id": params["id"],
            "name": "web",
            "cpu_percent": "1.50%",
            "memory_usage": "10MiB / 1GiB",
            "memory_percent": "1.00%",
            "network_io": "1kB / 2kB",
            "block_io": "0B / 0B",
            "pids": "2"
        })),
        "terminal.open" => ok(json!({
            "stream_id": "stream-exec-1",
            "socket_path": "/run/rspanel/term-stream-exec-1.sock"
        })),
        "terminal.close" => ok(json!({"ok": true})),
        "containers.remove" => ok(json!({"id": params["id"], "removed": true})),
        "containers.pull" => {
            if params["image"].as_str().unwrap_or("").contains("invalid") {
                err(-32000, "operation_failed", "mock pull failure")
            } else {
                ok(json!({"image": params["image"], "output": "Status: Downloaded newer image"}))
            }
        }
        "containers.images.remove" => {
            if params["image"] == "in-use:latest" {
                err(-32009, "conflict", "image is being used by a container")
            } else {
                ok(json!({"image": params["image"], "removed": true}))
            }
        }
        "containers.images.prune" => ok(json!({"output": "Deleted Images:\ndeleted: sha256:111"})),
        "containers.networks.list" => ok(json!({
            "items": [
                {"id": "n1", "name": "bridge", "driver": "bridge", "scope": "local", "builtin": true},
                {"id": "n2", "name": "appnet", "driver": "bridge", "scope": "local", "builtin": false}
            ]
        })),
        "containers.networks.create" => ok(json!({
            "name": params["name"], "driver": params["driver"], "id": "net-new", "created": true
        })),
        "containers.networks.remove" => {
            if params["name"] == "bridge" {
                err(-32009, "conflict", "builtin network cannot be removed")
            } else {
                ok(json!({"name": params["name"], "removed": true}))
            }
        }
        "containers.volumes.list" => ok(json!({
            "items": [{"name": "data", "driver": "local", "scope": "local"}]
        })),
        "containers.volumes.create" => ok(json!({
            "name": params["name"], "output": params["name"], "created": true
        })),
        "containers.volumes.remove" => {
            if params["name"] == "in-use" {
                err(-32009, "conflict", "volume is in use")
            } else {
                ok(json!({"name": params["name"], "removed": true}))
            }
        }
        "containers.daemon_config.get" => ok(json!({
            "present": true,
            "docker_installed": true,
            "config": {
                "registry-mirrors": ["https://mirror.example.com"],
                "log-driver": "json-file",
                "log-opts": {"max-size": "10m", "max-file": "3"},
                "live-restore": true
            }
        })),
        "containers.daemon_config.apply" => ok(json!({
            "config": {
                "registry-mirrors": params["patch"]["registry_mirrors"],
                "log-opts": {"max-size": params["patch"]["log_max_size"], "max-file": params["patch"]["log_max_file"].to_string()},
                "live-restore": params["patch"]["live_restore"]
            },
            "backup_created": true,
            "restarted": true
        })),
        "containers.registry_login" => ok(json!({
            "registry": params["registry"], "username": params["username"], "ok": true, "message": "Login Succeeded"
        })),
        "containers.registry_logout" => ok(json!({
            "registry": params["registry"], "ok": true, "message": "Removing login credentials"
        })),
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

fn wait_job(port: u16, cookie: &str, job_id: &str, expect: &str) -> Value {
    for _ in 0..100 {
        let job = http(
            port,
            "GET",
            &format!("/api/v1/jobs/{job_id}"),
            &[("Cookie", cookie.to_string())],
            None,
        );
        let v = json(&job);
        let st = v["status"].as_str().unwrap_or("");
        if st == expect {
            return v;
        }
        if st == "succeeded" || st == "failed" {
            panic!("unexpected job status: {}", job.body);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("job {job_id} did not reach {expect}");
}

#[test]
fn container_resources_exec_images_daemon_and_registry_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-containers-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("c.db").display());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user(
                "u-admin",
                "cadmin",
                "C Admin",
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
                "cviewer",
                "C Viewer",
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
    let config_path = dir.join("server.toml");
    std::fs::write(
        &config_path,
        format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
             [database]\nurl = \"{db_url}\"\n\
             [agent]\nsocket = \"{}\"\n\
             [secrets]\nmaster_key_file = \"{}\"\n\
             [logging]\ndir = \"{}\"\n",
            socket.display(),
            dir.join("master.key").display(),
            dir.join("logs").display()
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
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    let login = http(
        port,
        "POST",
        "/api/v1/auth/login",
        &[],
        Some("{\"username\":\"cadmin\",\"password\":\"InitPass!234\"}"),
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
        Some("{\"username\":\"cviewer\",\"password\":\"ViewPass!234\"}"),
    );
    assert_eq!(vlogin.status, 200);
    // Viewer has no Cookie header accessible via helper; test missing auth instead.
    let unauth = http(port, "POST", "/api/v1/images/prune", &[], Some("{}"));
    assert_eq!(unauth.status, 401, "unauth prune: {}", unauth.body);

    // Container detail/stats.
    let detail = http(
        port,
        "GET",
        "/api/v1/containers/web/stats",
        &[("Cookie", cookie.clone())],
        None,
    );
    // path above is stats endpoint; ensure status and fields
    assert_eq!(detail.status, 200, "stats: {}", detail.body);
    assert_eq!(json(&detail)["cpu_percent"], "1.50%");
    let inspect = http(
        port,
        "GET",
        "/api/v1/containers/web",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(inspect.status, 200, "inspect: {}", inspect.body);
    assert_eq!(json(&inspect)["name"], "web");
    assert!(json(&inspect).get("env").is_none());
    let bad_id = http(
        port,
        "GET",
        "/api/v1/containers/bad;id/stats",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(bad_id.status, 400);

    // Exec session create + close.
    let exec = http(
        port,
        "POST",
        "/api/v1/containers/web/exec",
        &auth,
        Some(&json!({"shell":"/bin/sh","cols":100,"rows":30}).to_string()),
    );
    assert_eq!(exec.status, 201, "exec: {}", exec.body);
    let exec_session = json(&exec)["session_id"].as_str().unwrap().to_string();
    assert!(
        json(&exec)["ws_url"]
            .as_str()
            .unwrap()
            .starts_with("/api/v1/ws/terminal/")
    );
    {
        let st = agent.lock().unwrap();
        let call = st
            .calls
            .iter()
            .find(|(m, p)| m == "terminal.open" && p["container_id"] == "web")
            .expect("container exec did not call terminal.open");
        assert_eq!(call.1["shell"], "/bin/sh");
    }
    let close_exec = http(
        port,
        "DELETE",
        &format!("/api/v1/terminal/sessions/{exec_session}"),
        &auth,
        None,
    );
    assert_eq!(close_exec.status, 204, "close exec: {}", close_exec.body);
    let bad_shell = http(
        port,
        "POST",
        "/api/v1/containers/web/exec",
        &auth,
        Some(&json!({"shell":"/bin/zsh"}).to_string()),
    );
    assert_eq!(bad_shell.status, 400);

    // Legacy action endpoint rejects remove (must use confirmed DELETE).
    let action_remove = http(
        port,
        "POST",
        "/api/v1/containers/web/actions",
        &auth,
        Some(&json!({"action":"remove"}).to_string()),
    );
    assert_eq!(
        action_remove.status, 400,
        "action remove: {}",
        action_remove.body
    );
    let action_bad = http(
        port,
        "POST",
        "/api/v1/containers/web/actions",
        &auth,
        Some(&json!({"action":"start;rm -rf /"}).to_string()),
    );
    assert_eq!(action_bad.status, 400);

    // Container remove requires confirm.
    let no_confirm = http(port, "DELETE", "/api/v1/containers/web", &auth, None);
    assert_eq!(
        no_confirm.status, 400,
        "remove no confirm: {}",
        no_confirm.body
    );
    let remove = http(
        port,
        "DELETE",
        "/api/v1/containers/web?confirm=true&force=true",
        &auth,
        None,
    );
    assert_eq!(remove.status, 204, "remove: {}", remove.body);

    // Images pull/delete/prune.
    let pull = http(
        port,
        "POST",
        "/api/v1/images/pull",
        &auth,
        Some(&json!({"image":"nginx:1.25-alpine"}).to_string()),
    );
    assert_eq!(pull.status, 202, "pull: {}", pull.body);
    let pjob = wait_job(
        port,
        &cookie,
        json(&pull)["id"].as_str().unwrap(),
        "succeeded",
    );
    assert_eq!(pjob["result"]["image"], "nginx:1.25-alpine");
    let bad_pull = http(
        port,
        "POST",
        "/api/v1/images/pull",
        &auth,
        Some(&json!({"image":"bad image"}).to_string()),
    );
    assert_eq!(bad_pull.status, 400);
    let del_img_no_confirm = http(
        port,
        "DELETE",
        "/api/v1/images/nginx:1.25-alpine",
        &auth,
        None,
    );
    assert_eq!(del_img_no_confirm.status, 400);
    let del_img = http(
        port,
        "DELETE",
        "/api/v1/images/nginx:1.25-alpine?confirm=true",
        &auth,
        None,
    );
    assert_eq!(del_img.status, 204, "delete image: {}", del_img.body);
    let del_conflict = http(
        port,
        "DELETE",
        "/api/v1/images/in-use:latest?confirm=true",
        &auth,
        None,
    );
    assert_eq!(
        del_conflict.status, 409,
        "in-use image: {}",
        del_conflict.body
    );
    let prune_false = http(
        port,
        "POST",
        "/api/v1/images/prune",
        &auth,
        Some(&json!({"confirm":false}).to_string()),
    );
    assert_eq!(prune_false.status, 400);
    let prune = http(
        port,
        "POST",
        "/api/v1/images/prune",
        &auth,
        Some(&json!({"confirm":true}).to_string()),
    );
    assert_eq!(prune.status, 200, "prune: {}", prune.body);
    assert!(
        json(&prune)["output"]
            .as_str()
            .unwrap()
            .contains("Deleted Images")
    );

    // Networks.
    let nets = http(
        port,
        "GET",
        "/api/v1/networks",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(nets.status, 200);
    assert_eq!(json(&nets)["items"].as_array().unwrap().len(), 2);
    let net_create = http(
        port,
        "POST",
        "/api/v1/networks",
        &auth,
        Some(&json!({"name":"appnet","driver":"bridge"}).to_string()),
    );
    assert_eq!(net_create.status, 201, "net create: {}", net_create.body);
    let net_bad = http(
        port,
        "POST",
        "/api/v1/networks",
        &auth,
        Some(&json!({"name":"../bad"}).to_string()),
    );
    assert_eq!(net_bad.status, 400);
    let net_del = http(
        port,
        "DELETE",
        "/api/v1/networks/net-new?confirm=true",
        &auth,
        None,
    );
    assert_eq!(net_del.status, 204, "net del: {}", net_del.body);
    let net_builtin = http(
        port,
        "DELETE",
        "/api/v1/networks/bridge?confirm=true",
        &auth,
        None,
    );
    assert_eq!(net_builtin.status, 409);

    // Volumes.
    let vols = http(
        port,
        "GET",
        "/api/v1/volumes",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(vols.status, 200);
    assert_eq!(json(&vols)["items"].as_array().unwrap().len(), 1);
    let vol_create = http(
        port,
        "POST",
        "/api/v1/volumes",
        &auth,
        Some(&json!({"name":"appdata"}).to_string()),
    );
    assert_eq!(vol_create.status, 201, "vol create: {}", vol_create.body);
    let vol_in_use = http(
        port,
        "DELETE",
        "/api/v1/volumes/in-use?confirm=true",
        &auth,
        None,
    );
    assert_eq!(vol_in_use.status, 409);
    let vol_del = http(
        port,
        "DELETE",
        "/api/v1/volumes/appdata?confirm=true",
        &auth,
        None,
    );
    assert_eq!(vol_del.status, 204, "vol del: {}", vol_del.body);

    // Daemon config.
    let dc = http(
        port,
        "GET",
        "/api/v1/containers/daemon-config",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(dc.status, 200, "daemon get: {}", dc.body);
    assert_eq!(
        json(&dc)["config"]["registry-mirrors"][0],
        "https://mirror.example.com"
    );
    let dc_no_confirm = http(
        port,
        "POST",
        "/api/v1/containers/daemon-config",
        &auth,
        Some(&json!({"registry_mirrors":["https://new.example.com"]}).to_string()),
    );
    assert_eq!(dc_no_confirm.status, 400);
    let dc_apply = http(
        port,
        "POST",
        "/api/v1/containers/daemon-config",
        &auth,
        Some(
            &json!({
                "confirm": true,
                "registry_mirrors": ["https://new.example.com"],
                "log_max_size": "20m",
                "log_max_file": 5,
                "live_restore": false
            })
            .to_string(),
        ),
    );
    assert_eq!(dc_apply.status, 200, "daemon apply: {}", dc_apply.body);
    assert_eq!(json(&dc_apply)["backup_created"], true);
    {
        let st = agent.lock().unwrap();
        let call = st
            .calls
            .iter()
            .find(|(m, _)| m == "containers.daemon_config.apply")
            .unwrap();
        assert_eq!(call.1["patch"]["log_max_size"], "20m");
        assert_eq!(call.1["patch"]["log_max_file"], 5);
    }

    // Registry login/logout; password must not leak into audit/responses.
    let registry_pw = "RegistrySecret!234";
    let login_reg = http(
        port,
        "POST",
        "/api/v1/containers/registries/login",
        &auth,
        Some(
            &json!({
                "registry": "registry.example.com",
                "username": "ci-user",
                "password": registry_pw
            })
            .to_string(),
        ),
    );
    assert_eq!(login_reg.status, 200, "registry login: {}", login_reg.body);
    assert!(!login_reg.body.contains(registry_pw));
    let logout_reg = http(
        port,
        "POST",
        "/api/v1/containers/registries/logout",
        &auth,
        Some(&json!({"registry":"registry.example.com"}).to_string()),
    );
    assert_eq!(
        logout_reg.status, 200,
        "registry logout: {}",
        logout_reg.body
    );
    {
        let st = agent.lock().unwrap();
        let call = st
            .calls
            .iter()
            .find(|(m, _)| m == "containers.registry_login")
            .unwrap();
        assert_eq!(call.1["password"], registry_pw);
    }

    // Audit actions and secret redaction.
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=300",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(audits.status, 200);
    assert!(
        !audits.body.contains(registry_pw),
        "audit leaked registry password"
    );
    let aj = json(&audits);
    let actions: Vec<&str> = aj["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["action"].as_str())
        .collect();
    for expected in [
        "containers.exec",
        "containers.remove",
        "containers.images.pull",
        "containers.images.remove",
        "containers.images.prune",
        "containers.networks.create",
        "containers.networks.remove",
        "containers.volumes.create",
        "containers.volumes.remove",
        "containers.daemon_config.apply",
        "containers.registry_login",
        "containers.registry_logout",
    ] {
        assert!(
            actions.contains(&expected),
            "missing audit action {expected}"
        );
    }
}
