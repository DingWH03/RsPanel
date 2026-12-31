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

fn ok_json(id: &str, result: Value) -> String {
    serde_json::to_string(&RpcResponse::ok(id, result)).unwrap()
}

fn err_json(id: &str, code: i32, code_name: &str, msg: &str) -> String {
    serde_json::to_string(&RpcResponse::err(id, code, code_name, msg, None)).unwrap()
}

struct FakeAgent {
    stop: Arc<AtomicBool>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    handle: Option<JoinHandle<()>>,
    socket: PathBuf,
}

impl FakeAgent {
    fn start(socket: PathBuf) -> Self {
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let st = stop.clone();
        let calls_thread = calls.clone();
        let handle = std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = handle_agent_connection(&mut stream, &calls_thread);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            stop,
            calls,
            handle: Some(handle),
            socket,
        }
    }

    fn has_call(&self, method: &str) -> bool {
        self.calls.lock().unwrap().iter().any(|(m, _)| m == method)
    }

    fn last_call(&self, method: &str) -> Option<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
    }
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

fn read_http_request(stream: &mut UnixStream) -> Option<(String, String, Vec<u8>)> {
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

fn write_http(stream: &mut UnixStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn handle_agent_connection(
    stream: &mut UnixStream,
    calls: &Arc<Mutex<Vec<(String, Value)>>>,
) -> std::io::Result<()> {
    let Some((method, path, body)) = read_http_request(stream) else {
        return Ok(());
    };
    if method == "GET" && path == "/health/v1" {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let health = AgentHealth {
            protocol: "rspanel-agent-rpc".into(),
            protocol_version: "1".into(),
            agent_version: "0.1.0".into(),
            build: "test".into(),
            host_id: "local".into(),
            boot_id: "boot".into(),
            os: json!({"id":"debian","name":"Debian"}),
            arch: "arm64".into(),
            min_server_version: "0.1.0".into(),
            max_server_version: "0.2.0".into(),
            capabilities: json!({"host": 1, "security": 1}),
        };
        let _ = now;
        write_http(stream, "200 OK", &serde_json::to_string(&health).unwrap());
        return Ok(());
    }
    if method != "POST" || path != "/rpc/v1" {
        write_http(stream, "404 Not Found", "{}");
        return Ok(());
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = req["id"].as_str().unwrap_or("").to_string();
    let rpc_method = req["method"].as_str().unwrap_or("").to_string();
    let params = req["params"].clone();
    calls
        .lock()
        .unwrap()
        .push((rpc_method.clone(), params.clone()));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let response = match rpc_method.as_str() {
        "security.firewall.status" => ok_json(
            &id,
            json!({
                "backend": "ufw",
                "available": true,
                "active": true,
                "default_inbound": "deny",
                "rules": [{"action":"allow","protocol":"tcp","port":"22","source":null,"interface":null,"comment":null}],
                "version": "v1",
                "summary": "Status: active"
            }),
        ),
        "security.firewall.apply" => {
            let default_inbound = params["default_inbound"]
                .as_str()
                .unwrap_or("deny")
                .to_string();
            let rules = params["rules"].clone();
            ok_json(
                &id,
                json!({
                    "status": {
                        "backend": "ufw",
                        "available": true,
                        "active": true,
                        "default_inbound": default_inbound,
                        "rules": rules,
                        "version": "v2",
                        "summary": "applied"
                    },
                    "snapshot": "/var/lib/rspanel/agent/security/backups/firewall/test/snapshot.json",
                    "rolled_back": false
                }),
            )
        }
        "security.firewall.set_enabled" => {
            let enabled = params["enabled"].as_bool().unwrap_or(false);
            ok_json(
                &id,
                json!({
                    "status": {
                        "backend": "ufw",
                        "available": true,
                        "active": enabled,
                        "default_inbound": "deny",
                        "rules": [],
                        "version": "v2",
                        "summary": "toggled"
                    },
                    "snapshot": "/tmp/snapshot.json",
                    "changed": true
                }),
            )
        }
        "security.ssh.status" => ok_json(
            &id,
            json!({
                "available": true,
                "port": 22,
                "password_authentication": "yes",
                "permit_root_login": "prohibit-password",
                "pubkey_authentication": "yes",
                "max_auth_tries": "3",
                "permit_empty_passwords": "no",
                "allow_tcp_forwarding": "yes",
                "x11_forwarding": "no",
                "managed_fragment": null,
                "managed_fragment_path": "/etc/ssh/sshd_config.d/99-rspanel.conf",
                "options": {},
                "effective_available": true,
                "pending": []
            }),
        ),
        "security.ssh.apply" => ok_json(
            &id,
            json!({
                "host_id": "local",
                "operation_id": "op-ssh-1",
                "confirm_token": "confirm-token-abc",
                "created_at": now,
                "expires_at": now + 60_000,
                "fragment_hash": "hash",
                "managed_fragment_path": "/etc/ssh/sshd_config.d/99-rspanel.conf",
                "options": params["options"].clone(),
                "message": "SSH options applied; confirm or rollback"
            }),
        ),
        "security.ssh.confirm" => {
            if params["confirm_token"].as_str() == Some("confirm-token-abc") {
                ok_json(
                    &id,
                    json!({"host_id":"local","operation_id":"op-ssh-1","confirmed":true,"confirmed_at":now}),
                )
            } else {
                err_json(
                    &id,
                    -32010,
                    "confirmation_failed",
                    "confirmation token is invalid or already used",
                )
            }
        }
        "security.fail2ban.status" => ok_json(
            &id,
            json!({
                "available": true,
                "installed": true,
                "active": true,
                "version": "Fail2Ban v1.0.2",
                "jails": [{"name":"sshd","currently_banned":1,"total_banned":2,"currently_failed":0,"banned_ips":["1.2.3.4"]}],
                "summary": "Jail list: sshd",
                "managed_config": null,
                "managed_config_path": "/etc/fail2ban/jail.d/99-rspanel.local"
            }),
        ),
        "security.fail2ban.jail_set" => ok_json(
            &id,
            json!({"ok":true,"jail":params["jail"],"config_path":"/etc/fail2ban/jail.d/99-rspanel.local","reloaded":true,"status":{"active":true}}),
        ),
        "security.fail2ban.unban" => {
            if params["ip"].as_str() == Some("1.2.3.4") {
                ok_json(
                    &id,
                    json!({"ok":true,"jail":params["jail"],"ip":"1.2.3.4","ts":now}),
                )
            } else {
                err_json(&id, -32602, "invalid_argument", "invalid IP address")
            }
        }
        "security.baseline.check" => ok_json(
            &id,
            json!({"checks":[{"id":"firewall_enabled","title":"Firewall enabled","status":"pass","detail":"ufw active","remediation":null}]}),
        ),
        "components.install" => ok_json(
            &id,
            json!({"component":"fail2ban","message":"fail2ban installed","healthy":true,"service_enabled":true}),
        ),
        "host.metrics.snapshot" => err_json(
            &id,
            -32000,
            "operation_failed",
            "host metrics unavailable in test",
        ),
        _ => err_json(
            &id,
            -32601,
            "method_not_found",
            &format!("unknown method: {rpc_method}"),
        ),
    };
    write_http(stream, "200 OK", &response);
    Ok(())
}

#[test]
fn security_endpoints_validation_audit_and_rbac_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-security-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("security.db").display());
    let admin_hash = hash_password("InitPass!234");
    let viewer_hash = hash_password("ViewerPass!234");
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user(
                "s-admin",
                "sadmin",
                "Security Admin",
                None,
                &admin_hash,
                "active",
            )
            .await
            .unwrap();
        store
            .assign_role("s-admin", "role-super-admin")
            .await
            .unwrap();
        store
            .create_user(
                "s-viewer",
                "sviewer",
                "Security Viewer",
                None,
                &viewer_hash,
                "active",
            )
            .await
            .unwrap();
        store.assign_role("s-viewer", "role-viewer").await.unwrap();
    });
    drop(rt);

    let socket = dir.join("agent.sock");
    let agent = FakeAgent::start(socket.clone());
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

    let login = |username: &str, password: &str| -> (String, String) {
        let r = http(
            port,
            "POST",
            "/api/v1/auth/login",
            &[],
            Some(&format!(
                "{{\"username\":\"{username}\",\"password\":\"{password}\"}}"
            )),
        );
        assert_eq!(r.status, 200, "login failed: {}", r.body);
        let cookie = r
            .headers
            .iter()
            .find(|(k, _)| k == "set-cookie")
            .map(|(_, v)| v.split(';').next().unwrap().to_string())
            .unwrap();
        let csrf = json(&r)["csrf_token"].as_str().unwrap().to_string();
        (cookie, csrf)
    };
    let (cookie, csrf) = login("sadmin", "InitPass!234");
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())];
    let (vcookie, vcsrf) = login("sviewer", "ViewerPass!234");
    let vauth = [("Cookie", vcookie), ("X-Rspanel-CSRF", vcsrf)];

    let fw = http(
        port,
        "GET",
        "/api/v1/hosts/local/security/firewall",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(fw.status, 200, "firewall get: {}", fw.body);
    let fw_json = json(&fw);
    assert_eq!(fw_json["backend"], "ufw");
    assert_eq!(fw_json["rules"].as_array().unwrap().len(), 1);

    let ssh = http(
        port,
        "GET",
        "/api/v1/hosts/local/security/ssh",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(ssh.status, 200);
    assert_eq!(json(&ssh)["port"], 22);

    let f2b = http(
        port,
        "GET",
        "/api/v1/hosts/local/security/fail2ban",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(f2b.status, 200);
    assert_eq!(json(&f2b)["jails"][0]["name"], "sshd");

    let baseline = http(
        port,
        "GET",
        "/api/v1/hosts/local/security/baseline",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(baseline.status, 200);
    assert_eq!(json(&baseline)["checks"][0]["id"], "firewall_enabled");

    // Viewer can read but cannot mutate security config.
    let vread = http(
        port,
        "GET",
        "/api/v1/hosts/local/security/firewall",
        &[("Cookie", String::new())],
        None,
    );
    assert_eq!(vread.status, 401);
    let vread = http(
        port,
        "GET",
        "/api/v1/hosts/local/security/firewall",
        &vauth,
        None,
    );
    assert_eq!(vread.status, 200);
    let vwrite = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/firewall/apply",
        &vauth,
        Some(
            "{\"rules\":[{\"action\":\"allow\",\"protocol\":\"tcp\",\"port\":\"22\"}],\"confirm\":true}",
        ),
    );
    assert_eq!(vwrite.status, 403, "viewer mutate: {}", vwrite.body);

    // Firewall apply requires explicit confirmation when SSH is not allowed.
    let risky = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/firewall/apply",
        &auth,
        Some(
            "{\"default_inbound\":\"deny\",\"rules\":[{\"action\":\"allow\",\"protocol\":\"tcp\",\"port\":\"80\"}],\"confirm\":false}",
        ),
    );
    assert_eq!(risky.status, 400, "risky apply: {}", risky.body);
    assert_eq!(json(&risky)["code"], "confirmation_required");
    assert!(!agent.has_call("security.firewall.apply"));

    let applied = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/firewall/apply",
        &auth,
        Some(
            "{\"default_inbound\":\"deny\",\"rules\":[{\"action\":\"allow\",\"protocol\":\"tcp\",\"port\":\"22\",\"source\":\"10.0.0.0/8\"},{\"action\":\"allow\",\"protocol\":\"tcp\",\"port\":\"443\"}],\"expected_version\":\"v1\",\"confirm\":true}",
        ),
    );
    assert_eq!(applied.status, 200, "firewall apply: {}", applied.body);
    assert_eq!(json(&applied)["rolled_back"], false);
    let call = agent.last_call("security.firewall.apply").unwrap();
    assert_eq!(call["version"], "v1");
    assert_eq!(call["rules"].as_array().unwrap().len(), 2);

    let toggle_no_confirm = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/firewall/disable",
        &auth,
        Some("{}"),
    );
    assert_eq!(toggle_no_confirm.status, 400);
    assert_eq!(json(&toggle_no_confirm)["code"], "confirmation_required");
    let toggle = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/firewall/disable",
        &auth,
        Some("{\"confirm\":true}"),
    );
    assert_eq!(toggle.status, 200, "toggle: {}", toggle.body);
    assert_eq!(
        agent.last_call("security.firewall.set_enabled").unwrap()["enabled"],
        false
    );
    let enable = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/firewall/enable",
        &auth,
        Some("{\"confirm\":true}"),
    );
    assert_eq!(enable.status, 200);

    // SSH apply returns confirm token once; TTL and options validated server-side.
    let bad_ttl = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/ssh/apply",
        &auth,
        Some("{\"options\":{\"port\":2222},\"ttl_secs\":1}"),
    );
    assert_eq!(bad_ttl.status, 400);
    let ssh_apply = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/ssh/apply",
        &auth,
        Some("{\"options\":{\"port\":2222,\"password_authentication\":false},\"ttl_secs\":60}"),
    );
    assert_eq!(ssh_apply.status, 202, "ssh apply: {}", ssh_apply.body);
    let ssh_json = json(&ssh_apply);
    assert_eq!(ssh_json["operation_id"], "op-ssh-1");
    assert_eq!(ssh_json["confirm_token"], "confirm-token-abc");
    let ssh_call = agent.last_call("security.ssh.apply").unwrap();
    assert_eq!(ssh_call["options"]["port"], 2222);
    assert_eq!(ssh_call["ttl_secs"], 60);

    let bad_confirm = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/ssh/confirm",
        &auth,
        Some("{\"confirm_token\":\"wrong-token\"}"),
    );
    assert_eq!(bad_confirm.status, 409, "bad confirm: {}", bad_confirm.body);
    assert_eq!(json(&bad_confirm)["code"], "confirmation_failed");
    let good_confirm = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/ssh/confirm",
        &auth,
        Some("{\"confirm_token\":\"confirm-token-abc\"}"),
    );
    assert_eq!(
        good_confirm.status, 200,
        "good confirm: {}",
        good_confirm.body
    );
    assert_eq!(json(&good_confirm)["confirmed"], true);

    // fail2ban jail management, unban and install Job.
    let jail = http(
        port,
        "PATCH",
        "/api/v1/hosts/local/security/fail2ban/jails/sshd",
        &auth,
        Some("{\"enabled\":true,\"params\":{\"maxretry\":3,\"bantime\":600}}"),
    );
    assert_eq!(jail.status, 200, "jail set: {}", jail.body);
    let jail_call = agent.last_call("security.fail2ban.jail_set").unwrap();
    assert_eq!(jail_call["jail"], "sshd");
    assert_eq!(jail_call["params"]["maxretry"], 3);

    let unban = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/fail2ban/jails/sshd/unban",
        &auth,
        Some("{\"ip\":\"1.2.3.4\"}"),
    );
    assert_eq!(unban.status, 200, "unban: {}", unban.body);
    let bad_unban = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/fail2ban/jails/sshd/unban",
        &auth,
        Some("{\"ip\":\"not-an-ip\"}"),
    );
    assert_eq!(bad_unban.status, 400);
    assert_eq!(json(&bad_unban)["code"], "invalid_argument");

    let install = http(
        port,
        "POST",
        "/api/v1/hosts/local/security/fail2ban/install",
        &auth,
        None,
    );
    assert_eq!(install.status, 202, "install: {}", install.body);
    let install_json = json(&install);
    assert_eq!(install_json["kind"], "components.install");
    assert_eq!(install_json["target_id"], "fail2ban");

    // Audit records exist and never expose the SSH confirm token.
    std::thread::sleep(Duration::from_millis(300));
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=100",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(audits.status, 200);
    let items = json(&audits)["items"].as_array().unwrap().clone();
    let actions: HashMap<&str, &Value> = items
        .iter()
        .filter_map(|i| i["action"].as_str().map(|a| (a, i)))
        .collect();
    assert!(actions.contains_key("security.firewall.apply"));
    assert!(actions.contains_key("security.firewall.disable"));
    assert!(actions.contains_key("security.ssh.apply"));
    assert!(actions.contains_key("security.ssh.confirm"));
    assert!(actions.contains_key("security.fail2ban.jail_set"));
    assert!(actions.contains_key("security.fail2ban.install"));
    assert_eq!(actions["security.ssh.apply"]["result"], "success");
    assert_eq!(
        actions["security.ssh.apply"]["detail"]["operation_id"],
        "op-ssh-1"
    );
    assert!(
        !audits.body.contains("confirm-token-abc"),
        "SSH token leaked into audit"
    );
    let failed_unban = items
        .iter()
        .find(|i| i["action"] == "security.fail2ban.unban" && i["result"] == "failure");
    assert!(failed_unban.is_some(), "failed unban audit missing");
    drop(agent);
}
