use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, SaltString};
use hmac::{Hmac, Mac};
use rand::RngCore;
use rspanel_storage::Store;
use sha1::Sha1;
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

struct HttpResp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn header<'a>(r: &'a HttpResp, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn json(r: &HttpResp) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("bad json {e}: {}", r.body))
}

fn cookie_from(r: &HttpResp) -> String {
    header(r, "set-cookie")
        .expect("set-cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

fn csrf_from(r: &HttpResp) -> String {
    json(r)["csrf_token"].as_str().unwrap().to_string()
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&str>,
) -> HttpResp {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect server");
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
    stream.read_to_end(&mut raw).expect("read response");
    let pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header terminator");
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
    HttpResp {
        status,
        headers,
        body,
    }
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

type HmacSha1 = Hmac<Sha1>;

fn base32_decode(input: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for c in input.chars() {
        if c == '=' || c.is_whitespace() {
            continue;
        }
        let v = ALPHABET
            .iter()
            .position(|&b| b as char == c.to_ascii_uppercase())
            .unwrap() as u32;
        buffer = (buffer << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    out
}

fn totp_code(secret_b32: &str) -> String {
    let secret = base32_decode(secret_b32);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let counter = now / 30;
    let mut mac = <HmacSha1 as Mac>::new_from_slice(&secret).unwrap();
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let bin = ((digest[offset] as u32 & 0x7f) << 24)
        | ((digest[offset + 1] as u32) << 16)
        | ((digest[offset + 2] as u32) << 8)
        | (digest[offset + 3] as u32);
    format!("{:06}", bin % 1_000_000)
}

#[test]
fn auth_tokens_lockout_and_sessions_it() {
    let dir = std::env::temp_dir().join(format!("rspanel-auth-it-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let port = free_port();
    let db_url = format!("sqlite://{}", dir.join("it.db").display());
    let password = "InitPass!234";
    let hash = hash_password(password);

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::connect(&db_url, 2).await.unwrap();
        store.migrate().await.unwrap();
        store
            .create_user("it-admin", "itadmin", "IT Admin", None, &hash, "active")
            .await
            .unwrap();
        store
            .assign_role("it-admin", "role-super-admin")
            .await
            .unwrap();
        store
            .create_user("it-lock", "itlock", "IT Lock", None, &hash, "active")
            .await
            .unwrap();
        store.assign_role("it-lock", "role-viewer").await.unwrap();
    });
    drop(rt);

    let config_path = dir.join("server.toml");
    let socket_path = dir.join("missing-agent.sock");
    let log_dir = dir.join("logs");
    std::fs::write(
        &config_path,
        format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n\
             [database]\nurl = \"{db_url}\"\n\
             [agent]\nsocket = \"{}\"\n\
             [secrets]\nmaster_key_file = \"{}\"\n\
             [logging]\ndir = \"{}\"\n",
            socket_path.display(),
            dir.join("master.key").display(),
            log_dir.display()
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_rspanel-server"))
        .arg("--config")
        .arg(&config_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn rspanel-server");
    let _guard = ChildGuard(child);
    let mut ready = false;
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ready, "server did not start");

    let login = |user: &str, pass: &str| {
        http(
            port,
            "POST",
            "/api/v1/auth/login",
            &[],
            Some(&format!(
                "{{\"username\":\"{user}\",\"password\":\"{pass}\"}}"
            )),
        )
    };

    // login/session flow
    let r = login("itadmin", password);
    assert_eq!(r.status, 200, "login failed: {}", r.body);
    let cookie1 = cookie_from(&r);
    let csrf1 = csrf_from(&r);
    let sessions = http(
        port,
        "GET",
        "/api/v1/auth/sessions",
        &[("Cookie", cookie1.clone())],
        None,
    );
    assert_eq!(sessions.status, 200);
    assert_eq!(json(&sessions)["items"].as_array().unwrap().len(), 1);

    let r2 = login("itadmin", password);
    assert_eq!(r2.status, 200);
    let cookie2 = cookie_from(&r2);
    let sessions = http(
        port,
        "GET",
        "/api/v1/auth/sessions",
        &[("Cookie", cookie1.clone())],
        None,
    );
    let items = json(&sessions)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);
    let other_id = items.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let revoke = http(
        port,
        "DELETE",
        &format!("/api/v1/auth/sessions/{other_id}"),
        &[
            ("Cookie", cookie1.clone()),
            ("X-Rspanel-CSRF", csrf1.clone()),
        ],
        None,
    );
    assert_eq!(revoke.status, 204);
    let me2 = http(
        port,
        "GET",
        "/api/v1/auth/me",
        &[("Cookie", cookie2.clone())],
        None,
    );
    assert_eq!(me2.status, 401);

    // profile + password change
    let profile = http(
        port,
        "PATCH",
        "/api/v1/auth/profile",
        &[
            ("Cookie", cookie1.clone()),
            ("X-Rspanel-CSRF", csrf1.clone()),
        ],
        Some("{\"display_name\":\"IT Admin Updated\",\"email\":\"it@example.test\"}"),
    );
    assert_eq!(profile.status, 200);
    assert_eq!(json(&profile)["display_name"], "IT Admin Updated");

    let pw = http(
        port,
        "POST",
        "/api/v1/auth/password",
        &[
            ("Cookie", cookie1.clone()),
            ("X-Rspanel-CSRF", csrf1.clone()),
        ],
        Some("{\"current_password\":\"InitPass!234\",\"new_password\":\"ChangedPass!234\"}"),
    );
    assert_eq!(pw.status, 204);
    assert_eq!(login("itadmin", password).status, 401);
    let changed_login = login("itadmin", "ChangedPass!234");
    assert_eq!(changed_login.status, 200);
    let cookie3 = cookie_from(&changed_login);
    let csrf3 = csrf_from(&changed_login);
    let restore = http(
        port,
        "POST",
        "/api/v1/auth/password",
        &[("Cookie", cookie3.clone()), ("X-Rspanel-CSRF", csrf3)],
        Some("{\"current_password\":\"ChangedPass!234\",\"new_password\":\"InitPass!234\"}"),
    );
    assert_eq!(restore.status, 204);
    // cookie3 is current after restore; use a fresh login for subsequent calls
    let r = login("itadmin", password);
    assert_eq!(r.status, 200);
    let cookie = cookie_from(&r);
    let csrf = csrf_from(&r);

    // API token: default read-only, bearer auth, revoke
    let created = http(
        port,
        "POST",
        "/api/v1/tokens",
        &[("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())],
        Some("{\"name\":\"it-read\"}"),
    );
    assert_eq!(created.status, 201, "token create failed: {}", created.body);
    let body = json(&created);
    let token_id = body["token"]["id"].as_str().unwrap().to_string();
    let secret = body["secret"].as_str().unwrap().to_string();
    assert!(secret.starts_with("rsp_"));
    let bearer = format!("Bearer {secret}");
    let hosts = http(
        port,
        "GET",
        "/api/v1/hosts",
        &[("Authorization", bearer.clone())],
        None,
    );
    assert_eq!(hosts.status, 200);
    let mkdir = http(
        port,
        "POST",
        "/api/v1/files/mkdir",
        &[("Authorization", bearer.clone())],
        Some("{\"path\":\"/tmp/nope\",\"parents\":true}"),
    );
    assert_eq!(mkdir.status, 403, "default token must be read-only");
    let revoke_tok = http(
        port,
        "DELETE",
        &format!("/api/v1/tokens/{token_id}"),
        &[("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())],
        None,
    );
    assert_eq!(revoke_tok.status, 204);
    let hosts_after = http(
        port,
        "GET",
        "/api/v1/hosts",
        &[("Authorization", bearer)],
        None,
    );
    assert_eq!(hosts_after.status, 401);
    let bad_scope = http(
        port,
        "POST",
        "/api/v1/tokens",
        &[("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())],
        Some("{\"name\":\"bad\",\"scopes\":[\"bogus:read\"]}"),
    );
    assert_eq!(bad_scope.status, 400);

    // TOTP setup/enable/login/recovery/disable
    let setup = http(
        port,
        "POST",
        "/api/v1/auth/totp/setup",
        &[("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())],
        Some("{\"password\":\"InitPass!234\"}"),
    );
    assert_eq!(setup.status, 200, "totp setup failed: {}", setup.body);
    let secret = json(&setup)["secret"].as_str().unwrap().to_string();
    let code = totp_code(&secret);
    let enable = http(
        port,
        "POST",
        "/api/v1/auth/totp/enable",
        &[("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())],
        Some(&format!("{{\"code\":\"{code}\"}}")),
    );
    assert_eq!(enable.status, 200, "totp enable failed: {}", enable.body);
    let recovery: Vec<String> = json(&enable)["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(recovery.len(), 8);

    let no_totp = login("itadmin", password);
    assert_eq!(no_totp.status, 401);
    assert_eq!(json(&no_totp)["code"], "totp_required");

    let login_with_totp = |totp: &str| {
        http(
            port,
            "POST",
            "/api/v1/auth/login",
            &[],
            Some(&format!(
                "{{\"username\":\"itadmin\",\"password\":\"InitPass!234\",\"totp\":\"{totp}\"}}"
            )),
        )
    };
    let ok_totp = login_with_totp(&code);
    assert_eq!(ok_totp.status, 200, "totp login failed: {}", ok_totp.body);
    // same TOTP code must not replay
    let replay = login_with_totp(&code);
    assert_eq!(replay.status, 401);
    assert_eq!(json(&replay)["code"], "invalid_totp");

    // recovery code logs in once
    let rec_login = login_with_totp(&recovery[0]);
    assert_eq!(
        rec_login.status, 200,
        "recovery login failed: {}",
        rec_login.body
    );
    let rec_reuse = login_with_totp(&recovery[0]);
    assert_eq!(rec_reuse.status, 401);

    // disable with second recovery code
    let disable = http(
        port,
        "POST",
        "/api/v1/auth/totp/disable",
        &[("Cookie", cookie.clone()), ("X-Rspanel-CSRF", csrf.clone())],
        Some(&format!(
            "{{\"password\":\"InitPass!234\",\"code\":\"{}\"}}",
            recovery[1]
        )),
    );
    assert_eq!(disable.status, 204, "totp disable failed: {}", disable.body);
    assert_eq!(login("itadmin", password).status, 200);

    // account lockout after 5 failures
    for _ in 0..5 {
        let r = login("itlock", "WrongPass!123");
        assert_eq!(r.status, 401);
    }
    let locked = login("itlock", password);
    assert_eq!(locked.status, 429, "expected lockout: {}", locked.body);
    assert_eq!(json(&locked)["code"], "account_locked");

    // IP+username rate limit for nonexistent user
    for _ in 0..10 {
        let r = login("itghost", "WrongPass!123");
        assert_eq!(r.status, 401);
    }
    let limited = login("itghost", "WrongPass!123");
    assert_eq!(limited.status, 429);
    assert_eq!(json(&limited)["code"], "rate_limited");
}
