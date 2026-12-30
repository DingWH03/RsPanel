use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_proto::{AgentHealth, RpcResponse};
use rspanel_storage::{AccessEventRow, Store};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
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
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let payload = body.unwrap_or("");
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    req.push_str(payload);
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("header terminator");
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

fn json(r: &Resp) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("bad json {e}: {}", r.body))
}

fn hash_password(password: &str) -> String {
    let mut salt_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes).unwrap();
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .unwrap()
        .to_string()
}

fn read_sse_until(
    port: u16,
    path: &str,
    cookie: &str,
    needles: &[&str],
    timeout: Duration,
) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("sse connect");
    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nCookie: {cookie}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut acc = String::new();
    let mut buf = [0u8; 4096];
    let started = Instant::now();
    while started.elapsed() < timeout {
        if needles.iter().all(|n| acc.contains(n)) {
            break;
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => acc.push_str(&String::from_utf8_lossy(&buf[..n])),
            Err(_) => {}
        }
    }
    acc
}

struct FakeAgent {
    stop: Arc<AtomicBool>,
    calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    handle: Option<JoinHandle<()>>,
    socket: PathBuf,
}

impl Drop for FakeAgent {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.socket);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn start_agent(socket: PathBuf) -> FakeAgent {
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let st = stop.clone();
    let calls_t = calls.clone();
    let handle = std::thread::spawn(move || {
        while !st.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = handle_conn(&mut stream, &calls_t);
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    FakeAgent {
        stop,
        calls,
        handle: Some(handle),
        socket,
    }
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

fn handle_conn(
    stream: &mut UnixStream,
    calls: &Arc<Mutex<Vec<(String, serde_json::Value)>>>,
) -> std::io::Result<()> {
    let Some((method, path, body)) = read_req(stream) else {
        return Ok(());
    };
    if method == "GET" && path == "/health/v1" {
        let health = AgentHealth {
            protocol: "rspanel-agent-rpc".into(),
            protocol_version: "1".into(),
            agent_version: "0.1.0".into(),
            build: "test".into(),
            host_id: "local".into(),
            boot_id: "boot".into(),
            os: serde_json::json!({"id":"debian"}),
            arch: "arm64".into(),
            min_server_version: "0.1.0".into(),
            max_server_version: "0.2.0".into(),
            capabilities: serde_json::json!({"logs": 1}),
        };
        write_resp(stream, &serde_json::to_string(&health).unwrap());
        return Ok(());
    }
    let req: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let id = req["id"].as_str().unwrap_or("").to_string();
    let rpc_method = req["method"].as_str().unwrap_or("").to_string();
    let params = req["params"].clone();
    calls
        .lock()
        .unwrap()
        .push((rpc_method.clone(), params.clone()));
    let response = match rpc_method.as_str() {
        "logs.panel.follow" => {
            let cursor = params["cursor"].as_str().unwrap_or("");
            let value = if cursor.is_empty() {
                serde_json::json!({
                    "source": "server",
                    "lines": [
                        "{\"level\":\"INFO\",\"message\":\"first-line\"}",
                        "{\"level\":\"ERROR\",\"message\":\"second-line\"}"
                    ],
                    "cursor": "1:20",
                    "reset": false
                })
            } else if cursor == "1:20" {
                serde_json::json!({
                    "source": "server",
                    "lines": ["{\"level\":\"INFO\",\"message\":\"third-line\"}"],
                    "cursor": "1:40",
                    "reset": false
                })
            } else {
                serde_json::json!({
                    "source": "server",
                    "lines": [],
                    "cursor": "1:40",
                    "reset": false
                })
            };
            serde_json::to_string(&RpcResponse::ok(id, value)).unwrap()
        }
        "logs.site.prune" => serde_json::to_string(&RpcResponse::ok(
            id,
            serde_json::json!({"ok": true, "removed": 2, "bytes": 1234, "older_than_days": params["older_than_days"]}),
        ))
        .unwrap(),
        "host.metrics.snapshot" => {
            serde_json::to_string(&RpcResponse::err(&id, -32000, "operation_failed", "offline", None))
                .unwrap()
        }
        _ => serde_json::to_string(&RpcResponse::err(
            &id,
            -32601,
            "method_not_found",
            "unknown method",
            None,
        ))
        .unwrap(),
    };
    write_resp(stream, &response);
    Ok(())
}

#[test]
fn log_stream_stats_and_site_cleanup_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-logs-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("logs.db").display());
    let hash = hash_password("InitPass!234");
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user("l-admin", "ladmin", "Logs Admin", None, &hash, "active")
            .await
            .unwrap();
        store
            .assign_role("l-admin", "role-super-admin")
            .await
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        for (id, ts, kind, result, user) in [
            ("le1", now - 3_600_000, "panel_login", "success", "admin"),
            (
                "le2",
                now - 7_200_000,
                "panel_login_failed",
                "failure",
                "admin",
            ),
            (
                "le3",
                now - 86_400_000,
                "ssh_login_failed",
                "failure",
                "root",
            ),
        ] {
            store
                .insert_access_event(&AccessEventRow {
                    id: id.into(),
                    ts,
                    host_id: "local".into(),
                    kind: kind.into(),
                    username: Some(user.into()),
                    source_ip: Some("10.0.0.1".into()),
                    source_port: Some(22),
                    target: None,
                    result: result.into(),
                    session_ref: None,
                    request_id: None,
                    detail: Some(serde_json::json!({"reason": "test"})),
                })
                .await
                .unwrap();
        }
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
    let mut ready = false;
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ready);

