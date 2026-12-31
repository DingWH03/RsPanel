use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use hmac::{Hmac, Mac};
use rand::RngCore;
use rspanel_storage::Store;
use sha2::Sha256;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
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

fn hmac_hex(secret: &str, body: &str, ts: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(format!("{ts}.{body}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

#[derive(Clone, Debug)]
struct Captured {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

struct MockWebhook {
    port: u16,
    captured: Arc<Mutex<Vec<Captured>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockWebhook {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let cap = captured.clone();
        let st = stop.clone();
        let handle = std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 2048];
                        let header_end = loop {
                            match stream.read(&mut tmp) {
                                Ok(0) => break None,
                                Ok(n) => {
                                    buf.extend_from_slice(&tmp[..n]);
                                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        break Some(pos);
                                    }
                                }
                                Err(_) => break None,
                            }
                        };
                        if let Some(pos) = header_end {
                            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                            let mut lines = head.lines();
                            let first = lines.next().unwrap_or("");
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or("").to_string();
                            let path = parts.next().unwrap_or("").to_string();
                            let mut headers = HashMap::new();
                            for line in lines {
                                if let Some((k, v)) = line.split_once(':') {
                                    headers.insert(
                                        k.trim().to_ascii_lowercase(),
                                        v.trim().to_string(),
                                    );
                                }
                            }
                            let content_length: usize = headers
                                .get("content-length")
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0);
                            while buf.len() < pos + 4 + content_length {
                                match stream.read(&mut tmp) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                }
                            }
                            let body = String::from_utf8_lossy(
                                &buf[pos + 4..buf.len().min(pos + 4 + content_length)],
                            )
                            .to_string();
                            cap.lock().unwrap().push(Captured {
                                method,
                                path,
                                headers,
                                body,
                            });
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            );
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            captured,
            stop,
            handle: Some(handle),
        }
    }

    fn wait_for(&self, needle: &str, timeout: Duration) -> Captured {
        let started = Instant::now();
        while started.elapsed() < timeout {
            if let Some(found) = self
                .captured
                .lock()
                .unwrap()
                .iter()
                .find(|c| c.body.contains(needle))
                .cloned()
            {
                return found;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "webhook payload containing {needle:?} not received; got {:?}",
            self.captured.lock().unwrap()
        );
    }
}

