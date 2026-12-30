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
        "databases.capabilities" => ok(json!({
            "engines": [
                {"engine":"mysql","installed":true,"version":"MariaDB 11","client":"mariadb","service":"mariadb"},
                {"engine":"postgresql","installed":false,"version":null,"client":null,"service":"postgresql"},
                {"engine":"redis","installed":false,"version":null,"client":null,"service":"redis-server"}
            ]
        })),
        "databases.test_connection" => {
            ok(json!({"host": params["host"], "port": params["port"], "ok": true}))
        }
        "databases.test_auth" => {
            if params["username"] == "baduser" || params["password"] == "bad-password" {
                err(-32000, "connection_failed", "access denied for mock auth")
            } else {
                ok(json!({
                    "ok": true,
                    "engine": params["engine"],
                    "version": if params["engine"] == "postgresql" { "16.1-mock" } else { "8.0-mock" }
                }))
            }
        }
        "databases.install" => {
            if params["port"].as_u64() == Some(5999) {
                err(-32000, "operation_failed", "mock install failure")
            } else {
                ok(json!({
                    "engine": params["engine"],
                    "version": "16.1-mock",
                    "service_name": "postgresql",
                    "port": params["port"],
                    "listen_host": "127.0.0.1",
                    "status": "running",
                    "observed": {
                        "engine": params["engine"],
                        "service_name": "postgresql",
                        "port": params["port"],
                        "listen_host": "127.0.0.1",
                        "version": "16.1-mock"
                    }
                }))
            }
        }
        "databases.instance_action" => ok(json!({
            "service": params["service_name"],
            "action": params["action"],
            "state": if params["action"] == "stop" { "inactive" } else { "active" },
            "active": params["action"] != "stop"
        })),
        "databases.list_databases" => ok(json!({
            "engine": params["engine"],
            "supported": params["engine"] != "redis",
            "items": [{"name":"appdb"}, {"name":"shop"}]
        })),
        "databases.create_database" => {
            ok(json!({"name": params["name"], "engine": params["engine"], "ok": true}))
        }
        "databases.drop_database" => ok(json!({"name": params["name"], "dropped": true})),
        "databases.list_users" => ok(json!({
            "engine": params["engine"],
            "supported": params["engine"] != "redis",
            "items": [
                {"username":"appuser","host":"localhost"},
                {"username":"root","host":"127.0.0.1"}
            ]
        })),
        "databases.create_user" => ok(
            json!({"username": params["username"], "host": params["user_host"], "created": true}),
        ),
        "databases.drop_user" => ok(
            json!({"username": params["username"], "host": params["user_host"], "dropped": true}),
        ),
        "databases.grant" => ok(json!({
            "username": params["username"],
            "host": params["user_host"],
            "database": params["database"],
            "privileges": params["privileges"],
            "revoked": params["revoke"]
        })),
        "databases.change_password" => ok(json!({
            "username": params["username"],
            "host": params["user_host"],
            "password_changed": true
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
        if st == "failed" || st == "succeeded" {
            panic!("unexpected job status: {}", job.body);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("job {job_id} did not reach {expect}");
}

#[test]
fn database_install_adopt_accounts_credentials_and_audit_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-db-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("db.db").display());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user(
                "u-admin",
                "dadmin",
                "DB Admin",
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
                "dviewer",
                "DB Viewer",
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
        Some("{\"username\":\"dadmin\",\"password\":\"InitPass!234\"}"),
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

    // Viewer can read but cannot mutate/reveal.
    let vlogin = http(
        port,
        "POST",
        "/api/v1/auth/login",
        &[],
        Some("{\"username\":\"dviewer\",\"password\":\"ViewPass!234\"}"),
    );
    let vcookie = header(&vlogin, "set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let vcsrf = json(&vlogin)["csrf_token"].as_str().unwrap().to_string();
    let vauth = [("Cookie", vcookie), ("X-Rspanel-CSRF", vcsrf)];

    let caps = http(
        port,
        "GET",
        "/api/v1/database-instances?host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(caps.status, 200, "caps: {}", caps.body);
    assert_eq!(json(&caps)["engines"].as_array().unwrap().len(), 3);
    assert_eq!(json(&caps)["items"].as_array().unwrap().len(), 0);
    let forbidden = http(
        port,
        "POST",
        "/api/v1/database-instances/install",
        &vauth,
        Some(&json!({"engine":"mysql"}).to_string()),
    );
    assert_eq!(forbidden.status, 403, "viewer install: {}", forbidden.body);

    // Install with generated password, verify secret handling.
    let install = http(
        port,
        "POST",
        "/api/v1/database-instances/install",
        &auth,
        Some(
            &json!({
                "host_id":"local", "engine":"postgresql", "name":"pg-main",
                "port": 55432, "listen_host":"127.0.0.1", "admin_user":"postgres"
            })
            .to_string(),
        ),
    );
    assert_eq!(install.status, 202, "install: {}", install.body);
    let install_job_id = json(&install)["id"].as_str().unwrap().to_string();
    let ijob = wait_job(port, &cookie, &install_job_id, "succeeded");
    assert_eq!(ijob["status"], "succeeded");
    let list = http(
        port,
        "GET",
        "/api/v1/database-instances?host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    let items = json(&list)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "list: {}", list.body);
    let pg = &items[0];
    assert_eq!(pg["name"], "pg-main");
    assert_eq!(pg["status"], "running");
    assert_eq!(pg["managed"], "panel");
    assert_eq!(pg["version"], "16.1-mock");
    assert_eq!(pg["has_password"], true);
    assert_eq!(pg["service_name"], "postgresql");
    let pg_id = pg["id"].as_str().unwrap().to_string();
    let generated_admin_pw = {
        let st = agent.lock().unwrap();
        let call = st
            .calls
            .iter()
            .find(|(m, _)| m == "databases.install")
            .unwrap();
        let pw = call.1["admin_password"].as_str().unwrap().to_string();
        assert!(pw.len() >= 24, "generated password too short");
        assert!(!ijob.to_string().contains(&pw));
        pw
    };
    let detail = http(
        port,
        "GET",
        &format!("/api/v1/database-instances/{pg_id}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(detail.status, 200);
    assert!(
        !detail.body.contains(&generated_admin_pw),
        "detail leaked admin password"
    );
    // Duplicate port rejected.
    let dup = http(
        port,
        "POST",
        "/api/v1/database-instances/install",
        &auth,
        Some(&json!({"engine":"mysql","port":55432,"name":"dup"}).to_string()),
    );
    assert_eq!(dup.status, 409, "dup port: {}", dup.body);
    // Failed install marks instance error.
    let failed_install = http(
        port,
        "POST",
        "/api/v1/database-instances/install",
        &auth,
        Some(&json!({"engine":"redis","port":5999,"name":"redis-fail"}).to_string()),
    );
    assert_eq!(
        failed_install.status, 202,
        "failed install queue: {}",
        failed_install.body
    );
    wait_job(
        port,
        &cookie,
        json(&failed_install)["id"].as_str().unwrap(),
        "failed",
    );
    let list2 = http(
        port,
        "GET",
        "/api/v1/database-instances?host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    let failed_item = json(&list2)["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "redis-fail")
        .unwrap()
        .clone();
    assert_eq!(failed_item["status"], "error");
    assert!(
        failed_item["last_error"]
            .as_str()
            .unwrap_or("")
            .contains("mock install failure")
    );
    // Forget failed instance cleans it up.
    let bad_forget = http(
        port,
        "DELETE",
        &format!(
            "/api/v1/database-instances/{}",
            failed_item["id"].as_str().unwrap()
        ),
        &auth,
        None,
    );
    assert_eq!(
        bad_forget.status, 400,
        "forget without flag: {}",
        bad_forget.body
    );
    let forget_failed = http(
        port,
        "DELETE",
        &format!(
            "/api/v1/database-instances/{}?forget=true",
            failed_item["id"].as_str().unwrap()
        ),
        &auth,
        None,
    );
    assert_eq!(forget_failed.status, 204);

    // Reveal admin credential requires secrets:reveal and is audited without plaintext.
    let reveal_forbidden = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{pg_id}/reveal-credential"),
        &vauth,
        Some(&json!({"kind":"admin"}).to_string()),
    );
    assert_eq!(
        reveal_forbidden.status, 403,
        "viewer reveal: {}",
        reveal_forbidden.body
    );
    let reveal = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{pg_id}/reveal-credential"),
        &auth,
        Some(&json!({"kind":"admin"}).to_string()),
    );
    assert_eq!(reveal.status, 200, "reveal: {}", reveal.body);
    assert_eq!(json(&reveal)["password"], generated_admin_pw);
    assert_eq!(json(&reveal)["username"], "postgres");
    assert_eq!(header(&reveal, "cache-control"), Some("no-store"));

    // Adopt existing instance; bad credentials rejected.
    let bad_adopt = http(
        port,
        "POST",
        "/api/v1/database-instances/adopt",
        &auth,
        Some(
            &json!({
                "engine":"mysql","name":"mysql-bad","listen_host":"127.0.0.1","port":3306,
                "admin_user":"baduser","admin_password":"BadPass123!"
            })
            .to_string(),
        ),
    );
    assert_eq!(bad_adopt.status, 422, "bad adopt: {}", bad_adopt.body);
    assert!(bad_adopt.body.to_lowercase().contains("connection"));
    let adopt = http(
        port,
        "POST",
        "/api/v1/database-instances/adopt",
        &auth,
        Some(
            &json!({
                "engine":"mysql","name":"mysql-existing","listen_host":"127.0.0.1","port":3306,
                "admin_user":"root","admin_password":"AdoptPass123!"
            })
            .to_string(),
        ),
    );
    assert_eq!(adopt.status, 201, "adopt: {}", adopt.body);
    let my_id = json(&adopt)["id"].as_str().unwrap().to_string();
    assert_eq!(json(&adopt)["managed"], "existing");
    assert_eq!(json(&adopt)["status"], "running");
    assert!(!adopt.body.contains("AdoptPass123!"));
    // Actions start/stop/restart.
    for (action, expected) in [
        ("stop", "stopped"),
        ("start", "running"),
        ("restart", "running"),
    ] {
        let resp = http(
            port,
            "POST",
            &format!("/api/v1/database-instances/{my_id}/actions"),
            &auth,
            Some(&json!({"action": action}).to_string()),
        );
        assert_eq!(resp.status, 200, "action {action}: {}", resp.body);
        assert_eq!(json(&resp)["status"], expected);
    }
    let test_auth = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{my_id}/test-connection"),
        &auth,
        None,
    );
    assert_eq!(test_auth.status, 200, "test auth: {}", test_auth.body);
    assert_eq!(json(&test_auth)["version"], "8.0-mock");

    // Databases list/create/drop.
    let dbs = http(
        port,
        "GET",
        &format!("/api/v1/database-instances/{my_id}/databases"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(dbs.status, 200, "dbs: {}", dbs.body);
    assert_eq!(json(&dbs)["items"].as_array().unwrap().len(), 2);
    let create_db = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{my_id}/databases"),
        &auth,
        Some(&json!({"name":"appdb","charset":"utf8mb4"}).to_string()),
    );
    assert_eq!(create_db.status, 201, "create db: {}", create_db.body);
    let dup_db = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{my_id}/databases"),
        &auth,
        Some(&json!({"name":"appdb"}).to_string()),
    );
    assert_eq!(dup_db.status, 409, "dup db: {}", dup_db.body);
    let bad_db = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{my_id}/databases"),
        &auth,
        Some(&json!({"name":"bad;name"}).to_string()),
    );
    assert_eq!(bad_db.status, 400);
    let bad_drop = http(
        port,
        "DELETE",
        &format!("/api/v1/database-instances/{my_id}/databases/appdb?confirm_name=wrong"),
        &auth,
        None,
    );
    assert_eq!(bad_drop.status, 400);
    let drop_db = http(
        port,
        "DELETE",
        &format!("/api/v1/database-instances/{my_id}/databases/appdb?confirm_name=appdb"),
        &auth,
        None,
    );
    assert_eq!(drop_db.status, 204, "drop db: {}", drop_db.body);

    // Users list/create/update/delete + reveal managed user password.
    let users = http(
        port,
        "GET",
        &format!("/api/v1/database-instances/{my_id}/users"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(users.status, 200, "users: {}", users.body);
    let user_pw = "UserPass!234";
    let create_user = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{my_id}/users"),
        &auth,
        Some(
            &json!({
                "username":"appuser", "password":user_pw, "user_host":"localhost",
                "grants":[{"database":"shop","privileges":["SELECT","INSERT"]}]
            })
            .to_string(),
        ),
    );
    assert_eq!(create_user.status, 201, "create user: {}", create_user.body);
    assert!(
        !create_user.body.contains(user_pw),
        "create user leaked password"
    );
    let users2 = http(
        port,
        "GET",
        &format!("/api/v1/database-instances/{my_id}/users"),
        &[("Cookie", cookie.clone())],
        None,
    );
    let uitems = json(&users2)["items"].as_array().unwrap().clone();
    let appuser = uitems.iter().find(|u| u["username"] == "appuser").unwrap();
    assert!(
        appuser["managed_id"].is_string(),
        "managed merge: {}",
        users2.body
    );
    assert_eq!(appuser["has_password"], true);
    assert_eq!(appuser["grants"][0]["database"], "shop");

    let new_pw = "NewUserPass456!";
    let patch_pw = http(
        port,
        "PATCH",
        &format!("/api/v1/database-instances/{my_id}/users/appuser"),
        &auth,
        Some(&json!({"user_host":"localhost","password":new_pw}).to_string()),
    );
    assert_eq!(patch_pw.status, 200, "patch pw: {}", patch_pw.body);
    assert!(!patch_pw.body.contains(new_pw));
    let reveal_user = http(
        port,
        "POST",
        &format!("/api/v1/database-instances/{my_id}/reveal-credential"),
        &auth,
        Some(&json!({"kind":"user","username":"appuser","user_host":"localhost"}).to_string()),
    );
    assert_eq!(reveal_user.status, 200, "reveal user: {}", reveal_user.body);
    assert_eq!(json(&reveal_user)["password"], new_pw);
    let patch_grant = http(
        port,
        "PATCH",
        &format!("/api/v1/database-instances/{my_id}/users/appuser"),
        &auth,
        Some(&json!({"user_host":"localhost","grants":[{"database":"appdb","privileges":["SELECT"]}]}).to_string()),
    );
    assert_eq!(patch_grant.status, 200, "patch grant: {}", patch_grant.body);
    let patch_revoke = http(
        port,
        "PATCH",
        &format!("/api/v1/database-instances/{my_id}/users/appuser"),
        &auth,
        Some(&json!({"user_host":"localhost","revoke":[{"database":"appdb","privileges":["SELECT"]}]}).to_string()),
    );
    assert_eq!(
        patch_revoke.status, 200,
        "patch revoke: {}",
        patch_revoke.body
    );
    let bad_delete_user = http(
        port,
        "DELETE",
        &format!("/api/v1/database-instances/{my_id}/users/appuser"),
        &auth,
        None,
    );
    assert_eq!(bad_delete_user.status, 400);
    let delete_user = http(
        port,
        "DELETE",
        &format!("/api/v1/database-instances/{my_id}/users/appuser?confirm=true&host=localhost"),
        &auth,
        None,
    );
    assert_eq!(delete_user.status, 204, "delete user: {}", delete_user.body);
    assert!(
        agent
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(m, p)| m == "databases.change_password"
                && p["new_password"].as_str() == Some(new_pw)),
        "agent did not receive password change"
    );

    // Forget both instances.
    for id in [&pg_id, &my_id] {
        let resp = http(
            port,
            "DELETE",
            &format!("/api/v1/database-instances/{id}?forget=true"),
            &auth,
            None,
        );
        assert_eq!(resp.status, 204, "forget {id}: {}", resp.body);
    }
    let after = http(
        port,
        "GET",
        "/api/v1/database-instances?host_id=local",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&after)["items"].as_array().unwrap().len(), 0);
    // Global TCP test endpoint still works.
    let tcp = http(
        port,
        "POST",
        "/api/v1/database-instances/test-connection",
        &auth,
        Some(&json!({"host":"127.0.0.1","port":3306}).to_string()),
    );
    assert_eq!(tcp.status, 200, "tcp test: {}", tcp.body);

    // Audit contains actions and no plaintext credentials.
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=300",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(audits.status, 200);
    for secret in [
        generated_admin_pw.as_str(),
        user_pw,
        new_pw,
        "AdoptPass123!",
    ] {
        assert!(
            !audits.body.contains(secret),
            "audit log leaked secret {secret}"
        );
    }
    let aj = json(&audits);
    let actions: Vec<&str> = aj["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["action"].as_str())
        .collect();
    for expected in [
        "databases.install",
        "databases.adopt",
        "databases.action",
        "databases.test_connection",
        "databases.create_database",
        "databases.delete_database",
        "databases.create_user",
        "databases.change_password",
        "databases.grant",
        "databases.delete_user",
        "databases.reveal_credential",
        "databases.forget",
    ] {
        assert!(
            actions.contains(&expected),
            "missing audit action {expected}"
        );
    }
}