    let login = http(
        port,
        "POST",
        "/api/v1/auth/login",
        &[],
        Some("{\"username\":\"ladmin\",\"password\":\"InitPass!234\"}"),
    );
    assert_eq!(login.status, 200, "login: {}", login.body);
    let cookie = login
        .headers
        .iter()
        .find(|(k, _)| k == "set-cookie")
        .map(|(_, v)| v.split(';').next().unwrap().to_string())
        .unwrap();
    let csrf = json(&login)["csrf_token"].as_str().unwrap().to_string();
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf)];

    let stats = http(
        port,
        "GET",
        "/api/v1/hosts/local/access-events/stats?days=7",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(stats.status, 200, "stats: {}", stats.body);
    let stats_json = json(&stats);
    assert_eq!(stats_json["total"], 4);
    assert_eq!(stats_json["failures"], 2);
    assert_eq!(stats_json["daily"].as_array().unwrap().len(), 7);
    let kinds = stats_json["by_kind"].as_array().unwrap();
    assert!(
        kinds
            .iter()
            .any(|k| k["kind"] == "panel_login_failed" && k["count"] == 1)
    );
    assert!(
        kinds
            .iter()
            .any(|k| k["kind"] == "ssh_login_failed" && k["count"] == 1)
    );

    // SSE panel follow emits initial tail and then incremental lines.
    let sse = read_sse_until(
        port,
        "/api/v1/hosts/local/logs/stream?target=panel&source=server&lines=10",
        &cookie,
        &["first-line", "third-line"],
        Duration::from_secs(6),
    );
    assert!(
        sse.contains("200 OK"),
        "sse status: {}",
        &sse[..sse.len().min(300)]
    );
    assert!(sse.contains("first-line"), "sse missing first: {sse}");
    assert!(sse.contains("second-line"));
    assert!(
        sse.contains("third-line"),
        "sse missing incremental line: {sse}"
    );
    assert!(sse.contains("\"target\":\"panel\""));

    // SSE filter q=third drops first/second while still following cursor.
    let sse_filtered = read_sse_until(
        port,
        "/api/v1/hosts/local/logs/stream?target=panel&source=server&lines=10&q=third",
        &cookie,
        &["third-line"],
        Duration::from_secs(6),
    );
    assert!(sse_filtered.contains("third-line"));
    assert!(!sse_filtered.contains("first-line"));

    let bad_stream = http(
        port,
        "GET",
        "/api/v1/hosts/local/logs/stream?target=bogus",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(bad_stream.status, 400);

    let cleanup = http(
        port,
        "POST",
        "/api/v1/hosts/local/logs/cleanup",
        &auth,
        Some("{\"target\":\"site_logs\",\"confirm\":true,\"older_than_days\":7}"),
    );
    assert_eq!(cleanup.status, 200, "cleanup: {}", cleanup.body);
    let cj = json(&cleanup);
    assert_eq!(cj["ok"], true);
    assert_eq!(cj["result"]["removed"], 2);
    assert_eq!(cj["result"]["older_than_days"], 7);
    let calls = agent.calls.lock().unwrap();
    assert!(
        calls
            .iter()
            .any(|(m, p)| m == "logs.site.prune" && p["older_than_days"] == 7)
    );
}
