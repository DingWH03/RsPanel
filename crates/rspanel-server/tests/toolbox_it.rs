use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_proto::RpcResponse;
use rspanel_storage::{AuditRow, Store};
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
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    Resp { status, body }
}
fn json(r: &Resp) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("bad json {e}: {}", r.body))
}

struct FakeState {
    calls: Vec<(String, Value)>,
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
    let mut len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    while buf.len() < header_end + 4 + len {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    let body = buf[header_end + 4..buf.len().min(header_end + 4 + len)].to_vec();
    Some((method, path, body))
}

fn write_resp(stream: &mut UnixStream, body: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn start_agent(socket: PathBuf) -> Arc<Mutex<FakeState>> {
    let listener = UnixListener::bind(&socket).unwrap();
    let state = Arc::new(Mutex::new(FakeState { calls: Vec::new() }));
    let st = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = handle(&mut stream, &st);
        }
    });
    state
}

fn handle(stream: &mut UnixStream, state: &Arc<Mutex<FakeState>>) -> std::io::Result<()> {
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
        "host.toolbox.info" => ok(json!({
            "hostname": "testhost",
            "os": "Debian GNU/Linux 12",
            "kernel": "6.1.0-test",
            "uptime_secs": 12345,
            "timezone": "UTC",
            "reboot_required": false,
            "journal_disk_usage": "Archived and active journals take up 1.0M.",
            "journalctl_available": true,
            "docker_cli_available": true
        })),
        "host.timezone.set" => ok(
            json!({"timezone": params["timezone"], "timezone_now": params["timezone"], "ok": true}),
        ),
        "host.journal.vacuum" => {
            ok(json!({"days": params["days"], "output": "Vacuuming done, freed 0B", "ok": true}))
        }
        "host.docker.prune" => {
            ok(json!({"kind": params["kind"], "output": "Total reclaimed space: 0B", "ok": true}))
        }
        "host.updates.check" => ok(
            json!({"manager": "apt", "available": true, "count": 2, "packages": ["curl/noble-updates", "openssl/noble"], "truncated": false}),
        ),
        _ => err(-32601, "method_not_found", "unknown method"),
    };
    write_resp(stream, &response);
    Ok(())
}

fn hash_password(pw: &str) -> String {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let salt = SaltString::encode_b64(&salt).unwrap();
    Argon2::default()
        .hash_password(pw.as_bytes(), &salt)
        .unwrap()
        .to_string()
}

fn login(port: u16, user: &str, pass: &str) -> (String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let body = format!("{{\"username\":\"{user}\",\"password\":\"{pass}\"}}");
    let req = format!(
        "POST /api/v1/auth/login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    let pos = raw.find("\r\n\r\n").unwrap();
    let head = &raw[..pos];
    let cookie = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.eq_ignore_ascii_case("set-cookie") {
                Some(v.trim())
            } else {
                None
            }
        })
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let v: Value = serde_json::from_str(&raw[pos + 4..]).unwrap();
    (cookie, v["csrf_token"].as_str().unwrap().to_string())
}

