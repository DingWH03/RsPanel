use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_storage::{AccessEventRow, Store};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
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
        .set_read_timeout(Some(Duration::from_secs(10)))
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

#[test]
fn metrics_rollup_query_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-metrics-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("metrics.db").display());
    let hash = hash_password("InitPass!234");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let base_ts = now_ms / 60_000 * 60_000 - 3 * 60_000;
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user("m-admin", "madmin", "Metrics Admin", None, &hash, "active")
            .await
            .unwrap();
        store
            .assign_role("m-admin", "role-super-admin")
            .await
            .unwrap();
        for i in 0..3i64 {
            let ts = base_ts + i * 60_000;
            store
                .record_metric_rollup("local", "cpu.usage_pct", "", 60_000, ts, 10.0 + i as f64)
                .await
                .unwrap();
            store
                .record_metric_rollup(
                    "local",
                    "mem.used_bytes",
                    "",
                    60_000,
                    ts,
                    1024.0 * (i + 1) as f64,
                )
                .await
                .unwrap();
            store
                .record_metric_rollup("local", "load.1m", "", 60_000, ts, 0.5 + i as f64)
                .await
                .unwrap();
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        for (id, kind, user, ip) in [
            ("ev-panel", "panel_login", "madmin", None),
            ("ev-ssh", "ssh_login", "dwh", Some("10.0.0.9")),
        ] {
            store
                .insert_access_event(&AccessEventRow {
                    id: id.into(),
                    ts: now,
                    host_id: "local".into(),
                    kind: kind.into(),
                    username: Some(user.into()),
                    source_ip: ip.map(str::to_string),
                    source_port: Some(22),
                    target: Some("test".into()),
                    result: "success".into(),
                    session_ref: None,
                    request_id: None,
                    detail: Some(serde_json::json!({"method": "password"})),
                })
                .await
                .unwrap();
        }
    });
    drop(rt);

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
        Some("{\"username\":\"madmin\",\"password\":\"InitPass!234\"}"),
    );
    assert_eq!(login.status, 200);
    let cookie = login
        .headers
        .iter()
        .find(|(k, _)| k == "set-cookie")
        .map(|(_, v)| v.split(';').next().unwrap().to_string())
        .unwrap();
    let csrf = json(&login)["csrf_token"].as_str().unwrap().to_string();
    let from = base_ts - 60_000;
    let to = base_ts + 5 * 60_000;
    let single = http(
        port,
        "GET",
        &format!("/api/v1/hosts/local/metrics?from={from}&to={to}&metric=cpu.usage_pct"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(single.status, 200, "body: {}", single.body);
    let body = json(&single);
    let series = body.as_array().unwrap();
    assert_eq!(series.len(), 1);
    assert_eq!(series[0]["metric"], "cpu.usage_pct");
    let points = series[0]["points"].as_array().unwrap();
    assert_eq!(points.len(), 3);
    assert_eq!(points[0]["value"], 10.0);
    assert_eq!(points[2]["value"], 12.0);

    let all = http(
        port,
        "GET",
        &format!("/api/v1/hosts/local/metrics?from={from}&to={to}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(all.status, 200);
    let all_body = json(&all);
    let metrics: Vec<&str> = all_body
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["metric"].as_str().unwrap())
        .collect();
    assert!(metrics.contains(&"cpu.usage_pct"));
    assert!(metrics.contains(&"mem.used_bytes"));
    assert!(metrics.contains(&"load.1m"));

    // Access-event monitoring API filter
    let events = http(
        port,
        "GET",
        "/api/v1/hosts/local/access-events?kind=ssh_login&limit=10",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(events.status, 200);
    let ev_body = json(&events);
    let items = ev_body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["username"], "dwh");
    assert_eq!(items[0]["source_ip"], "10.0.0.9");

    // SQL retention cleanup API
    let cleanup = http(
        port,
        "POST",
        "/api/v1/hosts/local/logs/cleanup",
        &[("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf)],
        Some("{\"target\":\"sql_retention\",\"confirm\":true}"),
    );
    assert_eq!(cleanup.status, 200, "cleanup failed: {}", cleanup.body);
    assert_eq!(json(&cleanup)["ok"], true);
}