impl Drop for MockWebhook {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn wait_until<F: FnMut() -> bool>(timeout: Duration, mut f: F) -> bool {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    false
}

#[test]
fn alerts_evaluate_ack_resolve_and_deliver_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-alerts-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("alerts.db").display());
    let hash = hash_password("InitPass!234");
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user("a-admin", "aadmin", "Alerts Admin", None, &hash, "active")
            .await
            .unwrap();
        store
            .assign_role("a-admin", "role-super-admin")
            .await
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        store
            .record_metric_rollup(
                "local",
                "cpu.usage_pct",
                "",
                60_000,
                now / 60_000 * 60_000,
                95.0,
            )
            .await
            .unwrap();
    });
    drop(rt);

    let mock = MockWebhook::start();
    let hook_url = format!("http://127.0.0.1:{}/hook", mock.port);

    let config_path = dir.join("server.toml");
    std::fs::write(
        &config_path,
        format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
             [database]\nurl = \"{db_url}\"\n\
             [agent]\nsocket = \"{}\"\n\
             [secrets]\nmaster_key_file = \"{}\"\n\
             [logging]\ndir = \"{}\"\n",
            dir.join("missing.sock").display(),
            dir.join("master.key").display(),
            dir.join("logs").display()
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_rspanel-server"))
        .arg("--config")
        .arg(&config_path)
        .env("RSPANEL_ALERT_EVAL_INTERVAL_MS", "200")
        .env("RSPANEL_ALERT_RETRY_BASE_MS", "20")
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
        Some("{\"username\":\"aadmin\",\"password\":\"InitPass!234\"}"),
    );
    assert_eq!(login.status, 200, "login failed: {}", login.body);
    let cookie = login
        .headers
        .iter()
        .find(|(k, _)| k == "set-cookie")
        .map(|(_, v)| v.split(';').next().unwrap().to_string())
        .unwrap();
    let csrf = json(&login)["csrf_token"].as_str().unwrap().to_string();
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())];

    // Validation rejects insecure http without explicit opt-in and malformed configs.
    let bad = http(
        port,
        "POST",
        "/api/v1/alert-channels",
        &auth,
        Some(&format!(
            "{{\"name\":\"badhttp\",\"kind\":\"webhook\",\"config\":{{\"url\":\"{hook_url}\"}},\"enabled\":true}}"
        )),
    );
    assert_eq!(
        bad.status, 400,
        "expected 400 for insecure http: {}",
        bad.body
    );
    let bad_smtp = http(
        port,
        "POST",
        "/api/v1/alert-channels",
        &auth,
        Some(
            "{\"name\":\"badsmtp\",\"kind\":\"smtp\",\"config\":{\"host\":\"smtp.example.com\",\"to\":[\"a@example.com\"]},\"enabled\":true}",
        ),
    );
    assert_eq!(bad_smtp.status, 400);
    let bad_rule = http(
        port,
        "POST",
        "/api/v1/alert-rules",
        &auth,
        Some(
            "{\"name\":\"badrule\",\"kind\":\"metric_threshold\",\"target\":{\"metric\":\"cpu.usage_pct\",\"operator\":\"~\",\"threshold\":1},\"severity\":\"warning\"}",
        ),
    );
    assert_eq!(bad_rule.status, 400);

    // Create a valid webhook channel; secret is stored encrypted and never echoed.
    let created_ch = http(
        port,
        "POST",
        "/api/v1/alert-channels",
        &auth,
        Some(&format!(
            "{{\"name\":\"ops-hook\",\"kind\":\"webhook\",\"config\":{{\"url\":\"{hook_url}\",\"allow_insecure_http\":true,\"secret\":\"topsecret\",\"headers\":{{\"X-Custom\":\"abc\"}}}},\"enabled\":true}}"
        )),
    );
    assert_eq!(
        created_ch.status, 201,
        "create channel: {}",
        created_ch.body
    );
    let ch_json = json(&created_ch);
    assert_eq!(ch_json["has_secret"], true);
    assert!(ch_json["config"].get("secret").is_none());
    let ch_id = ch_json["id"].as_str().unwrap().to_string();

    // Test send signs the payload and includes custom header.
    let test_resp = http(
        port,
        "POST",
        &format!("/api/v1/alert-channels/{ch_id}/test"),
        &auth,
        None,
    );
    assert_eq!(test_resp.status, 200, "test send: {}", test_resp.body);
    let test_json = json(&test_resp);
    assert_eq!(
        test_json["ok"], true,
        "test send failed: {}",
        test_resp.body
    );
    assert_eq!(test_json["response_code"], 200);
    let cap = mock.wait_for("alert.test", Duration::from_secs(5));
    assert_eq!(cap.method, "POST");
    assert_eq!(cap.path, "/hook");
    assert_eq!(cap.headers.get("x-custom").map(String::as_str), Some("abc"));
    let ts = cap.headers.get("x-rspanel-timestamp").unwrap();
    let sig = cap.headers.get("x-rspanel-signature").unwrap();
    assert_eq!(
        *sig,
        format!("sha256={}", hmac_hex("topsecret", &cap.body, ts))
    );
    let payload: serde_json::Value = serde_json::from_str(&cap.body).unwrap();
    assert_eq!(payload["event"], "alert.test");

    // SSRF policy blocks metadata targets at delivery time.
    let ssrf_ch = http(
        port,
        "POST",
        "/api/v1/alert-channels",
        &auth,
        Some(
            "{\"name\":\"ssrf\",\"kind\":\"webhook\",\"config\":{\"url\":\"http://169.254.169.254/latest\",\"allow_insecure_http\":true},\"enabled\":true}",
        ),
    );
    assert_eq!(ssrf_ch.status, 201);
    let ssrf_id = json(&ssrf_ch)["id"].as_str().unwrap().to_string();
    let ssrf_test = http(
        port,
        "POST",
        &format!("/api/v1/alert-channels/{ssrf_id}/test"),
        &auth,
        None,
    );
    assert_eq!(ssrf_test.status, 200);
    let ssrf_json = json(&ssrf_test);
    assert_eq!(ssrf_json["ok"], false);
    assert!(
        ssrf_json["error"]
            .as_str()
            .unwrap_or("")
            .contains("blocked"),
        "expected SSRF block: {}",
        ssrf_test.body
    );
    let del_ssrf = http(
        port,
        "DELETE",
        &format!("/api/v1/alert-channels/{ssrf_id}"),
        &auth,
        None,
    );
    assert_eq!(del_ssrf.status, 204);

    // Metric threshold rule triggers an active alert, notifies once, then can be acked.
    let rule_resp = http(
        port,
        "POST",
        "/api/v1/alert-rules",
        &auth,
        Some(&format!(
            "{{\"name\":\"High CPU\",\"kind\":\"metric_threshold\",\"severity\":\"critical\",\"target\":{{\"metric\":\"cpu.usage_pct\",\"operator\":\">\",\"threshold\":90,\"duration_secs\":0}},\"channel_ids\":[\"{ch_id}\"],\"cooldown_secs\":60}}"
        )),
    );
    assert_eq!(rule_resp.status, 201, "create rule: {}", rule_resp.body);
    let rule_id = json(&rule_resp)["id"].as_str().unwrap().to_string();

    let mut active_event = String::new();
    assert!(
        wait_until(Duration::from_secs(8), || {
            let ev = http(
                port,
                "GET",
                "/api/v1/alert-events?status=active",
                &[("Cookie", cookie.clone())],
                None,
            );
            if ev.status != 200 {
                return false;
            }
            let body = json(&ev);
            if let Some(item) = body["items"].as_array().and_then(|a| a.first())
                && item["rule_id"] == rule_id.as_str()
            {
                active_event = item["id"].as_str().unwrap().to_string();
                return true;
            }
            false
        }),
        "alert event did not become active"
    );
    let triggered = mock.wait_for("alert.triggered", Duration::from_secs(5));
    assert!(triggered.body.contains(&active_event));

    // Delivery success recorded; event detail returns deliveries.
    let mut delivery_count = 0usize;
    assert!(
        wait_until(Duration::from_secs(5), || {
            let d = http(
                port,
                "GET",
                &format!("/api/v1/alert-deliveries?event_id={active_event}"),
                &[("Cookie", cookie.clone())],
                None,
            );
            if d.status != 200 {
                return false;
            }
            let items = json(&d)["items"].as_array().unwrap().clone();
            delivery_count = items.len();
            items
                .iter()
                .any(|i| i["status"] == "success" && i["response_code"] == 200)
        }),
        "successful delivery not recorded"
    );
    assert_eq!(delivery_count, 1);
    let detail = http(
        port,
        "GET",
        &format!("/api/v1/alert-events/{active_event}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(detail.status, 200);
    let detail_json = json(&detail);
    assert_eq!(detail_json["event"]["id"], active_event.as_str());
    assert_eq!(detail_json["event"]["detail"]["observed"]["value"], 95.0);
    assert_eq!(detail_json["deliveries"].as_array().unwrap().len(), 1);

    // Acknowledging suppresses re-notification even with zero cooldown.
    let ack = http(
        port,
        "POST",
        &format!("/api/v1/alert-events/{active_event}/ack"),
        &auth,
        None,
    );
    assert_eq!(ack.status, 200, "ack: {}", ack.body);
    assert_eq!(json(&ack)["status"], "acknowledged");
    // Even after removing the cooldown, an acknowledged alert stays silent.
    let zero_cd = http(
        port,
        "PATCH",
        &format!("/api/v1/alert-rules/{rule_id}"),
        &auth,
        Some("{\"cooldown_secs\":0}"),
    );
    assert_eq!(zero_cd.status, 200);
    std::thread::sleep(Duration::from_millis(900));
    let d = http(
        port,
        "GET",
        &format!("/api/v1/alert-deliveries?event_id={active_event}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&d)["items"].as_array().unwrap().len(), 1);

    // Disabling the rule resolves the event and sends a recovery notification.
    let patch = http(
        port,
        "PATCH",
        &format!("/api/v1/alert-rules/{rule_id}"),
        &auth,
        Some("{\"enabled\":false}"),
    );
    assert_eq!(patch.status, 200, "patch rule: {}", patch.body);
    assert_eq!(json(&patch)["enabled"], false);
    assert!(
        wait_until(Duration::from_secs(5), || {
            let ev = http(
                port,
                "GET",
                &format!("/api/v1/alert-events/{active_event}"),
                &[("Cookie", cookie.clone())],
                None,
            );
            ev.status == 200 && json(&ev)["event"]["status"] == "resolved"
        }),
        "alert event was not resolved after rule disabled"
    );
    let resolved = mock.wait_for("alert.resolved", Duration::from_secs(5));
    assert!(resolved.body.contains(&active_event));
    let del_rule = http(
        port,
        "DELETE",
        &format!("/api/v1/alert-rules/{rule_id}"),
        &auth,
        None,
    );
    assert_eq!(del_rule.status, 204);

    // Manual resolve stays suppressed while condition remains true.
    let rule2 = http(
        port,
        "POST",
        "/api/v1/alert-rules",
        &auth,
        Some(
            "{\"name\":\"Any CPU\",\"kind\":\"metric_threshold\",\"severity\":\"info\",\"target\":{\"metric\":\"cpu.usage_pct\",\"operator\":\">\",\"threshold\":0},\"channel_ids\":[],\"cooldown_secs\":0}",
        ),
    );
    assert_eq!(rule2.status, 201);
    let rule2_id = json(&rule2)["id"].as_str().unwrap().to_string();
    let mut rule2_event = String::new();
    assert!(
        wait_until(Duration::from_secs(5), || {
            let ev = http(
                port,
                "GET",
                "/api/v1/alert-events?status=active",
                &[("Cookie", cookie.clone())],
                None,
            );
            if ev.status != 200 {
                return false;
            }
            let body = json(&ev);
            if let Some(item) = body["items"]
                .as_array()
                .and_then(|a| a.iter().find(|i| i["rule_id"] == rule2_id.as_str()))
            {
                rule2_event = item["id"].as_str().unwrap().to_string();
                return true;
            }
            false
        }),
        "second rule did not trigger"
    );
    let manual = http(
        port,
        "POST",
        &format!("/api/v1/alert-events/{rule2_event}/resolve"),
        &auth,
        None,
    );
    assert_eq!(manual.status, 200);
    assert_eq!(json(&manual)["status"], "resolved");
    std::thread::sleep(Duration::from_millis(900));
    let evs = http(
        port,
        "GET",
        "/api/v1/alert-events?status=active",
        &[("Cookie", cookie.clone())],
        None,
    );
    let still_active = json(&evs)["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["rule_id"] == rule2_id.as_str());
    assert!(
        !still_active,
        "manually resolved alert re-fired without recovery"
    );
    let upd2 = http(
        port,
        "PATCH",
        &format!("/api/v1/alert-rules/{rule2_id}"),
        &auth,
        Some("{\"severity\":\"warning\"}"),
    );
    assert_eq!(upd2.status, 200);
    assert_eq!(json(&upd2)["severity"], "warning");
    let del2 = http(
        port,
        "DELETE",
        &format!("/api/v1/alert-rules/{rule2_id}"),
        &auth,
        None,
    );
    assert_eq!(del2.status, 204);
    let del2_again = http(
        port,
        "DELETE",
        &format!("/api/v1/alert-rules/{rule2_id}"),
        &auth,
        None,
    );
    assert_eq!(del2_again.status, 404);

    // Event-count rule evaluates recent auth.login.failure events.
    let event_rule = http(
        port,
        "POST",
        "/api/v1/alert-rules",
        &auth,
        Some(
            "{\"name\":\"Login failures\",\"kind\":\"event\",\"severity\":\"warning\",\"target\":{\"event_type\":\"auth.login.failure\",\"count\":2,\"window_secs\":60},\"channel_ids\":[],\"cooldown_secs\":300}",
        ),
    );
    assert_eq!(event_rule.status, 201, "event rule: {}", event_rule.body);
    let event_rule_id = json(&event_rule)["id"].as_str().unwrap().to_string();
    for _ in 0..2 {
        let bad_login = http(
            port,
            "POST",
            "/api/v1/auth/login",
            &[],
            Some("{\"username\":\"aadmin\",\"password\":\"wrong-password\"}"),
        );
        assert_eq!(bad_login.status, 401);
    }
    assert!(
        wait_until(Duration::from_secs(6), || {
            let ev = http(
                port,
                "GET",
                "/api/v1/alert-events?status=active",
                &[("Cookie", cookie.clone())],
                None,
            );
            if ev.status != 200 {
                return false;
            }
            let body = json(&ev);
            body["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["rule_id"] == event_rule_id.as_str() && i["title"] == "Login failures")
        }),
        "event rule did not trigger from login failures"
    );
    let event_rule_disable = http(
        port,
        "PATCH",
        &format!("/api/v1/alert-rules/{event_rule_id}"),
        &auth,
        Some("{\"enabled\":false}"),
    );
    assert_eq!(event_rule_disable.status, 200);
    assert!(
        wait_until(Duration::from_secs(5), || {
            let ev = http(
                port,
                "GET",
                "/api/v1/alert-events?status=resolved&severity=warning",
                &[("Cookie", cookie.clone())],
                None,
            );
            ev.status == 200
                && json(&ev)["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["rule_id"] == event_rule_id.as_str())
        }),
        "event rule alert did not resolve"
    );

    // Channel secret update rotates the stored secret and signs with the new one.
    let upd_ch = http(
        port,
        "PATCH",
        &format!("/api/v1/alert-channels/{ch_id}"),
        &auth,
        Some(&format!(
            "{{\"name\":\"ops-hook-2\",\"config\":{{\"url\":\"{hook_url}\",\"allow_insecure_http\":true,\"secret\":\"rotated\",\"headers\":{{\"X-Custom\":\"xyz\"}}}}}}"
        )),
    );
    assert_eq!(upd_ch.status, 200, "update channel: {}", upd_ch.body);
    let upd_json = json(&upd_ch);
    assert_eq!(upd_json["name"], "ops-hook-2");
    assert_eq!(upd_json["has_secret"], true);
    assert!(upd_json["config"].get("secret").is_none());
    let test2 = http(
        port,
        "POST",
        &format!("/api/v1/alert-channels/{ch_id}/test"),
        &auth,
        None,
    );
    assert_eq!(test2.status, 200);
    assert_eq!(json(&test2)["ok"], true);
    let _ = mock.wait_for("alert.test", Duration::from_secs(5));
    // wait until the rotated request with the new header arrives
    let started = Instant::now();
    let cap2 = loop {
        let latest = mock
            .captured
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|c| {
                c.body.contains("alert.test")
                    && c.headers.get("x-custom").map(String::as_str) == Some("xyz")
            })
            .cloned();
        if let Some(c) = latest {
            break c;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "rotated webhook not received"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let ts2 = cap2.headers.get("x-rspanel-timestamp").unwrap();
    let sig2 = cap2.headers.get("x-rspanel-signature").unwrap();
    assert_eq!(
        *sig2,
        format!("sha256={}", hmac_hex("rotated", &cap2.body, ts2))
    );
    // Clearing secret explicitly removes it and sends unsigned payloads.
    let clear = http(
        port,
        "PATCH",
        &format!("/api/v1/alert-channels/{ch_id}"),
        &auth,
        Some(&format!(
            "{{\"config\":{{\"url\":\"{hook_url}\",\"allow_insecure_http\":true,\"secret\":\"\"}}}}"
        )),
    );
    assert_eq!(clear.status, 200, "clear secret: {}", clear.body);
    assert_eq!(json(&clear)["has_secret"], false);
    let del_ch = http(
        port,
        "DELETE",
        &format!("/api/v1/alert-channels/{ch_id}"),
        &auth,
        None,
    );
    assert_eq!(del_ch.status, 204);

    // Failed deliveries retry up to 5 attempts and record each failure.
    let closed_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);
    let dead_ch = http(
        port,
        "POST",
        "/api/v1/alert-channels",
        &auth,
        Some(&format!(
            "{{\"name\":\"dead-hook\",\"kind\":\"webhook\",\"config\":{{\"url\":\"http://127.0.0.1:{closed_port}/hook\",\"allow_insecure_http\":true}},\"enabled\":true}}"
        )),
    );
    assert_eq!(dead_ch.status, 201, "dead channel: {}", dead_ch.body);
    let dead_ch_id = json(&dead_ch)["id"].as_str().unwrap().to_string();
    let dead_rule = http(
        port,
        "POST",
        "/api/v1/alert-rules",
        &auth,
        Some(&format!(
            "{{\"name\":\"Dead channel alert\",\"kind\":\"metric_threshold\",\"severity\":\"warning\",\"target\":{{\"metric\":\"cpu.usage_pct\",\"operator\":\">\",\"threshold\":0}},\"channel_ids\":[\"{dead_ch_id}\"],\"cooldown_secs\":300}}"
        )),
    );
    assert_eq!(dead_rule.status, 201, "dead rule: {}", dead_rule.body);
    let dead_rule_id = json(&dead_rule)["id"].as_str().unwrap().to_string();
    let mut dead_event = String::new();
    assert!(
        wait_until(Duration::from_secs(5), || {
            let ev = http(
                port,
                "GET",
                "/api/v1/alert-events?status=active",
                &[("Cookie", cookie.clone())],
                None,
            );
            if ev.status != 200 {
                return false;
            }
            if let Some(item) = json(&ev)["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["rule_id"] == dead_rule_id.as_str())
            {
                dead_event = item["id"].as_str().unwrap().to_string();
                return true;
            }
            false
        }),
        "dead channel rule did not trigger"
    );
    let mut dead_snapshot = String::new();
    assert!(
        wait_until(Duration::from_secs(6), || {
            let d = http(
                port,
                "GET",
                &format!("/api/v1/alert-deliveries?event_id={dead_event}"),
                &[("Cookie", cookie.clone())],
                None,
            );
            if d.status != 200 {
                return false;
            }
            dead_snapshot = d.body.clone();
            let items = json(&d)["items"].as_array().unwrap().clone();
            items.len() == 5
                && items.iter().all(|i| i["status"] == "failed")
                && items
                    .iter()
                    .map(|i| i["attempt"].as_i64().unwrap())
                    .collect::<Vec<_>>()
                    == vec![1, 2, 3, 4, 5]
        }),
        "failed deliveries did not retry 5 times: {dead_snapshot}"
    );
    let del_dead_rule = http(
        port,
        "DELETE",
        &format!("/api/v1/alert-rules/{dead_rule_id}"),
        &auth,
        None,
    );
    assert_eq!(del_dead_rule.status, 204);
    let del_dead_ch = http(
        port,
        "DELETE",
        &format!("/api/v1/alert-channels/{dead_ch_id}"),
        &auth,
        None,
    );
    assert_eq!(del_dead_ch.status, 204);
}
