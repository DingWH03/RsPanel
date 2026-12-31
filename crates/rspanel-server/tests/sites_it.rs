use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_proto::{AgentHealth, RpcResponse};
use rspanel_storage::Store;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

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

#[derive(Default)]
struct FakeState {
    calls: Vec<(String, Value)>,
    hashes: HashMap<String, String>,
    drift: bool,
}

struct FakeAgent {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<FakeState>>,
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
    let state = Arc::new(Mutex::new(FakeState::default()));
    let st = stop.clone();
    let state_t = state.clone();
    let handle = std::thread::spawn(move || {
        while !st.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = handle_conn(&mut stream, &state_t);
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
        state,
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

fn handle_conn(stream: &mut UnixStream, state: &Arc<Mutex<FakeState>>) -> std::io::Result<()> {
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
            capabilities: json!({"sites":1}),
        };
        write_resp(stream, &serde_json::to_string(&health).unwrap());
        return Ok(());
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
    let id = req["id"].as_str().unwrap_or("").to_string();
    let rpc_method = req["method"].as_str().unwrap_or("").to_string();
    let params = req["params"].clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let ok = |v: Value| serde_json::to_string(&RpcResponse::ok(&id, v)).unwrap();
    let err = |code: i32, name: &str, msg: &str| {
        serde_json::to_string(&RpcResponse::err(&id, code, name, msg, None)).unwrap()
    };
    let response = match rpc_method.as_str() {
        "sites.apply" => {
            let version = params["version"].as_i64().unwrap_or(0);
            let name = params["site"]["name"].as_str().unwrap_or("").to_string();
            let hash = format!("cfg-v{version}-{name}");
            let mut st = state.lock().unwrap();
            st.hashes.insert(name, hash.clone());
            st.calls.push((rpc_method, params));
            ok(json!({
                "config_path": "/etc/nginx/conf.d/rspanel-site.conf",
                "config_hash": hash,
                "rendered": "# rendered",
                "backup_path": null
            }))
        }
        "sites.status" => {
            let st = state.lock().unwrap();
            let names = params["names"].as_array().cloned().unwrap_or_default();
            let items: Vec<Value> = names
                .iter()
                .filter_map(Value::as_str)
                .map(|n| {
                    let hash = if st.drift {
                        Some("drifted-hash".to_string())
                    } else {
                        st.hashes.get(n).cloned()
                    };
                    json!({"name": n, "exists": true, "config_hash": hash})
                })
                .collect();
            ok(json!({"items": items}))
        }
        "sites.health_check" => {
            state
                .lock()
                .unwrap()
                .calls
                .push((rpc_method, params.clone()));
            ok(json!({
                "ok": true,
                "listen_port": params["listen_port"],
                "ssl_enabled": params["ssl_enabled"],
                "probes": [{
                    "domain": params["domains"][0],
                    "url": "http://example.com:80/",
                    "reachable": true,
                    "ok": true,
                    "status_code": 200,
                    "latency_ms": 12,
                    "error": null
                }],
                "checked_at_ms": now
            }))
        }
        "sites.remove" => {
            state.lock().unwrap().calls.push((rpc_method, params));
            ok(json!({"ok": true}))
        }
        "sites.cert_upload" => {
            state.lock().unwrap().calls.push((rpc_method, params));
            ok(json!({
                "domains": ["example.com", "*.example.com"],
                "issuer": "CN=Test CA",
                "not_before": now - 1000,
                "not_after": now + 90 * 86_400_000,
                "fingerprint": "abcdef0123456789",
                "has_private_key": true
            }))
        }
        "sites.cert_delete" => {
            state.lock().unwrap().calls.push((rpc_method, params));
            ok(json!({"ok": true}))
        }
        "host.metrics.snapshot" => err(-32000, "operation_failed", "offline"),
        _ => err(-32601, "method_not_found", "unknown method"),
    };
    write_resp(stream, &response);
    Ok(())
}

#[test]
fn sites_lifecycle_drift_rollback_and_certificates_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-sites-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("sites.db").display());
    let hash = hash_password("InitPass!234");
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user("s-admin", "sadmin", "Sites Admin", None, &hash, "active")
            .await
            .unwrap();
        store
            .assign_role("s-admin", "role-super-admin")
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
        Some("{\"username\":\"sadmin\",\"password\":\"InitPass!234\"}"),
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

