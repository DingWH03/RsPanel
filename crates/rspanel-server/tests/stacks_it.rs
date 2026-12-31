use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_proto::RpcResponse;
use rspanel_storage::Store;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
fn sha(data: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(data)))
}

struct FakeState {
    calls: Vec<(String, Value)>,
}
fn start_agent(socket: PathBuf) -> (Arc<Mutex<FakeState>>, Arc<AtomicBool>) {
    let listener = UnixListener::bind(&socket).unwrap();
    let state = Arc::new(Mutex::new(FakeState { calls: Vec::new() }));
    let fail = Arc::new(AtomicBool::new(false));
    let st = state.clone();
    let fl = fail.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = handle_conn(&mut stream, &st, &fl);
        }
    });
    (state, fail)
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
    state: &Arc<Mutex<FakeState>>,
    fail: &Arc<AtomicBool>,
) -> std::io::Result<()> {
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
        "containers.stacks.apply" => {
            if fail.load(Ordering::SeqCst) {
                err(-32000, "operation_failed", "simulated apply failure")
            } else {
                ok(json!({
                    "stack_id": params["stack_id"],
                    "exists": true,
                    "state": "running",
                    "health_status": "healthy",
                    "drifted": false,
                    "compose_hash": "sha256:testcompose",
                    "services": ["web"],
                    "containers": [{
                        "name": "web", "service": "web", "state": "running",
                        "status": "Up", "health": null, "image": "nginx:1.25-alpine", "ports": []
                    }],
                    "work_dir": "/opt/rspanel/stacks/test",
                    "backup_path": null
                }))
            }
        }
        "containers.stacks.up" | "containers.stacks.restart" => ok(json!({
            "stack_id": params["stack_id"],
            "state": "running",
            "health_status": "healthy",
            "compose_hash": "sha256:testcompose",
            "containers": []
        })),
        "containers.stacks.down" => ok(json!({
            "stack_id": params["stack_id"],
            "state": "stopped"
        })),
        "containers.stacks.remove" => ok(json!({
            "stack_id": params["stack_id"],
            "removed": true,
            "volumes_removed": params["remove_volumes"].as_bool().unwrap_or(false)
        })),
        "containers.stacks.logs" => {
            let mut lines = vec!["web-1 | hello".to_string(), "web-1 | world".to_string()];
            if let Some(q) = params["q"].as_str() {
                lines.retain(|l| l.contains(q));
            }
            ok(json!({"stack_id": params["stack_id"], "lines": lines, "truncated": false}))
        }
        _ => err(-32601, "method_not_found", "unknown method"),
    };
    write_resp(stream, &response);
    Ok(())
}

fn manifest(version: &str, with_email: bool) -> String {
    let mut vars = String::from(
        "  - key: port\n    label: Port\n    type: port\n    default: 8080\n    required: true\n  - key: password\n    label: Password\n    type: secret\n    required: true\n    generate: true\n    min_length: 12\n  - key: database\n    label: Database\n    type: string\n    default: \"app\"\n    required: true\n    pattern: \"^[a-z][a-z0-9_]{1,40}$\"\n",
    );
    if with_email {
        vars.push_str(
            "  - key: admin_email\n    label: Admin Email\n    type: string\n    required: true\n    pattern: \"^[a-z0-9@.-]+$\"\n",
        );
    }
    format!(
        "schema_version: 1\nid: demo\nname: Demo App\nversion: {version}\nsummary: Demo template\ncategories: [tools]\nmin_rspanel_version: \"0.1.0\"\nvariables:\n{vars}compose:\n  template: compose.yaml.tmpl\n  primary_service: web\n"
    )
}