#[test]
fn host_toolbox_validation_permissions_and_audit_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-toolbox-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("toolbox.db").display());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user(
                "u-admin",
                "tadmin",
                "T Admin",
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
                "tviewer",
                "T Viewer",
                None,
                &hash_password("ViewPass!234"),
                "active",
            )
            .await
            .unwrap();
        store.assign_role("u-viewer", "role-viewer").await.unwrap();
        store
            .insert_audit(&AuditRow {
                id: "audit-csv-1".into(),
                ts: rspanel_core::ids::now_ms(),
                host_id: Some("local".into()),
                actor_type: "user".into(),
                actor_id: Some("u-admin".into()),
                actor_name: "=SUM(A1:A2)".into(),
                action: "test.csv".into(),
                resource_type: Some("demo".into()),
                resource_id: Some("id,with,\"quotes\"".into()),
                result: "success".into(),
                error_code: None,
                source_ip: None,
                request_id: Some("req-csv-1".into()),
                job_id: None,
                detail: Some(json!({"note": "line1\nline2"})),
            })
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
        assert!(started.elapsed() < Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(50));
    }
    let (cookie, csrf) = login(port, "tadmin", "InitPass!234");
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())];
    let (vcookie, vcsrf) = login(port, "tviewer", "ViewPass!234");
    let vauth = [("Cookie", vcookie), ("X-Rspanel-CSRF", vcsrf)];

    let info = http(
        port,
        "GET",
        "/api/v1/hosts/local/system/toolbox",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(info.status, 200, "toolbox: {}", info.body);
    assert_eq!(json(&info)["hostname"], "testhost");
    assert_eq!(json(&info)["timezone"], "UTC");
    let updates = http(
        port,
        "GET",
        "/api/v1/hosts/local/system/updates",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(updates.status, 200, "updates: {}", updates.body);
    assert_eq!(json(&updates)["count"], 2);

    // Viewer can read but cannot mutate.
    assert_eq!(
        http(
            port,
            "GET",
            "/api/v1/hosts/local/system/toolbox",
            &vauth,
            None
        )
        .status,
        200
    );
    let vmut = http(
        port,
        "POST",
        "/api/v1/hosts/local/system/timezone",
        &vauth,
        Some("{\"timezone\":\"UTC\",\"confirm\":true}"),
    );
    assert_eq!(vmut.status, 403, "viewer mutate: {}", vmut.body);

    // Timezone requires confirm and valid syntax.
    let no_confirm = http(
        port,
        "POST",
        "/api/v1/hosts/local/system/timezone",
        &auth,
        Some("{\"timezone\":\"Asia/Shanghai\"}"),
    );
    assert_eq!(no_confirm.status, 400, "{}", no_confirm.body);
    let bad_tz = http(
        port,
        "POST",
        "/api/v1/hosts/local/system/timezone",
        &auth,
        Some("{\"timezone\":\"../etc/passwd\",\"confirm\":true}"),
    );
    assert_eq!(bad_tz.status, 400, "{}", bad_tz.body);
    let ok_tz = http(
        port,
        "POST",
        "/api/v1/hosts/local/system/timezone",
        &auth,
        Some("{\"timezone\":\"Asia/Shanghai\",\"confirm\":true}"),
    );
    assert_eq!(ok_tz.status, 200, "tz: {}", ok_tz.body);
    assert_eq!(json(&ok_tz)["timezone_now"], "Asia/Shanghai");

    // Journal vacuum validation + confirmation.
    assert_eq!(
        http(
            port,
            "POST",
            "/api/v1/hosts/local/system/journal/vacuum",
            &auth,
            Some("{\"days\":7}")
        )
        .status,
        400
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/v1/hosts/local/system/journal/vacuum",
            &auth,
            Some("{\"days\":0,\"confirm\":true}")
        )
        .status,
        400
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/v1/hosts/local/system/journal/vacuum",
            &auth,
            Some("{\"days\":366,\"confirm\":true}")
        )
        .status,
        400
    );
    let vac = http(
        port,
        "POST",
        "/api/v1/hosts/local/system/journal/vacuum",
        &auth,
        Some("{\"days\":7,\"confirm\":true}"),
    );
    assert_eq!(vac.status, 200, "vacuum: {}", vac.body);
    assert!(
        json(&vac)["output"]
            .as_str()
            .unwrap()
            .contains("Vacuuming done")
    );

    // Docker prune validation + confirmation.
    assert_eq!(
        http(
            port,
            "POST",
            "/api/v1/hosts/local/system/docker/prune",
            &auth,
            Some("{\"kind\":\"volumes\"}")
        )
        .status,
        400
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/v1/hosts/local/system/docker/prune",
            &auth,
            Some("{\"kind\":\"all\",\"confirm\":true}")
        )
        .status,
        400
    );
    let prune = http(
        port,
        "POST",
        "/api/v1/hosts/local/system/docker/prune",
        &auth,
        Some("{\"kind\":\"volumes\",\"confirm\":true}"),
    );
    assert_eq!(prune.status, 200, "prune: {}", prune.body);
    assert_eq!(json(&prune)["kind"], "volumes");

    {
        let calls = agent.lock().unwrap().calls.clone();
        assert!(
            calls
                .iter()
                .any(|(m, p)| m == "host.timezone.set" && p["timezone"] == "Asia/Shanghai")
        );
        assert!(
            calls
                .iter()
                .any(|(m, p)| m == "host.journal.vacuum" && p["days"] == 7)
        );
        assert!(
            calls
                .iter()
                .any(|(m, p)| m == "host.docker.prune" && p["kind"] == "volumes")
        );
        assert!(calls.iter().any(|(m, _)| m == "host.updates.check"));
    }
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=100",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(audits.status, 200);
    let actions: Vec<String> = json(&audits)["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["action"].as_str().map(str::to_string))
        .collect();
    for expected in [
        "system.timezone.set",
        "system.journal_vacuum",
        "system.docker_prune",
    ] {
        assert!(
            actions.iter().any(|a| a == expected),
            "missing audit {expected}: {actions:?}"
        );
    }

    // Audit export: CSV escaping/formula guard, NDJSON, filters, permissions and audit-of-export.
    let csv_resp = http(
        port,
        "POST",
        "/api/v1/audit-logs/export",
        &auth,
        Some("{\"format\":\"csv\",\"action\":\"test.csv\"}"),
    );
    assert_eq!(csv_resp.status, 200, "csv export: {}", csv_resp.body);
    assert!(csv_resp.body.starts_with("id,ts,host_id,actor_type,"));
    assert!(csv_resp.body.contains("'=SUM(A1:A2)"), "{}", csv_resp.body);
    assert!(
        csv_resp.body.contains("\"id,with,\"\"quotes\"\""),
        "{}",
        csv_resp.body
    );
    assert!(csv_resp.body.contains("line1\\nline2"), "{}", csv_resp.body);
    assert_eq!(csv_resp.body.matches("audit-csv-1").count(), 1);
    let nd_resp = http(
        port,
        "POST",
        "/api/v1/audit-logs/export",
        &auth,
        Some("{\"format\":\"ndjson\",\"action\":\"test.csv\",\"limit\":1}"),
    );
    assert_eq!(nd_resp.status, 200, "ndjson export: {}", nd_resp.body);
    let nd_rows: Vec<Value> = nd_resp
        .body
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(nd_rows.len(), 1);
    assert_eq!(nd_rows[0]["actor_name"], "=SUM(A1:A2)");
    assert_eq!(nd_rows[0]["request_id"], "req-csv-1");
    let unauth_export = http(
        port,
        "POST",
        "/api/v1/audit-logs/export",
        &[],
        Some("{\"format\":\"csv\"}"),
    );
    assert_eq!(unauth_export.status, 401);
    let bad_format = http(
        port,
        "POST",
        "/api/v1/audit-logs/export",
        &auth,
        Some("{\"format\":\"xml\"}"),
    );
    assert_eq!(bad_format.status, 400);
    let after_export = http(
        port,
        "GET",
        "/api/v1/audit-logs?action=audit.export",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(after_export.status, 200);
    assert_eq!(json(&after_export)["items"].as_array().unwrap().len(), 2);

    // Idempotency-Key: replay returns first response/body; different payload conflicts.
    let idem_headers = [
        ("Cookie", cookie.clone()),
        ("X-Rspanel-CSRF", csrf.clone()),
        ("Idempotency-Key", "idem-create-1".to_string()),
    ];
    let idem_body = json!({
        "name": "idem-source",
        "url": "https://example.com/repo.git",
        "ref": "main",
        "trust_mode": "allow_unsigned"
    })
    .to_string();
    let first = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &idem_headers,
        Some(&idem_body),
    );
    assert_eq!(first.status, 201, "idem first: {}", first.body);
    let first_id = json(&first)["id"].as_str().unwrap().to_string();
    let replay = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &idem_headers,
        Some(&idem_body),
    );
    assert_eq!(replay.status, 201, "idem replay: {}", replay.body);
    assert_eq!(json(&replay)["id"], first_id);
    let conflict = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &idem_headers,
        Some(
            &json!({
                "name": "idem-source-2",
                "url": "https://example.com/repo2.git",
                "ref": "main",
                "trust_mode": "allow_unsigned"
            })
            .to_string(),
        ),
    );
    assert_eq!(conflict.status, 409, "idem conflict: {}", conflict.body);
    assert_eq!(json(&conflict)["code"], "idempotency_conflict");
    let sources = http(
        port,
        "GET",
        "/api/v1/app-store/sources",
        &[("Cookie", cookie.clone())],
        None,
    );
    let count = json(&sources)["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["name"] == "idem-source")
        .count();
    assert_eq!(
        count, 1,
        "idempotent replay must not create a second source"
    );
}