    // Upload certificate metadata via agent and persist without echoing the key.
    let cert_resp = http(
        port,
        "POST",
        "/api/v1/certificates",
        &auth,
        Some(
            "{\"host_id\":\"local\",\"name\":\"demo-cert\",\"cert_pem\":\"-----BEGIN CERTIFICATE-----\\nMIIB\\n-----END CERTIFICATE-----\",\"key_pem\":\"-----BEGIN PRIVATE KEY-----\\nMIIE\\n-----END PRIVATE KEY-----\"}",
        ),
    );
    assert_eq!(cert_resp.status, 201, "cert upload: {}", cert_resp.body);
    assert!(!cert_resp.body.contains("BEGIN PRIVATE KEY"));
    let cert = json(&cert_resp);
    assert_eq!(cert["has_private_key"], true);
    assert_eq!(cert["domains"].as_array().unwrap().len(), 2);
    assert_eq!(cert["status"], "valid");
    let cert_id = cert["id"].as_str().unwrap().to_string();
    let certs = http(
        port,
        "GET",
        "/api/v1/certificates?host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(certs.status, 200);
    assert_eq!(json(&certs)["items"].as_array().unwrap().len(), 1);

    // SSL site requires a certificate covering its domains.
    let missing_cert = http(
        port,
        "POST",
        "/api/v1/sites",
        &auth,
        Some(
            "{\"name\":\"ssl-missing\",\"kind\":\"static\",\"domains\":[\"example.com\"],\"listen_port\":80,\"root_path\":\"/var/www/demo\",\"ssl_enabled\":true}",
        ),
    );
    assert_eq!(missing_cert.status, 400);
    let mismatch = http(
        port,
        "POST",
        "/api/v1/sites",
        &auth,
        Some(&format!(
            "{{\"name\":\"ssl-mismatch\",\"kind\":\"static\",\"domains\":[\"other.org\"],\"listen_port\":80,\"root_path\":\"/var/www/demo\",\"ssl_enabled\":true,\"certificate_id\":\"{cert_id}\"}}"
        )),
    );
    assert_eq!(mismatch.status, 400, "mismatch: {}", mismatch.body);

    // Create candidate persisted site.
    let created = http(
        port,
        "POST",
        "/api/v1/sites",
        &auth,
        Some(
            "{\"name\":\"demo\",\"kind\":\"static\",\"domains\":[\"example.com\"],\"listen_port\":80,\"root_path\":\"/var/www/demo\",\"options\":{\"gzip\":true,\"client_max_body_size\":\"64m\"}}",
        ),
    );
    assert_eq!(created.status, 201, "create: {}", created.body);
    let created_json = json(&created);
    assert_eq!(created_json["desired_version"], 1);
    assert!(
        created_json["config_hash"]
            .as_str()
            .unwrap()
            .starts_with("cfg-v1")
    );
    assert_eq!(created_json["options"]["gzip"], true);
    let site_id = created_json["id"].as_str().unwrap().to_string();

    // PATCH updates domains/options and enables TLS binding, creating version 2.
    let patched = http(
        port,
        "PATCH",
        &format!("/api/v1/sites/{site_id}"),
        &auth,
        Some(&format!(
            "{{\"domains\":[\"example.com\",\"www.example.com\"],\"ssl_enabled\":true,\"certificate_id\":\"{cert_id}\",\"options\":{{\"gzip\":true,\"spa_fallback\":true}}}}"
        )),
    );
    assert_eq!(patched.status, 200, "patch: {}", patched.body);
    let patched_json = json(&patched);
    assert_eq!(patched_json["desired_version"], 2);
    assert_eq!(patched_json["certificate_id"], cert_id.as_str());
    assert_eq!(patched_json["ssl_enabled"], true);
    assert_eq!(patched_json["options"]["spa_fallback"], true);
    {
        let st = agent.state.lock().unwrap();
        let last_apply = st
            .calls
            .iter()
            .rev()
            .find(|(m, _)| m == "sites.apply")
            .unwrap();
        assert_eq!(last_apply.1["version"], 2);
        assert_eq!(last_apply.1["site"]["certificate_id"], cert_id.as_str());
        assert_eq!(last_apply.1["site"]["listener"], Value::Null);
    }

    let versions = http(
        port,
        "GET",
        &format!("/api/v1/sites/{site_id}/versions"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(versions.status, 200);
    let vitems = json(&versions)["items"].as_array().unwrap().clone();
    assert_eq!(vitems.len(), 2);
    assert_eq!(vitems[0]["version"], 2);
    assert_eq!(vitems[0]["action"], "update");

    // Status check detects drift and reapply restores synced state as version 3.
    let synced = http(
        port,
        "GET",
        &format!("/api/v1/sites/{site_id}/status"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(synced.status, 200);
    assert_eq!(json(&synced)["status"], "synced");
    assert_eq!(json(&synced)["drift"], false);
    agent.state.lock().unwrap().drift = true;
    let health = http(
        port,
        "GET",
        &format!("/api/v1/sites/{site_id}/health"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(health.status, 200, "health: {}", health.body);
    assert_eq!(json(&health)["ok"], true);
    assert_eq!(json(&health)["site_id"], site_id);
    assert_eq!(json(&health)["probes"][0]["status_code"], 200);

    let drifted = http(
        port,
        "GET",
        &format!("/api/v1/sites/{site_id}/status"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(drifted.status, 200);
    assert_eq!(json(&drifted)["status"], "drifted");
    assert_eq!(json(&drifted)["drift"], true);
    agent.state.lock().unwrap().drift = false;
    let site_after_drift = http(
        port,
        "GET",
        &format!("/api/v1/sites/{site_id}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&site_after_drift)["drift"], true);
    let reapplied = http(
        port,
        "POST",
        &format!("/api/v1/sites/{site_id}/reapply"),
        &auth,
        None,
    );
    assert_eq!(reapplied.status, 200, "reapply: {}", reapplied.body);
    assert_eq!(json(&reapplied)["desired_version"], 3);
    assert_eq!(json(&reapplied)["drift"], false);

    // Rollback to version 1 restores non-SSL spec as a new version 4.
    let rollback = http(
        port,
        "POST",
        &format!("/api/v1/sites/{site_id}/rollback"),
        &auth,
        Some("{\"version\":1}"),
    );
    assert_eq!(rollback.status, 200, "rollback: {}", rollback.body);
    let rb = json(&rollback);
    assert_eq!(rb["desired_version"], 4);
    assert_eq!(rb["ssl_enabled"], false);
    assert!(rb["certificate_id"].is_null());
    assert_eq!(rb["domains"].as_array().unwrap().len(), 1);

    // Rollback to missing version -> 404.
    let bad_rb = http(
        port,
        "POST",
        &format!("/api/v1/sites/{site_id}/rollback"),
        &auth,
        Some("{\"version\":99}"),
    );
    assert_eq!(bad_rb.status, 404);

    // Certificate in use cannot be deleted; after site deletion it can.
    let del_cert_in_use = http(
        port,
        "DELETE",
        &format!("/api/v1/certificates/{cert_id}"),
        &auth,
        None,
    );
    // Rollback already cleared the site binding, so deletion is allowed; verify explicitly
    // by rebinding then rejecting deletion.
    assert_eq!(
        del_cert_in_use.status, 204,
        "delete cert: {}",
        del_cert_in_use.body
    );
    let upload_again = http(
        port,
        "POST",
        "/api/v1/certificates",
        &auth,
        Some(
            "{\"host_id\":\"local\",\"name\":\"demo-cert-2\",\"cert_pem\":\"-----BEGIN CERTIFICATE-----\\nMIIB\\n-----END CERTIFICATE-----\",\"key_pem\":\"-----BEGIN PRIVATE KEY-----\\nMIIE\\n-----END PRIVATE KEY-----\"}",
        ),
    );
    assert_eq!(upload_again.status, 201);
    let cert2 = json(&upload_again)["id"].as_str().unwrap().to_string();
    let bind = http(
        port,
        "PATCH",
        &format!("/api/v1/sites/{site_id}"),
        &auth,
        Some(&format!(
            "{{\"domains\":[\"example.com\"],\"ssl_enabled\":true,\"certificate_id\":\"{cert2}\"}}"
        )),
    );
    assert_eq!(bind.status, 200, "rebind: {}", bind.body);
    let blocked = http(
        port,
        "DELETE",
        &format!("/api/v1/certificates/{cert2}"),
        &auth,
        None,
    );
    assert_eq!(blocked.status, 409);
    assert_eq!(json(&blocked)["code"], "certificate_in_use");
    let del_site = http(
        port,
        "DELETE",
        &format!("/api/v1/sites/{site_id}"),
        &auth,
        None,
    );
    assert_eq!(del_site.status, 204);
    let del_cert = http(
        port,
        "DELETE",
        &format!("/api/v1/certificates/{cert2}"),
        &auth,
        None,
    );
    assert_eq!(del_cert.status, 204);
    let sites_after = http(port, "GET", "/api/v1/sites", &[("Cookie", cookie)], None);
    assert!(json(&sites_after)["items"].as_array().unwrap().is_empty());

    // Audit trail actions.
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=200",
        &[("Cookie", String::new())],
        None,
    );
    assert_eq!(audits.status, 401);
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=200",
        &[("Cookie", {
            let mut cookie = String::new();
            // Reuse stored cookie from headers? Read from login response through helper variable.
            cookie.push_str(
                login
                    .headers
                    .iter()
                    .find(|(k, _)| k == "set-cookie")
                    .map(|(_, v)| v.split(';').next().unwrap())
                    .unwrap(),
            );
            cookie
        })],
        None,
    );
    assert_eq!(audits.status, 200);
    let audit_json = json(&audits);
    let actions: Vec<&str> = audit_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["action"].as_str())
        .collect();
    for needed in [
        "certificates.upload",
        "sites.apply",
        "sites.update",
        "sites.reapply",
        "sites.rollback",
        "sites.remove",
        "certificates.delete",
    ] {
        assert!(actions.contains(&needed), "missing audit {needed}");
    }
}