fn compose(with_email: bool) -> String {
    let extra = if with_email {
        "      ADMIN_EMAIL: \"{{ admin_email }}\"\n"
    } else {
        ""
    };
    format!(
        "services:\n  web:\n    image: nginx:1.25-alpine\n    restart: unless-stopped\n    ports:\n      - \"{{{{ port }}}}:80\"\n    environment:\n      APP_DB: \"{{{{ database }}}}\"\n      APP_PASSWORD: \"{{{{ password }}}}\"\n{extra}    volumes:\n      - \"site:/usr/share/nginx/html\"\nvolumes:\n  site: {{}}\n"
    )
}

fn write_store_repo(repo: &std::path::Path) {
    let mut versions = Vec::new();
    for (version, with_email) in [("1.0.0", false), ("1.1.0", true)] {
        let dir = repo.join("templates/demo").join(version);
        std::fs::create_dir_all(&dir).unwrap();
        let m = manifest(version, with_email);
        let c = compose(with_email);
        std::fs::write(dir.join("manifest.yaml"), &m).unwrap();
        std::fs::write(dir.join("compose.yaml.tmpl"), &c).unwrap();
        versions.push(json!({
            "version": version,
            "min_rspanel_version": "0.1.0",
            "manifest": format!("templates/demo/{version}/manifest.yaml"),
            "compose_template": format!("templates/demo/{version}/compose.yaml.tmpl"),
            "files": {
                "manifest.yaml": sha(m.as_bytes()),
                "compose.yaml.tmpl": sha(c.as_bytes())
            },
            "manifest_sha256": sha(m.as_bytes()),
            "compose_sha256": sha(c.as_bytes()),
            "deprecated": false
        }));
    }
    let index = json!({
        "schema_version": 1,
        "store_id": "teststore",
        "generated_at": "2026-12-30T00:00:00Z",
        "apps": [{
            "id": "demo",
            "name": "Demo App",
            "summary": "Demo template",
            "categories": ["tools"],
            "latest_version": "1.1.0",
            "versions": versions
        }]
    });
    std::fs::write(
        repo.join("index.json"),
        serde_json::to_string_pretty(&index).unwrap(),
    )
    .unwrap();
    std::fs::write(
        repo.join("rspanel-store.yaml"),
        "schema_version: 1\nstore_id: teststore\nname: Test Store\nindex: index.json\ncategories: [tools]\n",
    )
    .unwrap();
    for cmd in [
        vec!["init", "-q", "-b", "main"],
        vec!["add", "-A"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    ] {
        let out = Command::new("git")
            .args(&cmd)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?}: {}",
            cmd,
            String::from_utf8_lossy(&out.stderr)
        );
    }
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
    for _ in 0..120 {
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
        if (expect != "failed" && st == "failed") || (expect == "failed" && st == "succeeded") {
            panic!("unexpected job status: {}", job.body);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("job {job_id} did not reach {expect}");
}

#[test]
fn stacks_install_upgrade_rollback_actions_logs_and_uninstall_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-stacks-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let repo = dir.join("store-repo");
    write_store_repo(&repo);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("stacks.db").display());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user(
                "u-admin",
                "sadmin",
                "Stacks Admin",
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
    });
    drop(rt);

    let socket = dir.join("agent.sock");
    let (agent, fail_apply) = start_agent(socket.clone());
    let cache_dir = dir.join("cache");
    let config_path = dir.join("server.toml");
    std::fs::write(
        &config_path,
        format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
             [database]\nurl = \"{db_url}\"\n\
             [agent]\nsocket = \"{}\"\n\
             [secrets]\nmaster_key_file = \"{}\"\n\
             [logging]\ndir = \"{}\"\n\
             [app_store]\nofficial_url = \"https://github.com/DingWH03/rspanel-appstore.git\"\nofficial_ref = \"main\"\n\
             official_fingerprint = \"sha256:692a1a739107fd67e15a23de3a5d978fe64e00af27ddca58ee53288f418c2c8b\"\n\
             cache_dir = \"{}\"\n",
            socket.display(),
            dir.join("master.key").display(),
            dir.join("logs").display(),
            cache_dir.display()
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_rspanel-server"))
        .arg("--config")
        .arg(&config_path)
        .env("RSPANEL_APPSTORE_ALLOW_LOCAL", "1")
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
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())];

    // Add custom unsigned local source and sync.
    let created = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &auth,
        Some(&format!(
            "{{\"name\":\"local-stack-test\",\"url\":\"file://{}\",\"ref\":\"main\",\"trust_mode\":\"allow_unsigned\"}}",
            repo.display()
        )),
    );
    assert_eq!(created.status, 201, "create source: {}", created.body);
    let src_id = json(&created)["id"].as_str().unwrap().to_string();
    let sync = http(
        port,
        "POST",
        &format!("/api/v1/app-store/sources/{src_id}/sync"),
        &auth,
        None,
    );
    assert_eq!(sync.status, 202, "sync: {}", sync.body);
    let sync_job = wait_job(
        port,
        &cookie,
        json(&sync)["id"].as_str().unwrap(),
        "succeeded",
    );
    assert_eq!(sync_job["status"], "succeeded");

    // Invalid variable fails pre-validation and creates no stack.
    let bad = http(
        port,
        "POST",
        "/api/v1/app-store/install",
        &auth,
        Some(
            &json!({
                "host_id": "local",
                "source_id": src_id,
                "app_id": "demo",
                "version": "1.0.0",
                "name": "demo-invalid",
                "variables": {"port": 8080, "password": "UserPass!23456", "database": "BAD!"}
            })
            .to_string(),
        ),
    );
    assert_eq!(bad.status, 422, "bad variable: {}", bad.body);
    assert_eq!(json(&bad)["code"], "validation_failed");
    let list = http(
        port,
        "GET",
        "/api/v1/app-stacks",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&list)["items"].as_array().unwrap().len(), 0);

    // Install with generated secret.
    let install = http(
        port,
        "POST",
        "/api/v1/app-store/install",
        &auth,
        Some(
            &json!({
                "host_id": "local",
                "source_id": src_id,
                "app_id": "demo",
                "version": "1.0.0",
                "name": "demo-one",
                "variables": {"port": 18080, "database": "mydb"}
            })
            .to_string(),
        ),
    );
    assert_eq!(install.status, 202, "install: {}", install.body);
    let install_job_id = json(&install)["id"].as_str().unwrap().to_string();
    let install_job = wait_job(port, &cookie, &install_job_id, "succeeded");
    assert!(
        !install_job.to_string().contains("RSPANEL_SECRET_password"),
        "job must not expose secret env: {}",
        install_job
    );
    let stacks = http(
        port,
        "GET",
        "/api/v1/app-stacks",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(stacks.status, 200);
    let items = json(&stacks)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    let stack = &items[0];
    assert_eq!(stack["name"], "demo-one");
    assert_eq!(stack["status"], "running");
    assert_eq!(stack["source"], "template");
    assert_eq!(stack["app_template_version"], "1.0.0");
    assert!(stack["observed"].get("work_dir").is_none());
    assert_eq!(stack["variables"][1]["key"], "password");
    assert_eq!(stack["variables"][1]["secret"], true);
    assert!(stack["variables"][1]["value"].is_null());
    let stack_id = stack["id"].as_str().unwrap().to_string();

    // Inspect the agent apply call: secret only in env, not compose; generated length >= 12.
    {
        let st = agent.lock().unwrap();
        let (_, apply_params) = st
            .calls
            .iter()
            .find(|(m, _)| m == "containers.stacks.apply")
            .unwrap();
        let compose = apply_params["compose_yaml"].as_str().unwrap();
        assert!(compose.contains("${RSPANEL_SECRET_password}"));
        assert!(compose.contains("18080:80"));
        assert!(!compose.contains("RSPANEL_SECRET_password='"));
        let generated = apply_params["env"]["RSPANEL_SECRET_password"]
            .as_str()
            .unwrap();
        assert!(generated.len() >= 12);
        assert!(
            !apply_params["compose_yaml"]
                .as_str()
                .unwrap()
                .contains(generated)
        );
        assert_eq!(apply_params["template_meta"]["version"], "1.0.0");
    }

    // Duplicate stack name rejected.
    let dup = http(
        port,
        "POST",
        "/api/v1/app-store/install",
        &auth,
        Some(
            &json!({
                "host_id": "local",
                "source_id": src_id,
                "app_id": "demo",
                "version": "1.0.0",
                "name": "demo-one",
                "variables": {"password": "UserPass!23456"}
            })
            .to_string(),
        ),
    );
    assert_eq!(dup.status, 409, "duplicate name: {}", dup.body);

    // Logs query with filter via agent.
    let logs = http(
        port,
        "GET",
        &format!("/api/v1/app-stacks/{stack_id}/logs?q=hello"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(logs.status, 200, "logs: {}", logs.body);
    assert_eq!(json(&logs)["lines"], json!(["web-1 | hello"]));

    // Lifecycle actions.
    for action in ["down", "up", "restart", "reapply"] {
        let resp = http(
            port,
            "POST",
            &format!("/api/v1/app-stacks/{stack_id}/actions"),
            &auth,
            Some(&json!({"action": action}).to_string()),
        );
        assert_eq!(resp.status, 202, "action {action}: {}", resp.body);
        let job = wait_job(
            port,
            &cookie,
            json(&resp)["id"].as_str().unwrap(),
            "succeeded",
        );
        assert_eq!(job["status"], "succeeded", "action {action} job: {}", job);
    }
    let detail = http(
        port,
        "GET",
        &format!("/api/v1/app-stacks/{stack_id}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&detail)["status"], "running");
    {
        let st = agent.lock().unwrap();
        for method in [
            "containers.stacks.down",
            "containers.stacks.up",
            "containers.stacks.restart",
        ] {
            assert!(
                st.calls.iter().any(|(m, _)| m == method),
                "missing agent call {method}"
            );
        }
        let applies = st
            .calls
            .iter()
            .filter(|(m, _)| m == "containers.stacks.apply")
            .count();
        assert!(applies >= 2, "reapply should call stacks.apply again");
    }

    // Upgrade requiring a new variable: missing -> 422.
    let missing = http(
        port,
        "POST",
        &format!("/api/v1/app-store/install/{stack_id}/upgrade"),
        &auth,
        Some(&json!({}).to_string()),
    );
    assert_eq!(missing.status, 422, "upgrade missing var: {}", missing.body);
    // With variable but simulated failure: rollback to 1.0.0.
    fail_apply.store(true, Ordering::SeqCst);
    let up = http(
        port,
        "POST",
        &format!("/api/v1/app-store/install/{stack_id}/upgrade"),
        &auth,
        Some(&json!({"variables": {"admin_email": "admin@example.com"}}).to_string()),
    );
    assert_eq!(up.status, 202, "upgrade queue: {}", up.body);
    let failed = wait_job(port, &cookie, json(&up)["id"].as_str().unwrap(), "failed");
    assert_eq!(failed["status"], "failed");
    let detail = http(
        port,
        "GET",
        &format!("/api/v1/app-stacks/{stack_id}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&detail)["app_template_version"], "1.0.0");
    let old_secret_value = {
        let st = agent.lock().unwrap();
        st.calls
            .iter()
            .find(|(m, _)| m == "containers.stacks.apply")
            .and_then(|(_, p)| {
                p["env"]["RSPANEL_SECRET_password"]
                    .as_str()
                    .map(str::to_string)
            })
            .unwrap()
    };
    fail_apply.store(false, Ordering::SeqCst);
    let up2 = http(
        port,
        "POST",
        &format!("/api/v1/app-store/install/{stack_id}/upgrade"),
        &auth,
        Some(&json!({"variables": {"admin_email": "admin@example.com"}}).to_string()),
    );
    assert_eq!(up2.status, 202, "retry upgrade: {}", up2.body);
    wait_job(
        port,
        &cookie,
        json(&up2)["id"].as_str().unwrap(),
        "succeeded",
    );
    let detail = http(
        port,
        "GET",
        &format!("/api/v1/app-stacks/{stack_id}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&detail)["app_template_version"], "1.1.0");
    assert_eq!(json(&detail)["status"], "running");
    {
        let st = agent.lock().unwrap();
        let last_apply = st
            .calls
            .iter()
            .rfind(|(m, _)| m == "containers.stacks.apply")
            .unwrap();
        assert_eq!(
            last_apply.1["env"]["RSPANEL_SECRET_password"].as_str(),
            Some(old_secret_value.as_str())
        );
        assert_eq!(last_apply.1["template_meta"]["version"], "1.1.0");
        assert!(
            last_apply.1["compose_yaml"]
                .as_str()
                .unwrap()
                .contains("ADMIN_EMAIL: \"admin@example.com\"")
        );
    }

    // Custom stack create: invalid compose rejected, valid compose deploys.
    let bad_custom = http(
        port,
        "POST",
        "/api/v1/app-stacks",
        &auth,
        Some(&json!({
            "host_id": "local",
            "name": "custom-bad",
            "compose_yaml": "services:\n  web:\n    image: nginx:1.25-alpine\n    privileged: true\n"
        }).to_string()),
    );
    assert_eq!(bad_custom.status, 422, "bad custom: {}", bad_custom.body);
    let good_custom = http(
        port,
        "POST",
        "/api/v1/app-stacks",
        &auth,
        Some(&json!({
            "host_id": "local",
            "name": "custom-one",
            "compose_yaml": "services:\n  web:\n    image: nginx:1.25-alpine\n    ports:\n      - \"18081:80\"\n"
        }).to_string()),
    );
    assert_eq!(good_custom.status, 202, "custom: {}", good_custom.body);
    wait_job(
        port,
        &cookie,
        json(&good_custom)["id"].as_str().unwrap(),
        "succeeded",
    );
    let list = http(
        port,
        "GET",
        "/api/v1/app-stacks",
        &[("Cookie", cookie.clone())],
        None,
    );
    let items = json(&list)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);
    let custom = items
        .iter()
        .find(|s| s["name"] == "custom-one")
        .unwrap()
        .clone();
    let custom_id = custom["id"].as_str().unwrap().to_string();
    assert_eq!(custom["source"], "custom");
    assert_eq!(custom["status"], "running");

    // Uninstall template stack: remove_volumes requires confirm name.
    let bad_del = http(
        port,
        "DELETE",
        &format!("/api/v1/app-stacks/{stack_id}?remove_volumes=true&confirm=wrong"),
        &auth,
        None,
    );
    assert_eq!(bad_del.status, 400, "bad confirm: {}", bad_del.body);
    let del = http(
        port,
        "DELETE",
        &format!("/api/v1/app-stacks/{stack_id}?remove_volumes=false"),
        &auth,
        None,
    );
    assert_eq!(del.status, 204, "delete template: {}", del.body);
    let del_custom = http(
        port,
        "DELETE",
        &format!("/api/v1/app-stacks/{custom_id}"),
        &auth,
        None,
    );
    assert_eq!(del_custom.status, 204, "delete custom: {}", del_custom.body);
    let remaining = http(
        port,
        "GET",
        "/api/v1/app-stacks",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(json(&remaining)["items"].as_array().unwrap().len(), 0);

    // Audit trail actions present.
    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=100",
        &[("Cookie", cookie.clone())],
        None,
    );
    let audits_json = json(&audits);
    let actions: Vec<&str> = audits_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["action"].as_str())
        .collect();
    for a in [
        "apps.install",
        "apps.upgrade",
        "apps.uninstall",
        "stacks.apply",
        "stacks.remove",
    ] {
        assert!(actions.contains(&a), "missing audit {a}");
    }
    let _ = socket;
}
