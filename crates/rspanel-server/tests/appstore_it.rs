use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use rand::RngCore;
use rspanel_storage::Store;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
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
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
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

#[test]
fn appstore_sources_sync_catalog_and_trust_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-appstore-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    // Build a minimal unsigned store git repository.
    let repo = dir.join("store-repo");
    let ver = repo.join("templates/demo/1.0.0");
    std::fs::create_dir_all(&ver).unwrap();
    let manifest = "schema_version: 1\nid: demo\nname: Demo App\nversion: 1.0.0\nsummary: Demo template\ncategories: [tools]\nmin_rspanel_version: \"0.1.0\"\nicon: icon.svg\nvariables:\n  - key: port\n    label: Port\n    type: port\n    default: 8080\ncompose:\n  template: compose.yaml.tmpl\n  primary_service: web\n";
    let icon = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><rect width=\"16\" height=\"16\"/></svg>";
    let compose =
        "services:\n  web:\n    image: nginx:1.25-alpine\n    ports:\n      - \"{{ port }}:80\"\n";
    std::fs::write(ver.join("manifest.yaml"), manifest).unwrap();
    std::fs::write(ver.join("compose.yaml.tmpl"), compose).unwrap();
    std::fs::write(ver.join("icon.svg"), icon).unwrap();
    let index = json!({
        "schema_version": 1, "store_id": "teststore", "generated_at": "2026-12-30T00:00:00Z",
        "apps": [{"id":"demo","name":"Demo App","summary":"Demo template","categories":["tools"],"latest_version":"1.0.0",
          "versions":[{"version":"1.0.0","min_rspanel_version":"0.1.0",
            "manifest":"templates/demo/1.0.0/manifest.yaml",
            "compose_template":"templates/demo/1.0.0/compose.yaml.tmpl",
            "icon":"templates/demo/1.0.0/icon.svg",
            "files":{"manifest.yaml": sha(manifest.as_bytes()), "compose.yaml.tmpl": sha(compose.as_bytes()), "icon.svg": sha(icon.as_bytes())},
            "manifest_sha256": sha(manifest.as_bytes()), "compose_sha256": sha(compose.as_bytes()), "deprecated": false}]}]
    });
    std::fs::write(
        repo.join("index.json"),
        serde_json::to_string_pretty(&index).unwrap(),
    )
    .unwrap();
    std::fs::write(repo.join("rspanel-store.yaml"), "schema_version: 1\nstore_id: teststore\nname: Test Store\nindex: index.json\ncategories: [tools]\n").unwrap();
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
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?}: {}",
            cmd,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db_url = format!("sqlite://{}", dir.join("appstore.db").display());
    let mut salt_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes).unwrap();
    let hash = Argon2::default()
        .hash_password(b"InitPass!234", &salt)
        .unwrap()
        .to_string();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user("a1", "aadmin", "Admin", None, &hash, "active")
            .await
            .unwrap();
        store.assign_role("a1", "role-super-admin").await.unwrap();
    });
    drop(rt);
    let cache_dir = dir.join("cache");
    let config_path = dir.join("server.toml");
    std::fs::write(&config_path, format!(
        "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
         [database]\nurl = \"{db_url}\"\n\
         [agent]\nsocket = \"{}\"\n\
         [secrets]\nmaster_key_file = \"{}\"\n\
         [logging]\ndir = \"{}\"\n\
         [app_store]\nofficial_url = \"https://github.com/DingWH03/rspanel-appstore.git\"\nofficial_ref = \"main\"\n\
         official_fingerprint = \"sha256:692a1a739107fd67e15a23de3a5d978fe64e00af27ddca58ee53288f418c2c8b\"\n\
         cache_dir = \"{}\"\n",
        dir.join("missing.sock").display(), dir.join("master.key").display(), dir.join("logs").display(), cache_dir.display()
    )).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_rspanel-server"))
        .arg("--config")
        .arg(&config_path)
        .env("RSPANEL_APPSTORE_ALLOW_LOCAL", "1")
        .env("RSPANEL_APPSTORE_AUTO_SYNC_TICK_SECS", "5")
        .env("RSPANEL_APPSTORE_SNAPSHOT_KEEP", "1")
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
    let auth = [("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf)];
    let official_patch = http(
        port,
        "PATCH",
        "/api/v1/app-store/sources/official",
        &auth,
        Some("{\"auto_sync\":false}"),
    );
    assert_eq!(
        official_patch.status, 200,
        "patch official: {}",
        official_patch.body
    );

    let sources = http(
        port,
        "GET",
        "/api/v1/app-store/sources",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(sources.status, 200);
    let sjson = json(&sources);
    let official = sjson["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "official")
        .unwrap()
        .clone();
    assert_eq!(
        official["pinned_fingerprint"],
        "sha256:692a1a739107fd67e15a23de3a5d978fe64e00af27ddca58ee53288f418c2c8b"
    );

    // Unsigned custom source as allow_unsigned.
    let created = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &auth,
        Some(&format!(
            "{{\"name\":\"local-test\",\"url\":\"file://{}\",\"ref\":\"main\",\"trust_mode\":\"allow_unsigned\"}}",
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
    let job_id = json(&sync)["id"].as_str().unwrap().to_string();
    let mut succeeded = false;
    for _ in 0..40 {
        let job = http(
            port,
            "GET",
            &format!("/api/v1/jobs/{job_id}"),
            &[("Cookie", cookie.clone())],
            None,
        );
        let st = json(&job)["status"].as_str().unwrap_or("").to_string();
        if st == "succeeded" {
            succeeded = true;
            break;
        }
        if st == "failed" {
            panic!("sync failed: {}", job.body);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(succeeded, "sync job did not finish");
    let catalog = http(
        port,
        "GET",
        &format!("/api/v1/app-store/catalog?source_id={src_id}"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(catalog.status, 200, "catalog: {}", catalog.body);
    let items = json(&catalog)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "demo");
    assert_eq!(items[0]["signature_status"], "unsigned");
    let detail = http(
        port,
        "GET",
        &format!("/api/v1/app-store/catalog/{src_id}/demo"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(detail.status, 200, "detail: {}", detail.body);
    assert_eq!(
        json(&detail)["versions"][0]["manifest"]["variables"][0]["key"],
        "port"
    );
    assert_eq!(items[0]["icon_path"], "templates/demo/1.0.0/icon.svg");
    let snapshot = items[0]["latest_snapshot_id"].as_str().unwrap().to_string();
    let icon_resp = http(
        port,
        "GET",
        &format!("/api/v1/app-store/snapshots/{snapshot}/apps/demo/1.0.0/icon"),
        &[("Cookie", cookie.clone())],
        None,
    );
    assert_eq!(icon_resp.status, 200, "icon: {}", icon_resp.body);
    assert!(icon_resp.body.contains("<svg"));
    assert!(
        icon_resp
            .headers
            .iter()
            .any(|(k, v)| k == "content-type" && v == "image/svg+xml")
    );
    assert!(
        icon_resp
            .headers
            .iter()
            .any(|(k, v)| k == "x-content-type-options" && v == "nosniff")
    );
    let icon_unauth = http(
        port,
        "GET",
        &format!("/api/v1/app-store/snapshots/{snapshot}/apps/demo/1.0.0/icon"),
        &[],
        None,
    );
    assert_eq!(icon_unauth.status, 401);

    // TOFU source without signature must fail sync and record error without losing old/source.
    let tofu = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &auth,
        Some(&format!(
            "{{\"name\":\"tofu-test\",\"url\":\"file://{}/.git\",\"ref\":\"main\",\"trust_mode\":\"tofu\"}}",
            repo.display()
        )),
    );
    assert_eq!(tofu.status, 201);
    let tofu_id = json(&tofu)["id"].as_str().unwrap().to_string();
    let tsync = http(
        port,
        "POST",
        &format!("/api/v1/app-store/sources/{tofu_id}/sync"),
        &auth,
        None,
    );
    let tjob = json(&tsync)["id"].as_str().unwrap().to_string();
    let mut failed = false;
    for _ in 0..40 {
        let job = http(
            port,
            "GET",
            &format!("/api/v1/jobs/{tjob}"),
            &[("Cookie", cookie.clone())],
            None,
        );
        if json(&job)["status"] == "failed" {
            failed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(failed, "unsigned TOFU sync should fail");
    let sources2 = http(
        port,
        "GET",
        "/api/v1/app-store/sources",
        &[("Cookie", cookie.clone())],
        None,
    );
    let tofu_src = json(&sources2)["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == tofu_id.as_str())
        .unwrap()
        .clone();
    assert!(
        tofu_src["last_error"]
            .as_str()
            .unwrap_or("")
            .contains("signed")
    );

    let del = http(
        port,
        "DELETE",
        &format!("/api/v1/app-store/sources/{src_id}"),
        &auth,
        None,
    );
    assert_eq!(del.status, 204);
    let catalog_after = http(
        port,
        "GET",
        "/api/v1/app-store/catalog",
        &[("Cookie", cookie.clone())],
        None,
    );
    assert!(json(&catalog_after)["items"].as_array().unwrap().is_empty());

    // Private source credentials: encrypted at rest, never returned or audited in clear.
    let auth_username = "git-user";
    let auth_password = "SuperSecretSource!234";
    let auth_src = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &auth,
        Some(
            &serde_json::json!({
                "name": "auth-test",
                "url": format!("file://{}", repo.display()),
                "ref": "main",
                "trust_mode": "allow_unsigned",
                "auth_username": auth_username,
                "auth_password": auth_password
            })
            .to_string(),
        ),
    );
    assert_eq!(auth_src.status, 201, "auth source: {}", auth_src.body);
    assert!(!auth_src.body.contains(auth_password));
    assert_eq!(json(&auth_src)["has_auth"], true);
    let auth_src_id = json(&auth_src)["id"].as_str().unwrap().to_string();
    let bad_auth = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &auth,
        Some(&format!(
            "{{\"name\":\"auth-bad\",\"url\":\"file://{}\",\"trust_mode\":\"allow_unsigned\",\"auth_username\":\"only-user\"}}",
            repo.display()
        )),
    );
    assert_eq!(bad_auth.status, 400, "bad auth: {}", bad_auth.body);
    let auth_update = http(
        port,
        "PATCH",
        &format!("/api/v1/app-store/sources/{auth_src_id}"),
        &auth,
        Some(
            &serde_json::json!({"auth_username":"git-user2","auth_password":"AnotherSecret!456"})
                .to_string(),
        ),
    );
    assert_eq!(auth_update.status, 200, "auth update: {}", auth_update.body);
    assert!(!auth_update.body.contains("AnotherSecret!456"));
    let auth_clear = http(
        port,
        "PATCH",
        &format!("/api/v1/app-store/sources/{auth_src_id}"),
        &auth,
        Some("{\"clear_auth\":true}"),
    );
    assert_eq!(auth_clear.status, 200, "auth clear: {}", auth_clear.body);
    assert_eq!(json(&auth_clear)["has_auth"], false);
    let auth_del = http(
        port,
        "DELETE",
        &format!("/api/v1/app-store/sources/{auth_src_id}"),
        &auth,
        None,
    );
    assert_eq!(auth_del.status, 204);

    // Auto-sync scheduler plus superseded snapshot retention (keep=1).
    let auto_src = http(
        port,
        "POST",
        "/api/v1/app-store/sources",
        &auth,
        Some(&format!(
            "{{\"name\":\"auto-test\",\"url\":\"file://{}\",\"ref\":\"main\",\"trust_mode\":\"allow_unsigned\",\"auto_sync\":true,\"sync_interval_hours\":1}}",
            repo.display()
        )),
    );
    assert_eq!(auto_src.status, 201, "auto source: {}", auto_src.body);
    let auto_id = json(&auto_src)["id"].as_str().unwrap().to_string();
    let mut auto_synced = false;
    for _ in 0..30 {
        let list = http(
            port,
            "GET",
            "/api/v1/app-store/sources",
            &[("Cookie", cookie.clone())],
            None,
        );
        let item = json(&list)["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == auto_id.as_str())
            .cloned()
            .unwrap();
        if item["last_sync_at"].is_number() && item["last_error"].is_null() {
            auto_synced = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(auto_synced, "auto-sync scheduler did not sync source");
    for _ in 0..2 {
        let sync = http(
            port,
            "POST",
            &format!("/api/v1/app-store/sources/{auto_id}/sync"),
            &auth,
            None,
        );
        assert_eq!(sync.status, 202);
        let jid = json(&sync)["id"].as_str().unwrap().to_string();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let job = http(
                port,
                "GET",
                &format!("/api/v1/jobs/{jid}"),
                &[("Cookie", cookie.clone())],
                None,
            );
            let st = json(&job)["status"].as_str().unwrap_or("").to_string();
            if st == "succeeded" {
                break;
            }
            assert_ne!(st, "failed", "manual sync failed: {}", job.body);
            assert!(Instant::now() < deadline, "sync timeout");
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    let db_rt = tokio::runtime::Runtime::new().unwrap();
    let mut cleaned = false;
    let mut remaining_ids = Vec::new();
    for _ in 0..50 {
        let snaps = db_rt.block_on(async {
            let store = Store::connect(&db_url, 1).await.unwrap();
            store.list_app_snapshots(&auto_id).await.unwrap()
        });
        let active = snaps.iter().filter(|s| s.status == "active").count();
        let superseded = snaps.iter().filter(|s| s.status == "superseded").count();
        if active == 1 && superseded <= 1 {
            cleaned = true;
            remaining_ids = snaps.iter().map(|s| s.id.clone()).collect();
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(
        cleaned,
        "snapshot cleanup did not retain active + 1 superseded"
    );
    let snapshots_root = cache_dir.join("snapshots");
    for id in remaining_ids {
        assert!(
            snapshots_root.join(id).is_dir(),
            "retained snapshot directory missing"
        );
    }
    let auto_del = http(
        port,
        "DELETE",
        &format!("/api/v1/app-store/sources/{auto_id}"),
        &auth,
        None,
    );
    assert_eq!(auto_del.status, 204);

    let audits = http(
        port,
        "GET",
        "/api/v1/audit-logs?limit=100",
        &[("Cookie", cookie)],
        None,
    );
    let aj = json(&audits);
    assert!(!audits.body.contains(auth_password));
    assert!(!audits.body.contains("AnotherSecret!456"));
    let actions: Vec<&str> = aj["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["action"].as_str())
        .collect();
    for a in [
        "app_sources.create",
        "app_sources.sync",
        "app_sources.delete",
    ] {
        assert!(actions.contains(&a), "missing audit {a}");
    }
}
