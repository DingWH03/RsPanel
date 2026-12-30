use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_proto::RpcResponse;
use rspanel_storage::Store;
use serde_json::{Value, json};
use std::collections::HashMap;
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

struct FakeState {
    calls: Vec<(String, Value)>,
    issue_counts: HashMap<String, u32>,
}
fn start_agent(socket: PathBuf) -> Arc<Mutex<FakeState>> {
    let listener = UnixListener::bind(&socket).unwrap();
    let state = Arc::new(Mutex::new(FakeState {
        calls: Vec::new(),
        issue_counts: HashMap::new(),
    }));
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
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let ok = |v: Value| serde_json::to_string(&RpcResponse::ok(&id, v)).unwrap();
    let err = |code: i32, name: &str, msg: &str| {
        serde_json::to_string(&RpcResponse::err(&id, code, name, msg, None)).unwrap()
    };
    let response = {
        let mut st = state.lock().unwrap();
        st.calls.push((rpc_method.clone(), params.clone()));
        match rpc_method.as_str() {
            "sites.apply" => {
                let ssl = params["site"]["ssl_enabled"].as_bool().unwrap_or(false);
                ok(json!({
                    "config_path": "/etc/nginx/conf.d/rspanel-test.conf",
                    "config_hash": if ssl { "cfg-ssl" } else { "cfg-plain" },
                    "rendered": "# rendered",
                    "backup_path": null
                }))
            }
            "sites.cert_issue" => {
                let domains: Vec<String> = params["domains"]
                    .as_array()
                    .unwrap_or(&vec![])
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                if domains.iter().any(|d| d == "fail.test") {
                    err(-32000, "acme_failed", "mock acme failure")
                } else {
                    let cert_id = params["cert_id"].as_str().unwrap_or("").to_string();
                    let n = st.issue_counts.entry(cert_id).or_insert(0);
                    *n += 1;
                    let soon = domains.iter().any(|d| d == "soon.test");
                    let not_after = if soon && *n == 1 {
                        now + 86_400_000
                    } else {
                        now + 90 * 86_400_000
                    };
                    ok(json!({
                        "domains": domains,
                        "issuer": "CN=Mock ACME CA",
                        "not_before": now - 1000,
                        "not_after": not_after,
                        "fingerprint": format!("{:064x}", 0xabcu64),
                        "has_private_key": true,
                        "account_url": "https://acme.example/acct/1",
                        "directory_url": params["directory_url"]
                    }))
                }
            }
            _ => err(-32601, "method_not_found", "unknown method"),
        }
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
    for _ in 0..150 {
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
        if st == "failed" || st == "succeeded" {
            panic!("unexpected job status: {}", job.body);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("job {job_id} did not reach {expect}");
}

#[test]
fn acme_issue_renew_site_binding_failure_and_scheduler_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-acme-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("acme.db").display());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user(
                "u-acme",
                "aadmin",
                "ACME Admin",
                None,
                &hash_password("InitPass!234"),
                "active",
            )
            .await
            .unwrap();
        store
            .assign_role("u-acme", "role-super-admin")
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
        .env("RSPANEL_ACME_ALLOW_LOCAL", "1")
        .env("RSPANEL_CERT_RENEW_INTERVAL_SECS", "1")
        .env("RSPANEL_CERT_RENEW_BEFORE_DAYS", "30")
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
        Some("{\"username\":\"aadmin\",\"password\":\"InitPass!234\"}"),
    );
    assert_eq!(login.status, 200, "login: {}", login.body);
    let cookie = login
        .headers
        .iter()
        .find(|(k, _)| k == "set-cookie")
        .map(|(_, v)| v.split(';').next().unwrap().to_string())
        .unwrap();
    let csrf = json(&login)["csrf_token"].as_str().unwrap().to_string();
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())];

    // Validation errors.
    let bad_domain = http(
        port,
        "POST",
        "/api/v1/certificates/acme",
        &auth,
        Some(&json!({"domains":["*.example.test"],"email":"admin@example.test"}).to_string()),
    );
    assert_eq!(bad_domain.status, 400, "bad domain: {}", bad_domain.body);
    let bad_email = http(
        port,
        "POST",
        "/api/v1/certificates/acme",
        &auth,
        Some(&json!({"domains":["example.test"],"email":"not-an-email"}).to_string()),
    );
    assert_eq!(bad_email.status, 400, "bad email: {}", bad_email.body);

    // Create a non-SSL site that will be bound after ACME issuance.
    let site_resp = http(
        port,
        "POST",
        "/api/v1/sites",
        &auth,
        Some(
            &json!({
                "host_id":"local",
                "name":"acme-site",
                "kind":"static",
                "domains":["example.test"],
                "listen_port":80,
                "root_path":"/var/www/acme-site"
            })
            .to_string(),
        ),
    );
    assert_eq!(site_resp.status, 201, "site create: {}", site_resp.body);
    let site_id = json(&site_resp)["id"].as_str().unwrap().to_string();

    // Site domain not covered by requested certificate domains -> 400.
    let uncovered = http(
        port,
        "POST",
        "/api/v1/certificates/acme",
        &auth,
        Some(
            &json!({
                "host_id":"local",
                "name":"uncovered",
                "domains":["other.test"],
                "email":"admin@example.test",
                "site_id": site_id
            })
            .to_string(),
        ),
    );
    assert_eq!(uncovered.status, 400, "uncovered: {}", uncovered.body);

    // Issue certificate with default LE production directory and bound site.
    let issue = http(
        port,
        "POST",
        "/api/v1/certificates/acme",
        &auth,
        Some(
            &json!({
                "host_id":"local",
                "name":"acme-one",
                "domains":["example.test","www.example.test"],
                "email":"admin@example.test",
                "site_id": site_id,
                "auto_renew": true
            })
            .to_string(),
        ),
    );
    assert_eq!(issue.status, 202, "issue: {}", issue.body);
    let issue_job_id = json(&issue)["id"].as_str().unwrap().to_string();
    let job = wait_job(port, &cookie, &issue_job_id, "succeeded");
    assert_eq!(job["kind"], "sites.cert_issue");
    let certs = http(
        port,
        "GET",
        "/api/v1/certificates?host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(certs.status, 200);
    let items = json(&certs)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    let cert = &items[0];
    assert_eq!(cert["name"], "acme-one");
    assert_eq!(cert["source"], "acme");
    assert_eq!(cert["status"], "valid");
    assert_eq!(cert["issuer"], "CN=Mock ACME CA");
    assert_eq!(cert["has_private_key"], true);
    assert!(cert["not_after"].as_i64().unwrap() > 0);
    let cert_id = cert["id"].as_str().unwrap().to_string();
    // Duplicate name rejected.
    let dup = http(
        port,
        "POST",
        "/api/v1/certificates/acme",
        &auth,
        Some(
            &json!({
                "host_id":"local",
                "name":"acme-one",
                "domains":["example.test"],
                "email":"admin@example.test"
            })
            .to_string(),
        ),
    );
    assert_eq!(dup.status, 409, "dup name: {}", dup.body);

    // Bound site is now SSL with the certificate applied.
    let site = http(
        port,
        "GET",
        &format!("/api/v1/sites/{site_id}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(site.status, 200, "site get: {}", site.body);
    assert_eq!(json(&site)["ssl_enabled"], true);
    assert_eq!(json(&site)["certificate_id"], cert_id);
    let versions = http(
        port,
        "GET",
        &format!("/api/v1/sites/{site_id}/versions"),
        &[("Cookie", cookie.clone())],
        None,
    );
    let vitems = json(&versions)["items"].as_array().unwrap().clone();
    assert!(
        vitems.iter().any(|v| v["action"] == "certificate_acme"),
        "versions: {}",
        versions.body
    );
    {
        let st = agent.lock().unwrap();
        let issue_call = st
            .calls
            .iter()
            .find(|(m, _)| m == "sites.cert_issue")
            .unwrap();
        assert_eq!(
            issue_call.1["directory_url"],
            "https://acme-v02.api.letsencrypt.org/directory"
        );
        assert_eq!(issue_call.1["email"], "admin@example.test");
        let ssl_apply = st
            .calls
            .iter()
            .rfind(|(m, p)| m == "sites.apply" && p["site"]["ssl_enabled"] == true)
            .unwrap();
        assert_eq!(ssl_apply.1["site"]["certificate_id"], cert_id);
    }

    // Failed issuance keeps error status and records failure.
    let failed = http(
        port,
        "POST",
        "/api/v1/certificates/acme",
        &auth,
        Some(
            &json!({
                "host_id":"local",
                "name":"acme-fail",
                "domains":["fail.test"],
                "email":"admin@example.test"
            })
            .to_string(),
        ),
    );
    assert_eq!(failed.status, 202, "failed queue: {}", failed.body);
    let fjob = wait_job(
        port,
        &cookie,
        json(&failed)["id"].as_str().unwrap(),
        "failed",
    );
    assert!(
        fjob["message"]
            .as_str()
            .unwrap_or("")
            .contains("mock acme failure"),
        "failed job: {}",
        fjob
    );
    let certs = http(
        port,
        "GET",
        "/api/v1/certificates?host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    let fail_cert = json(&certs)["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "acme-fail")
        .unwrap()
        .clone();
    assert_eq!(fail_cert["status"], "error");
    let fail_id = fail_cert["id"].as_str().unwrap().to_string();

    // Manual renew route on ACME cert (works after failure too).
    let renew = http(
        port,
        "POST",
        &format!("/api/v1/certificates/{fail_id}/renew"),
        &auth,
        None,
    );
    assert_eq!(renew.status, 202, "manual renew: {}", renew.body);
    // Still fails because domain fail.test mock always fails; endpoint audit recorded.
    wait_job(
        port,
        &cookie,
        json(&renew)["id"].as_str().unwrap(),
        "failed",
    );

    // Scheduler auto-renews a near-expiry ACME cert when due.
    let soon = http(
        port,
        "POST",
        "/api/v1/certificates/acme",
        &auth,
        Some(
            &json!({
                "host_id":"local",
                "name":"acme-soon",
                "domains":["soon.test"],
                "email":"admin@example.test",
                "directory_url":"http://127.0.0.1:1/directory",
                "auto_renew": true
            })
            .to_string(),
        ),
    );
    assert_eq!(soon.status, 202, "soon queue: {}", soon.body);
    let soon_job = json(&soon)["id"].as_str().unwrap().to_string();
    wait_job(port, &cookie, &soon_job, "succeeded");
    let soon_id = {
        let certs = http(
            port,
            "GET",
            "/api/v1/certificates?host_id=local",
            &[("Cookie", cookie.clone())],
            None,
        );
        let v = json(&certs)["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "acme-soon")
            .unwrap()
            .clone();
        assert_eq!(v["status"], "expiring");
        v["id"].as_str().unwrap().to_string()
    };
    // Wait for scheduler tick to enqueue and execute renewal.
    let mut renewed = false;
    for _ in 0..120 {
        let certs = http(
            port,
            "GET",
            "/api/v1/certificates?host_id=local",
            &[("Cookie", cookie.clone())],
            None,
        );
        let v = json(&certs)["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == soon_id.as_str())
            .unwrap()
            .clone();
        if v["status"] == "valid" {
            renewed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(renewed, "scheduler did not renew near-expiry certificate");
    {
        let st = agent.lock().unwrap();
        let count = st
            .calls
            .iter()
            .filter(|(m, p)| {
                m == "sites.cert_issue" && p["cert_id"].as_str() == Some(soon_id.as_str())
            })
            .count();
        assert!(count >= 2, "expected scheduled renewal call, got {count}");
    }

    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=200",
        &[("Cookie", cookie.clone())],
        None,
    );
    let aj = json(&audits);
    let actions: Vec<&str> = aj["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["action"].as_str())
        .collect();
    for a in [
        "certificates.issue",
        "certificates.renew",
        "certificates.auto_renew",
    ] {
        assert!(actions.contains(&a), "missing audit {a}");
    }
    let _ = cookie;
}
