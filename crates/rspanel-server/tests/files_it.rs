use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use base64::Engine;
use rand::RngCore;
use rspanel_proto::{AgentHealth, FileReadResponse, FileStat, RpcResponse};
use rspanel_storage::Store;
use serde_json::{Value, json};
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
    body: Option<&[u8]>,
) -> Resp {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let payload = body.unwrap_or(b"");
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !payload.is_empty() {
        let ct = if payload.starts_with(b"{") {
            "application/json"
        } else {
            "application/octet-stream"
        };
        req.push_str(&format!("Content-Type: {ct}\r\n"));
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    let mut raw_req = req.into_bytes();
    raw_req.extend_from_slice(payload);
    stream.write_all(&raw_req).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("header terminator");
    let head = String::from_utf8_lossy(&raw[..pos]).to_string();
    let body = raw[pos + 4..].to_vec();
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
        body: String::from_utf8_lossy(&body).to_string(),
    }
}

fn header<'a>(r: &'a Resp, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn json(r: &Resp) -> Value {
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

fn ws_handshake(port: u16, path: &str, cookie: &str, origin: Option<&str>) -> u16 {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nCookie: {cookie}\r\n"
    );
    if let Some(o) = origin {
        req.push_str(&format!("Origin: {o}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(3) {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let head = String::from_utf8_lossy(&buf);
    head.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

struct FakeAgent {
    stop: Arc<AtomicBool>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    uploaded: Arc<Mutex<Vec<u8>>>,
    max_upload: Arc<Mutex<u64>>,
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
    let uploaded = Arc::new(Mutex::new(Vec::new()));
    let max_upload = Arc::new(Mutex::new(1024 * 1024u64));
    let st = stop.clone();
    let calls_t = calls.clone();
    let uploaded_t = uploaded.clone();
    let max_t = max_upload.clone();
    let handle = std::thread::spawn(move || {
        while !st.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = handle_conn(&mut stream, &calls_t, &uploaded_t, &max_t);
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
        uploaded,
        max_upload,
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

fn file_stat(path: &str, size: u64, etag: &str) -> FileStat {
    FileStat {
        path: path.to_string(),
        kind: "file".into(),
        size,
        mode: 0o644,
        mtime_ms: 1_700_000_000_000,
        uid: 0,
        gid: 0,
        etag: etag.to_string(),
    }
}

fn handle_conn(
    stream: &mut UnixStream,
    calls: &Arc<Mutex<Vec<(String, Value)>>>,
    uploaded: &Arc<Mutex<Vec<u8>>>,
    max_upload: &Arc<Mutex<u64>>,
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
            os: json!({"id":"debian"}),
            arch: "arm64".into(),
            min_server_version: "0.1.0".into(),
            max_server_version: "0.2.0".into(),
            capabilities: json!({"files":1,"terminal":1}),
        };
        write_resp(stream, &serde_json::to_string(&health).unwrap());
        return Ok(());
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
    let id = req["id"].as_str().unwrap_or("").to_string();
    let rpc_method = req["method"].as_str().unwrap_or("").to_string();
    let params = req["params"].clone();
    calls
        .lock()
        .unwrap()
        .push((rpc_method.clone(), params.clone()));
    let ok = |value: Value| serde_json::to_string(&RpcResponse::ok(&id, value)).unwrap();
    let err = |code: i32, name: &str, msg: &str| {
        serde_json::to_string(&RpcResponse::err(&id, code, name, msg, None)).unwrap()
    };
    let response = match rpc_method.as_str() {
        "files.upload.begin" => {
            uploaded.lock().unwrap().clear();
            ok(json!({"upload_id":"up1","max_bytes":*max_upload.lock().unwrap()}))
        }
        "files.upload.chunk" => {
            let content = params["content_base64"].as_str().unwrap_or("");
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(content)
                .unwrap_or_default();
            let expected_offset = uploaded.lock().unwrap().len() as u64;
            if params["offset"].as_u64().unwrap_or(0) != expected_offset {
                err(-32602, "invalid_argument", "offset mismatch")
            } else {
                uploaded.lock().unwrap().extend_from_slice(&bytes);
                ok(json!({"upload_id":"up1","received":uploaded.lock().unwrap().len()}))
            }
        }
        "files.upload.finish" => {
            let size = uploaded.lock().unwrap().len() as u64;
            let stat = file_stat("/tmp/a.bin", size, "etag-uploaded");
            ok(serde_json::to_value(stat).unwrap())
        }
        "files.upload.abort" => ok(json!({"upload_id":"up1","ok":true})),
        "files.stat" => {
            if params["path"] == "/tmp/a.bin" {
                ok(serde_json::to_value(file_stat("/tmp/a.bin", 10, "etag-1")).unwrap())
            } else {
                err(-32004, "not_found", "file not found")
            }
        }
        "files.read" => {
            if params["path"] != "/tmp/a.bin" {
                err(-32004, "not_found", "file not found")
            } else {
                let content = b"0123456789";
                let offset = params["offset"].as_u64().unwrap_or(0) as usize;
                let length = params["length"].as_u64().unwrap_or(10) as usize;
                let start = offset.min(content.len());
                let end = (start + length).min(content.len());
                let slice = &content[start..end];
                let resp = FileReadResponse {
                    path: "/tmp/a.bin".into(),
                    size: content.len() as u64,
                    offset: offset as u64,
                    length: slice.len() as u64,
                    content_base64: base64::engine::general_purpose::STANDARD.encode(slice),
                    etag: "etag-1".into(),
                };
                ok(serde_json::to_value(resp).unwrap())
            }
        }
        "files.archive" | "files.extract" => {
            ok(json!({"ok":true,"destination":params["destination"]}))
        }
        "terminal.open" => {
            if params["shell"] == "/tmp/evil" {
                err(-32602, "invalid_argument", "shell not allowed")
            } else {
                ok(json!({
                    "stream_id": "stream-1",
                    "socket_path": "/tmp/rspanel-does-not-exist.sock",
                    "cols": params["cols"],
                    "rows": params["rows"]
                }))
            }
        }
        "terminal.close" => ok(json!({"ok":true,"stream_id":params["stream_id"]})),
        "host.metrics.snapshot" => err(-32000, "operation_failed", "offline"),
        _ => err(-32601, "method_not_found", "unknown method"),
    };
    write_resp(stream, &response);
    Ok(())
}

#[test]
fn files_streaming_range_archive_and_terminal_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-files-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("files.db").display());
    let hash = hash_password("InitPass!234");
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user("f-admin", "fadmin", "Files Admin", None, &hash, "active")
            .await
            .unwrap();
        store
            .assign_role("f-admin", "role-super-admin")
            .await
            .unwrap();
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
             [logging]\ndir = \"{}\"\n\
             [terminal]\nmax_sessions_per_user = 1\nidle_timeout_minutes = 30\nmax_session_hours = 8\n",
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
        Some(b"{\"username\":\"fadmin\",\"password\":\"InitPass!234\"}"),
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

    // Streaming upload: server chunks body through agent upload session.
    let upload = http(
        port,
        "PUT",
        "/api/v1/files/content?path=/tmp/a.bin&host_id=local",
        &auth,
        Some(b"hello world"),
    );
    assert_eq!(upload.status, 200, "upload: {}", upload.body);
    let up_json = json(&upload);
    assert_eq!(up_json["size"], 11);
    assert_eq!(&*agent.uploaded.lock().unwrap(), b"hello world");
    {
        let calls = agent.calls.lock().unwrap();
        assert!(calls.iter().any(|(m, _)| m == "files.upload.begin"));
        assert!(calls.iter().any(|(m, _)| m == "files.upload.chunk"));
        assert!(calls.iter().any(|(m, _)| m == "files.upload.finish"));
    }

    // Oversize upload is rejected and aborted cleanly.
    *agent.max_upload.lock().unwrap() = 4;
    let too_big = http(
        port,
        "PUT",
        "/api/v1/files/content?path=/tmp/a.bin&host_id=local",
        &auth,
        Some(b"123456"),
    );
    assert_eq!(too_big.status, 413, "too big: {}", too_big.body);
    assert!(
        agent
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "files.upload.abort")
    );
    *agent.max_upload.lock().unwrap() = 1024 * 1024;

    // Streaming download with ETag, Range and 304 handling.
    let download = http(
        port,
        "GET",
        "/api/v1/files/content?path=/tmp/a.bin&host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(download.status, 200, "download: {}", download.body);
    assert_eq!(download.body, "0123456789");
    assert_eq!(header(&download, "accept-ranges"), Some("bytes"));
    assert_eq!(header(&download, "etag"), Some("\"etag-1\""));
    assert_eq!(header(&download, "content-length"), Some("10"));

    let part = http(
        port,
        "GET",
        "/api/v1/files/content?path=/tmp/a.bin&host_id=local",
        &[("Cookie", cookie.clone()), ("Range", "bytes=2-5".into())],
        None,
    );
    assert_eq!(part.status, 206, "range: {}", part.body);
    assert_eq!(part.body, "2345");
    assert_eq!(header(&part, "content-range"), Some("bytes 2-5/10"));
    assert_eq!(header(&part, "content-length"), Some("4"));

    let suffix = http(
        port,
        "GET",
        "/api/v1/files/content?path=/tmp/a.bin&host_id=local",
        &[("Cookie", cookie.clone()), ("Range", "bytes=-3".into())],
        None,
    );
    assert_eq!(suffix.status, 206);
    assert_eq!(suffix.body, "789");

    let invalid = http(
        port,
        "GET",
        "/api/v1/files/content?path=/tmp/a.bin&host_id=local",
        &[("Cookie", cookie.clone()), ("Range", "bytes=50-".into())],
        None,
    );
    assert_eq!(invalid.status, 416);
    assert_eq!(header(&invalid, "content-range"), Some("bytes */10"));

    let not_modified = http(
        port,
        "GET",
        "/api/v1/files/content?path=/tmp/a.bin&host_id=local",
        &[
            ("Cookie", cookie.clone()),
            ("If-None-Match", "\"etag-1\"".into()),
        ],
        None,
    );
    assert_eq!(not_modified.status, 304);
    assert!(not_modified.body.is_empty());

    // Archive / extract endpoints.
    let archive = http(
        port,
        "POST",
        "/api/v1/files/archive",
        &auth,
        Some(
            b"{\"host_id\":\"local\",\"paths\":[\"/tmp/a.bin\"],\"destination\":\"/tmp/a.tar.gz\"}",
        ),
    );
    assert_eq!(archive.status, 200, "archive: {}", archive.body);
    let extract = http(
        port,
        "POST",
        "/api/v1/files/extract",
        &auth,
        Some(b"{\"host_id\":\"local\",\"archive\":\"/tmp/a.tar.gz\",\"destination\":\"/tmp/out\"}"),
    );
    assert_eq!(extract.status, 200, "extract: {}", extract.body);

    // Terminal creation: whitelist error, per-user concurrency limit, stream_id close.
    let bad_shell = http(
        port,
        "POST",
        "/api/v1/terminal/sessions",
        &auth,
        Some(b"{\"host_id\":\"local\",\"cols\":80,\"rows\":24,\"shell\":\"/tmp/evil\"}"),
    );
    assert_eq!(bad_shell.status, 400, "bad shell: {}", bad_shell.body);
    let first = http(
        port,
        "POST",
        "/api/v1/terminal/sessions",
        &auth,
        Some(b"{\"host_id\":\"local\",\"cols\":80,\"rows\":24}"),
    );
    assert_eq!(first.status, 201, "terminal create: {}", first.body);
    let session_id = json(&first)["session_id"].as_str().unwrap().to_string();
    let limited = http(
        port,
        "POST",
        "/api/v1/terminal/sessions",
        &auth,
        Some(b"{\"host_id\":\"local\",\"cols\":80,\"rows\":24}"),
    );
    assert_eq!(limited.status, 409, "limit: {}", limited.body);
    assert_eq!(json(&limited)["code"], "session_limit");

    // WebSocket origin validation: missing or foreign Origin rejected, same-origin accepted.
    let ws_path = format!("/api/v1/ws/terminal/{session_id}");
    let no_origin = ws_handshake(port, &ws_path, &cookie, None);
    assert_eq!(no_origin, 403);
    let bad_origin = ws_handshake(port, &ws_path, &cookie, Some("http://evil.example"));
    assert_eq!(bad_origin, 403);
    let good_origin = ws_handshake(
        port,
        &ws_path,
        &cookie,
        Some(&format!("http://127.0.0.1:{port}")),
    );
    assert_eq!(good_origin, 101, "same-origin ws: {good_origin}");

    // Wait until bridge cleanup closed the mock terminal; then map should be empty.
    std::thread::sleep(Duration::from_millis(300));
    let after = http(
        port,
        "POST",
        "/api/v1/terminal/sessions",
        &auth,
        Some(b"{\"host_id\":\"local\",\"cols\":80,\"rows\":24}"),
    );
    assert_eq!(after.status, 201, "after ws cleanup: {}", after.body);
    let after_id = json(&after)["session_id"].as_str().unwrap().to_string();
    let close = http(
        port,
        "DELETE",
        &format!("/api/v1/terminal/sessions/{after_id}"),
        &auth,
        None,
    );
    assert_eq!(close.status, 204, "terminal close: {}", close.body);
    {
        let calls = agent.calls.lock().unwrap();
        let closed_streams: Vec<String> = calls
            .iter()
            .filter(|(m, _)| m == "terminal.close")
            .filter_map(|(_, p)| p["stream_id"].as_str().map(str::to_string))
            .collect();
        assert!(
            closed_streams.iter().any(|s| s == "stream-1"),
            "agent terminal.close must use stream_id, got {closed_streams:?}"
        );
    }

    // Audit trail includes upload/download/archive/extract and terminal lifecycle.
    std::thread::sleep(Duration::from_millis(200));
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=100",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(audits.status, 200);
    let items = json(&audits)["items"].as_array().unwrap().clone();
    let actions: Vec<&str> = items.iter().filter_map(|i| i["action"].as_str()).collect();
    for needed in [
        "files.write",
        "files.download",
        "files.archive",
        "files.extract",
        "terminal.open",
        "terminal.close",
    ] {
        assert!(actions.contains(&needed), "missing audit action {needed}");
    }
}
