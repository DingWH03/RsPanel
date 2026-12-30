//! Minimal ACME v2 HTTP-01 client.
//!
//! Uses the system `openssl` binary for EC key generation/signing and `curl`
//! for HTTPS requests (redirects disabled, HTTPS-only except explicit local
//! test loopback). Challenge files are written under the managed ACME web
//! root, validated via HTTP-01, then always cleaned up.
use super::{
    CertificateInfo, Result, SitesError, certificate_covers_domains, parse_certificate,
    safe_managed_path, upload_certificate, valid_certificate_id, valid_domain,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct AcmeIssueConfig {
    pub cert_id: String,
    pub domains: Vec<String>,
    pub email: String,
    pub directory_url: String,
    pub cert_dir: String,
    pub acme_root: String,
    pub account_key_path: String,
    pub allow_local: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcmeIssueResult {
    pub domains: Vec<String>,
    pub issuer: Option<String>,
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
    pub fingerprint: String,
    pub has_private_key: bool,
    pub account_url: String,
    pub directory_url: String,
}

fn acme_err(msg: impl Into<String>) -> SitesError {
    SitesError::Acme(msg.into())
}

fn b64url(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

fn b64url_decode(s: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .map_err(|_| acme_err("invalid base64url value"))
}

fn validate_domains(domains: &[String]) -> Result<Vec<String>> {
    if domains.is_empty() || domains.len() > 100 {
        return Err(acme_err("domains must contain 1..100 entries"));
    }
    let mut out = Vec::with_capacity(domains.len());
    for d in domains {
        let d = d.trim().to_ascii_lowercase();
        if d.starts_with("*.") || !valid_domain(&d) {
            return Err(acme_err(format!(
                "invalid ACME HTTP-01 domain (wildcards are not supported): {d}"
            )));
        }
        if !out.contains(&d) {
            out.push(d);
        }
    }
    Ok(out)
}

fn validate_email(email: &str) -> Result<String> {
    let email = email.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return Err(acme_err("valid contact email is required"));
    };
    if local.is_empty()
        || local.len() > 64
        || domain.len() > 253
        || !valid_domain(domain)
        || email.len() > 254
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(acme_err("valid contact email is required"));
    }
    Ok(email.to_string())
}

fn validate_url(url: &str, allow_local: bool) -> Result<()> {
    let u = url.trim();
    if u.is_empty() || u.len() > 1024 || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(acme_err("invalid ACME URL"));
    }
    if u.starts_with("https://") {
        return Ok(());
    }
    if allow_local
        && (u.starts_with("http://127.0.0.1:")
            || u.starts_with("http://localhost:")
            || u.starts_with("http://[::1]:"))
    {
        return Ok(());
    }
    Err(acme_err("ACME URL must use https://"))
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir)?;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        Ok(Self(dir))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ChallengeFiles(Vec<PathBuf>);
impl ChallengeFiles {
    fn push(&mut self, p: PathBuf) {
        self.0.push(p);
    }
}
impl Drop for ChallengeFiles {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

fn run_openssl_bytes(args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut cmd = Command::new("openssl");
    cmd.args(args);
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SitesError::DependencyMissing(
                "openssl binary is required for certificate operations".into(),
            )
        } else {
            SitesError::Io(e)
        }
    })?;
    if let Some(data) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(data).map_err(SitesError::Io)?;
    }
    let out = child.wait_with_output().map_err(SitesError::Io)?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(acme_err(if msg.is_empty() {
            "openssl command failed".into()
        } else {
            msg
        }))
    }
}

fn run_openssl(args: &[&str]) -> Result<String> {
    let bytes = run_openssl_bytes(args, None)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    fn json(&self) -> Result<Value> {
        serde_json::from_slice(&self.body)
            .map_err(|e| acme_err(format!("invalid ACME JSON response: {e}")))
    }
    fn problem(&self) -> String {
        let detail = serde_json::from_slice::<Value>(&self.body)
            .ok()
            .and_then(|v| {
                v.get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| v.get("type").and_then(Value::as_str).map(str::to_string))
            })
            .unwrap_or_else(|| self.body_text());
        let detail = detail.trim().chars().take(500).collect::<String>();
        format!("ACME HTTP {}: {}", self.status, detail)
    }
}

fn http_request(
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    body: Option<&[u8]>,
    allow_local: bool,
) -> Result<HttpResponse> {
    validate_url(url, allow_local)?;
    let mut cmd = Command::new("curl");
    cmd.arg("--silent")
        .arg("--show-error")
        .arg("--max-time")
        .arg("60")
        .arg("--no-location")
        .arg("--proto")
        .arg(if allow_local { "=https,http" } else { "=https" })
        .arg("-H")
        .arg("Expect:");
    if method == "HEAD" {
        cmd.arg("--head");
    } else {
        cmd.arg("--request").arg(method);
    }
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    if body.is_some() {
        cmd.arg("--data-binary").arg("@-");
        cmd.arg("-H").arg("Content-Type: application/jose+json");
    }
    cmd.arg("--include").arg("--").arg(url);
    if body.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SitesError::DependencyMissing("curl binary is required for ACME".into())
        } else {
            SitesError::Io(e)
        }
    })?;
    if let Some(data) = body
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(data).map_err(SitesError::Io)?;
    }
    let out = child.wait_with_output().map_err(SitesError::Io)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(acme_err(format!(
            "ACME request failed (curl): {}",
            if stderr.is_empty() {
                "network error".into()
            } else {
                stderr.chars().take(300).collect::<String>()
            }
        )));
    }
    let mut data = &out.stdout[..];
    loop {
        let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Err(acme_err("invalid HTTP response from ACME server"));
        };
        let head = String::from_utf8_lossy(&data[..pos]).to_string();
        let rest = &data[pos + 4..];
        let mut lines = head.lines();
        let Some(status_line) = lines.next() else {
            return Err(acme_err("missing HTTP status from ACME server"));
        };
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| acme_err("invalid HTTP status from ACME server"))?;
        let mut parsed_headers = Vec::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                parsed_headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        if (100..200).contains(&status) {
            data = rest;
            continue;
        }
        return Ok(HttpResponse {
            status,
            headers: parsed_headers,
            body: rest.to_vec(),
        });
    }
}

struct Directory {
    new_nonce: String,
    new_account: String,
    new_order: String,
}

struct AcmeClient {
    cfg: AcmeIssueConfig,
    domains: Vec<String>,
    tmp: TempDir,
    directory_url: String,
    directory: Directory,
    nonce: Option<String>,
    account_url: String,
    jwk: Value,
    thumbprint: String,
}

impl AcmeClient {
    fn new(cfg: AcmeIssueConfig) -> Result<Self> {
        if !valid_certificate_id(&cfg.cert_id) {
            return Err(acme_err("invalid certificate id"));
        }
        if !safe_managed_path(&cfg.cert_dir) || !safe_managed_path(&cfg.acme_root) {
            return Err(acme_err("invalid certificate/ACME managed path"));
        }
        if !Path::new(&cfg.account_key_path).is_absolute() {
            return Err(acme_err("account key path must be absolute"));
        }
        let domains = validate_domains(&cfg.domains)?;
        let email = validate_email(&cfg.email)?;
        validate_url(&cfg.directory_url, cfg.allow_local)?;
        let tmp = TempDir::new("rspanel-acme")?;
        ensure_account_key(&cfg.account_key_path, &tmp)?;
        let key_pem = fs::read_to_string(&cfg.account_key_path)?;
        let der = run_openssl_bytes(
            &[
                "pkey",
                "-in",
                &cfg.account_key_path,
                "-pubout",
                "-outform",
                "DER",
            ],
            None,
        )?;
        if der.len() < 65 || der[der.len() - 65] != 0x04 {
            return Err(acme_err("failed to extract EC public key coordinates"));
        }
        let tail = &der[der.len() - 65..];
        let x = b64url(&tail[1..33]);
        let y = b64url(&tail[33..65]);
        let jwk = json!({"crv":"P-256","kty":"EC","x":x,"y":y});
        let jwk_bytes = serde_json::to_vec(&jwk).map_err(|e| acme_err(e.to_string()))?;
        let thumbprint = b64url(&Sha256::digest(&jwk_bytes));
        let _ = key_pem;
        let mut cfg = cfg;
        cfg.email = email;
        let mut client = Self {
            cfg,
            domains,
            tmp,
            directory_url: String::new(),
            directory: Directory {
                new_nonce: String::new(),
                new_account: String::new(),
                new_order: String::new(),
            },
            nonce: None,
            account_url: String::new(),
            jwk,
            thumbprint,
        };
        client.directory_url = client.cfg.directory_url.trim().to_string();
        let resp = http_request(
            "GET",
            &client.directory_url,
            &[],
            None,
            client.cfg.allow_local,
        )?;
        if resp.status != 200 {
            return Err(acme_err(resp.problem()));
        }
        let dir = resp.json()?;
        let get = |k: &str| -> Result<String> {
            let v = dir
                .get(k)
                .and_then(Value::as_str)
                .ok_or_else(|| acme_err(format!("ACME directory missing {k}")))?;
            validate_url(v, client.cfg.allow_local)?;
            Ok(v.to_string())
        };
        client.directory = Directory {
            new_nonce: get("newNonce")?,
            new_account: get("newAccount")?,
            new_order: get("newOrder")?,
        };
        Ok(client)
    }

    fn fetch_nonce(&mut self) -> Result<String> {
        let resp = http_request(
            "HEAD",
            &self.directory.new_nonce,
            &[],
            None,
            self.cfg.allow_local,
        )?;
        if !(200..300).contains(&resp.status) {
            return Err(acme_err(resp.problem()));
        }
        resp.header("replay-nonce")
            .map(str::to_string)
            .ok_or_else(|| acme_err("ACME server did not return a replay nonce"))
    }

    fn take_nonce(&mut self) -> Result<String> {
        match self.nonce.take() {
            Some(n) if !n.is_empty() => Ok(n),
            _ => self.fetch_nonce(),
        }
    }

    fn der_to_raw_ecdsa(der: &[u8]) -> Result<[u8; 64]> {
        fn read_len(data: &[u8], pos: &mut usize) -> Result<usize> {
            let b = *data
                .get(*pos)
                .ok_or_else(|| acme_err("truncated DER signature"))?;
            *pos += 1;
            if b & 0x80 == 0 {
                return Ok(b as usize);
            }
            let n = (b & 0x7f) as usize;
            if n == 0 || n > 2 {
                return Err(acme_err("invalid DER length"));
            }
            let mut len = 0usize;
            for _ in 0..n {
                let v = *data
                    .get(*pos)
                    .ok_or_else(|| acme_err("truncated DER length"))?;
                *pos += 1;
                len = (len << 8) | v as usize;
            }
            Ok(len)
        }
        fn read_int<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8]> {
            if data.get(*pos) != Some(&0x02) {
                return Err(acme_err("invalid DER integer"));
            }
            *pos += 1;
            let len = read_len(data, pos)?;
            let start = *pos;
            let end = start
                .checked_add(len)
                .filter(|end| *end <= data.len())
                .ok_or_else(|| acme_err("truncated DER integer"))?;
            *pos = end;
            let mut v = &data[start..end];
            while v.len() > 1 && v[0] == 0 {
                v = &v[1..];
            }
            Ok(v)
        }
        let mut pos = 0usize;
        if der.first() != Some(&0x30) {
            return Err(acme_err("invalid ECDSA signature"));
        }
        pos += 1;
        let _len = read_len(der, &mut pos)?;
        let r = read_int(der, &mut pos)?;
        let s = read_int(der, &mut pos)?;
        if r.len() > 32 || s.len() > 32 {
            return Err(acme_err("unexpected ECDSA signature size"));
        }
        let mut out = [0u8; 64];
        out[32 - r.len()..32].copy_from_slice(r);
        out[64 - s.len()..64].copy_from_slice(s);
        Ok(out)
    }

    fn sign_jws(&mut self, url: &str, payload: Option<&Value>, use_jwk: bool) -> Result<Vec<u8>> {
        let nonce = self.take_nonce()?;
        let protected = if use_jwk {
            json!({
                "alg": "ES256",
                "nonce": nonce,
                "url": url,
                "jwk": self.jwk
            })
        } else {
            json!({
                "alg": "ES256",
                "nonce": nonce,
                "url": url,
                "kid": self.account_url
            })
        };
        let protected_b64 =
            b64url(&serde_json::to_vec(&protected).map_err(|e| acme_err(e.to_string()))?);
        let payload_b64 = match payload {
            None => String::new(),
            Some(v) => b64url(&serde_json::to_vec(v).map_err(|e| acme_err(e.to_string()))?),
        };
        let signing_input = format!("{protected_b64}.{payload_b64}");
        let der = run_openssl_bytes(
            &["dgst", "-sha256", "-sign", &self.cfg.account_key_path],
            Some(signing_input.as_bytes()),
        )?;
        let raw = Self::der_to_raw_ecdsa(&der)?;
        let jws = json!({
            "protected": protected_b64,
            "payload": payload_b64,
            "signature": b64url(&raw)
        });
        serde_json::to_vec(&jws).map_err(|e| acme_err(e.to_string()))
    }

    fn post(&mut self, url: &str, payload: Option<&Value>, use_jwk: bool) -> Result<HttpResponse> {
        validate_url(url, self.cfg.allow_local)?;
        let body = self.sign_jws(url, payload, use_jwk)?;
        let resp = http_request(
            "POST",
            url,
            &[("Content-Type", "application/jose+json".into())],
            Some(&body),
            self.cfg.allow_local,
        )?;
        if let Some(n) = resp.header("replay-nonce") {
            self.nonce = Some(n.to_string());
        }
        Ok(resp)
    }

    fn ensure_account(&mut self) -> Result<()> {
        let payload = json!({
            "termsOfServiceAgreed": true,
            "contact": [format!("mailto:{}", self.cfg.email)]
        });
        let resp = self.post(&self.directory.new_account.clone(), Some(&payload), true)?;
        if resp.status != 200 && resp.status != 201 {
            return Err(acme_err(resp.problem()));
        }
        let loc = resp
            .header("location")
            .ok_or_else(|| acme_err("ACME account response missing Location"))?;
        validate_url(loc, self.cfg.allow_local)?;
        self.account_url = loc.to_string();
        Ok(())
    }

    fn write_challenge(
        &self,
        challenge_dir: &Path,
        files: &mut ChallengeFiles,
        token: &str,
        key_auth: &str,
    ) -> Result<()> {
        if token.is_empty()
            || token.len() > 256
            || !token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(acme_err("invalid ACME HTTP-01 token"));
        }
        fs::create_dir_all(challenge_dir)?;
        for dir in [
            Path::new(&self.cfg.acme_root),
            &Path::new(&self.cfg.acme_root).join(".well-known"),
            challenge_dir,
        ] {
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
        }
        let path = challenge_dir.join(token);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(acme_err("challenge path must not be a symlink"));
        }
        fs::write(&path, key_auth.as_bytes())?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
        files.push(path);
        Ok(())
    }

    fn run(&mut self) -> Result<AcmeIssueResult> {
        self.ensure_account()?;
        let identifiers: Vec<Value> = self
            .domains
            .iter()
            .map(|d| json!({"type":"dns","value":d}))
            .collect();
        let resp = self.post(
            &self.directory.new_order.clone(),
            Some(&json!({"identifiers": identifiers})),
            false,
        )?;
        if resp.status != 201 && resp.status != 200 {
            return Err(acme_err(resp.problem()));
        }
        let order_url = resp
            .header("location")
            .ok_or_else(|| acme_err("ACME newOrder response missing Location"))?
            .to_string();
        validate_url(&order_url, self.cfg.allow_local)?;
        let order = resp.json()?;
        let authz_urls: Vec<String> = order
            .get("authorizations")
            .and_then(Value::as_array)
            .ok_or_else(|| acme_err("ACME order missing authorizations"))?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if authz_urls.is_empty() {
            return Err(acme_err("ACME order has no authorizations"));
        }
        let finalize_url = order
            .get("finalize")
            .and_then(Value::as_str)
            .ok_or_else(|| acme_err("ACME order missing finalize URL"))?
            .to_string();
        let mut challenge_files = ChallengeFiles(Vec::new());
        let challenge_dir = Path::new(&self.cfg.acme_root)
            .join(".well-known")
            .join("acme-challenge");
        for authz_url in &authz_urls {
            let authz_resp = self.post(authz_url, None, false)?;
            if authz_resp.status != 200 {
                return Err(acme_err(authz_resp.problem()));
            }
            let authz = authz_resp.json()?;
            if authz.get("status").and_then(Value::as_str) == Some("valid") {
                continue;
            }
            let challenge = authz
                .get("challenges")
                .and_then(Value::as_array)
                .and_then(|a| {
                    a.iter()
                        .find(|c| c.get("type").and_then(Value::as_str) == Some("http-01"))
                })
                .ok_or_else(|| acme_err("ACME authorization has no http-01 challenge"))?;
            let token = challenge
                .get("token")
                .and_then(Value::as_str)
                .ok_or_else(|| acme_err("ACME http-01 challenge missing token"))?;
            let challenge_url = challenge
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| acme_err("ACME http-01 challenge missing URL"))?;
            validate_url(challenge_url, self.cfg.allow_local)?;
            let key_auth = format!("{token}.{}", self.thumbprint);
            self.write_challenge(&challenge_dir, &mut challenge_files, token, &key_auth)?;
            let trigger = self.post(challenge_url, Some(&json!({})), false)?;
            if trigger.status != 200 {
                return Err(acme_err(trigger.problem()));
            }
            let mut ready = false;
            let mut last_error: Option<String> = None;
            for attempt in 0..30 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_secs(1));
                }
                let poll = self.post(authz_url, None, false)?;
                if poll.status != 200 {
                    return Err(acme_err(poll.problem()));
                }
                let authz = poll.json()?;
                match authz.get("status").and_then(Value::as_str).unwrap_or("") {
                    "valid" => {
                        ready = true;
                        break;
                    }
                    "invalid" | "deactivated" | "revoked" | "expired" => {
                        last_error =
                            authz
                                .get("challenges")
                                .and_then(Value::as_array)
                                .and_then(|a| {
                                    a.iter().find_map(|c| {
                                        c.get("error")
                                            .and_then(|e| e.get("detail"))
                                            .and_then(Value::as_str)
                                            .map(str::to_string)
                                    })
                                });
                        break;
                    }
                    _ => {}
                }
            }
            if !ready {
                return Err(acme_err(format!(
                    "ACME HTTP-01 challenge did not validate{}",
                    last_error
                        .map(|e| format!(": {}", e.chars().take(300).collect::<String>()))
                        .unwrap_or_default()
                )));
            }
        }
        drop(challenge_files);

        // Generate leaf key + CSR with SANs.
        let key_path = self.tmp.path().join("domain-key.pem");
        let csr_path = self.tmp.path().join("domain.csr");
        let key_path_s = key_path.to_string_lossy().to_string();
        let csr_path_s = csr_path.to_string_lossy().to_string();
        run_openssl(&[
            "ecparam",
            "-name",
            "prime256v1",
            "-genkey",
            "-noout",
            "-out",
            &key_path_s,
        ])?;
        let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
        let san = self
            .domains
            .iter()
            .map(|d| format!("DNS:{d}"))
            .collect::<Vec<_>>()
            .join(",");
        let cn = format!("/CN={}", self.domains[0]);
        run_openssl(&[
            "req",
            "-new",
            "-key",
            &key_path_s,
            "-subj",
            &cn,
            "-addext",
            &format!("subjectAltName={san}"),
            "-outform",
            "DER",
            "-out",
            &csr_path_s,
        ])?;
        let csr_der = fs::read(&csr_path)?;
        let fin = self.post(
            &finalize_url,
            Some(&json!({"csr": b64url(&csr_der)})),
            false,
        )?;
        if fin.status != 200 {
            return Err(acme_err(fin.problem()));
        }
        let mut order = fin.json()?;
        let mut cert_url: Option<String> = order
            .get("certificate")
            .and_then(Value::as_str)
            .map(str::to_string);
        for attempt in 0..30 {
            if cert_url.is_some() {
                break;
            }
            let status = order
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if status == "invalid" {
                return Err(acme_err("ACME order became invalid during finalize"));
            }
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(1));
            }
            let poll = self.post(&order_url, None, false)?;
            if poll.status != 200 {
                return Err(acme_err(poll.problem()));
            }
            order = poll.json()?;
            cert_url = order
                .get("certificate")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        let cert_url =
            cert_url.ok_or_else(|| acme_err("ACME order did not return certificate URL"))?;
        validate_url(&cert_url, self.cfg.allow_local)?;
        let cert_resp = self.post(&cert_url, None, false)?;
        if cert_resp.status != 200 {
            return Err(acme_err(cert_resp.problem()));
        }
        let cert_pem = cert_resp.body_text();
        if !cert_pem.contains("-----BEGIN CERTIFICATE-----") {
            return Err(acme_err("ACME certificate response did not contain PEM"));
        }
        let key_pem = fs::read_to_string(&key_path)?;
        let info = parse_certificate(&cert_pem, &key_pem)?;
        if !certificate_covers_domains(&info.domains, &self.domains) {
            return Err(acme_err(
                "issued certificate does not cover requested domains",
            ));
        }
        upload_certificate(&self.cfg.cert_dir, &self.cfg.cert_id, &cert_pem, &key_pem)?;
        Ok(AcmeIssueResult {
            domains: info.domains,
            issuer: info.issuer,
            not_before: info.not_before,
            not_after: info.not_after,
            fingerprint: info.fingerprint,
            has_private_key: info.has_private_key,
            account_url: self.account_url.clone(),
            directory_url: self.directory_url.clone(),
        })
    }
}

fn ensure_account_key(path: &str, tmp: &TempDir) -> Result<()> {
    let p = Path::new(path);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    if p.exists() {
        let meta = fs::symlink_metadata(p)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(acme_err("ACME account key must be a regular file"));
        }
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
        return Ok(());
    }
    let tmp_key = tmp.path().join("account.key");
    let tmp_key_s = tmp_key.to_string_lossy().to_string();
    run_openssl(&[
        "ecparam",
        "-name",
        "prime256v1",
        "-genkey",
        "-noout",
        "-out",
        &tmp_key_s,
    ])?;
    let pem = fs::read(&tmp_key)?;
    let tmp_target = p.with_file_name(format!(".account.key.tmp-{}", uuid::Uuid::now_v7()));
    fs::write(&tmp_target, pem)?;
    let _ = fs::set_permissions(&tmp_target, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp_target, p)?;
    Ok(())
}

pub fn issue(cfg: AcmeIssueConfig) -> Result<AcmeIssueResult> {
    let mut client = AcmeClient::new(cfg)?;
    client.run()
}

/// Return the thumbprint/Mini helper used by tests: validates an account key
/// and computes its JWK thumbprint without contacting any network.
pub fn account_key_thumbprint(account_key_path: &str) -> Result<String> {
    let tmp = TempDir::new("rspanel-acme-key")?;
    ensure_account_key(account_key_path, &tmp)?;
    let der = run_openssl_bytes(
        &[
            "pkey",
            "-in",
            account_key_path,
            "-pubout",
            "-outform",
            "DER",
        ],
        None,
    )?;
    if der.len() < 65 || der[der.len() - 65] != 0x04 {
        return Err(acme_err("invalid EC account key"));
    }
    let tail = &der[der.len() - 65..];
    let jwk = json!({
        "crv": "P-256",
        "kty": "EC",
        "x": b64url(&tail[1..33]),
        "y": b64url(&tail[33..65])
    });
    let bytes = serde_json::to_vec(&jwk).map_err(|e| acme_err(e.to_string()))?;
    Ok(b64url(&Sha256::digest(&bytes)))
}

/// Parse a base64url payload from a JWS (used by tests/tools).
pub fn decode_jws_payload(body: &[u8]) -> Result<Value> {
    let jws: Value = serde_json::from_slice(body).map_err(|e| acme_err(e.to_string()))?;
    let payload = jws
        .get("payload")
        .and_then(Value::as_str)
        .ok_or_else(|| acme_err("JWS payload missing"))?;
    if payload.is_empty() {
        return Ok(Value::Null);
    }
    let raw = b64url_decode(payload)?;
    serde_json::from_slice(&raw).map_err(|e| acme_err(e.to_string()))
}

#[allow(dead_code)]
fn _certificate_info_placeholder(_: CertificateInfo) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    struct MockState {
        base: String,
        fail_validation: bool,
        validated: bool,
        cert_pem: Option<String>,
        ca_key: PathBuf,
        ca_cert: PathBuf,
        work: PathBuf,
        acme_root: PathBuf,
        domains: Vec<String>,
    }

    fn http_reply(stream: &mut TcpStream, status: &str, headers: &[(&str, String)], body: &[u8]) {
        let mut resp = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nReplay-Nonce: mock-nonce\r\n",
            body.len()
        );
        for (k, v) in headers {
            resp.push_str(&format!("{k}: {v}\r\n"));
        }
        resp.push_str("\r\n");
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.write_all(body);
    }

    fn read_http(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let head_end = loop {
            match stream.read(&mut tmp) {
                Ok(0) | Err(_) => return None,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos;
                    }
                }
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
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
        while buf.len() < head_end + 4 + len {
            match stream.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
            }
        }
        let body = buf[head_end + 4..buf.len().min(head_end + 4 + len)].to_vec();
        Some((method, path, body))
    }

    fn start_mock(mut state: MockState) -> (String, Arc<Mutex<MockState>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        state.base = base.clone();
        let shared = Arc::new(Mutex::new(state));
        let st = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let Some((method, path, body)) = read_http(&mut stream) else {
                    continue;
                };
                let mut s = st.lock().unwrap();
                let base = s.base.clone();
                match (method.as_str(), path.as_str()) {
                    ("GET", "/directory") => {
                        let v = json!({
                            "newNonce": format!("{base}/new-nonce"),
                            "newAccount": format!("{base}/new-account"),
                            "newOrder": format!("{base}/new-order")
                        });
                        http_reply(
                            &mut stream,
                            "200 OK",
                            &[("Content-Type", "application/json".into())],
                            v.to_string().as_bytes(),
                        );
                    }
                    ("HEAD", "/new-nonce") => {
                        http_reply(&mut stream, "200 OK", &[], b"");
                    }
                    ("POST", "/new-account") => {
                        let payload = decode_jws_payload(&body).unwrap();
                        assert_eq!(payload["termsOfServiceAgreed"], json!(true));
                        assert!(
                            payload["contact"][0]
                                .as_str()
                                .unwrap()
                                .starts_with("mailto:admin@")
                        );
                        http_reply(
                            &mut stream,
                            "201 Created",
                            &[
                                ("Location", format!("{base}/acct/1")),
                                ("Content-Type", "application/json".into()),
                            ],
                            br#"{"status":"valid"}"#,
                        );
                    }
                    ("POST", "/new-order") => {
                        let payload = decode_jws_payload(&body).unwrap();
                        let ids = payload["identifiers"].as_array().unwrap();
                        s.domains = ids
                            .iter()
                            .map(|i| i["value"].as_str().unwrap().to_string())
                            .collect();
                        let v = json!({
                            "status": "pending",
                            "authorizations": [format!("{base}/authz/1")],
                            "finalize": format!("{base}/finalize/1")
                        });
                        http_reply(
                            &mut stream,
                            "201 Created",
                            &[
                                ("Location", format!("{base}/order/1")),
                                ("Content-Type", "application/json".into()),
                            ],
                            v.to_string().as_bytes(),
                        );
                    }
                    ("POST", "/authz/1") => {
                        let body_v = if s.validated {
                            json!({
                                "status": "valid",
                                "challenges": [{
                                    "type": "http-01",
                                    "url": format!("{base}/challenge/1"),
                                    "token": "tok123",
                                    "status": "valid"
                                }]
                            })
                        } else if s.fail_validation {
                            json!({
                                "status": "invalid",
                                "challenges": [{
                                    "type": "http-01",
                                    "url": format!("{base}/challenge/1"),
                                    "token": "tok123",
                                    "status": "invalid",
                                    "error": {"detail": "mock validation failed"}
                                }]
                            })
                        } else {
                            json!({
                                "status": "pending",
                                "challenges": [{
                                    "type": "http-01",
                                    "url": format!("{base}/challenge/1"),
                                    "token": "tok123",
                                    "status": "pending"
                                }]
                            })
                        };
                        http_reply(
                            &mut stream,
                            "200 OK",
                            &[("Content-Type", "application/json".into())],
                            body_v.to_string().as_bytes(),
                        );
                    }
                    ("POST", "/challenge/1") => {
                        let file = s.acme_root.join(".well-known/acme-challenge/tok123");
                        let content = fs::read_to_string(&file).unwrap_or_default();
                        assert!(content.starts_with("tok123."));
                        if !s.fail_validation {
                            s.validated = true;
                        }
                        let v = json!({
                            "type": "http-01",
                            "url": format!("{base}/challenge/1"),
                            "status": if s.fail_validation { "invalid" } else { "valid" }
                        });
                        http_reply(
                            &mut stream,
                            "200 OK",
                            &[("Content-Type", "application/json".into())],
                            v.to_string().as_bytes(),
                        );
                    }
                    ("POST", "/finalize/1") => {
                        let payload = decode_jws_payload(&body).unwrap();
                        let csr = b64url_decode(payload["csr"].as_str().unwrap()).unwrap();
                        let csr_path = s.work.join("req.der");
                        let cert_path = s.work.join("cert.pem");
                        let ext_path = s.work.join("ext.cnf");
                        fs::write(&csr_path, csr).unwrap();
                        let san = s
                            .domains
                            .iter()
                            .map(|d| format!("DNS:{d}"))
                            .collect::<Vec<_>>()
                            .join(",");
                        fs::write(&ext_path, format!("subjectAltName={san}\n")).unwrap();
                        let out = Command::new("openssl")
                            .args([
                                "x509",
                                "-req",
                                "-in",
                                &csr_path.to_string_lossy(),
                                "-inform",
                                "DER",
                                "-CA",
                                &s.ca_cert.to_string_lossy(),
                                "-CAkey",
                                &s.ca_key.to_string_lossy(),
                                "-CAcreateserial",
                                "-days",
                                "90",
                                "-extfile",
                                &ext_path.to_string_lossy(),
                                "-out",
                                &cert_path.to_string_lossy(),
                            ])
                            .output()
                            .unwrap();
                        assert!(
                            out.status.success(),
                            "openssl sign failed: {}",
                            String::from_utf8_lossy(&out.stderr)
                        );
                        s.cert_pem = Some(fs::read_to_string(&cert_path).unwrap());
                        http_reply(
                            &mut stream,
                            "200 OK",
                            &[("Content-Type", "application/json".into())],
                            json!({"status": "processing"}).to_string().as_bytes(),
                        );
                    }
                    ("POST", "/order/1") => {
                        let v = if s.cert_pem.is_some() {
                            json!({"status": "valid", "certificate": format!("{base}/cert/1")})
                        } else {
                            json!({"status": "processing"})
                        };
                        http_reply(
                            &mut stream,
                            "200 OK",
                            &[("Content-Type", "application/json".into())],
                            v.to_string().as_bytes(),
                        );
                    }
                    ("POST", "/cert/1") => {
                        let pem = s.cert_pem.clone().unwrap_or_default();
                        http_reply(
                            &mut stream,
                            "200 OK",
                            &[("Content-Type", "application/pem-certificate-chain".into())],
                            pem.as_bytes(),
                        );
                    }
                    _ => {
                        http_reply(&mut stream, "404 Not Found", &[], b"{}");
                    }
                }
            }
        });
        (base, shared)
    }

    fn make_ca(dir: &Path) -> (PathBuf, PathBuf) {
        fs::create_dir_all(dir).unwrap();
        let key = dir.join("ca.key");
        let cert = dir.join("ca.pem");
        let out = Command::new("openssl")
            .args([
                "ecparam",
                "-name",
                "prime256v1",
                "-genkey",
                "-noout",
                "-out",
                &key.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        let out = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-new",
                "-key",
                &key.to_string_lossy(),
                "-subj",
                "/CN=Mock ACME CA",
                "-days",
                "30",
                "-out",
                &cert.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        (key, cert)
    }

    #[test]
    fn issues_http01_certificate_reuses_account_key_and_cleans_challenges() {
        let dir = std::env::temp_dir().join(format!("rspanel-acme-ok-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        let (ca_key, ca_cert) = make_ca(&dir.join("ca"));
        let work = dir.join("mock");
        fs::create_dir_all(&work).unwrap();
        let acme_root = dir.join("acme-root");
        let cert_dir = dir.join("certs");
        let account_key = dir.join("state/account.key");
        let (base, _mock) = start_mock(MockState {
            base: String::new(),
            fail_validation: false,
            validated: false,
            cert_pem: None,
            ca_key,
            ca_cert,
            work,
            acme_root: acme_root.clone(),
            domains: Vec::new(),
        });
        let cfg = AcmeIssueConfig {
            cert_id: "cert1".into(),
            domains: vec!["example.test".into(), "www.example.test".into()],
            email: "admin@example.test".into(),
            directory_url: format!("{base}/directory"),
            cert_dir: cert_dir.to_string_lossy().to_string(),
            acme_root: acme_root.to_string_lossy().to_string(),
            account_key_path: account_key.to_string_lossy().to_string(),
            allow_local: true,
        };
        let res = issue(cfg.clone()).unwrap();
        assert!(res.domains.contains(&"example.test".to_string()));
        assert!(res.domains.contains(&"www.example.test".to_string()));
        assert!(res.not_after.unwrap() > 0);
        assert!(res.issuer.unwrap_or_default().contains("Mock ACME CA"));
        assert_eq!(res.account_url, format!("{base}/acct/1"));
        assert!(!acme_root.join(".well-known/acme-challenge/tok123").exists());
        let cert_file = cert_dir.join("cert1/fullchain.pem");
        let key_file = cert_dir.join("cert1/privkey.pem");
        assert!(cert_file.exists() && key_file.exists());
        let mode = fs::metadata(&key_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let key_before = fs::read(&account_key).unwrap();
        assert_eq!(
            fs::metadata(&account_key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Second issuance reuses the persisted account key.
        let cfg2 = AcmeIssueConfig {
            cert_id: "cert2".into(),
            ..cfg
        };
        let res2 = issue(cfg2).unwrap();
        assert!(res2.domains.contains(&"example.test".to_string()));
        assert_eq!(fs::read(&account_key).unwrap(), key_before);
    }

    #[test]
    fn failed_validation_cleans_challenge_and_does_not_write_cert() {
        let dir = std::env::temp_dir().join(format!("rspanel-acme-fail-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        let (ca_key, ca_cert) = make_ca(&dir.join("ca"));
        let work = dir.join("mock");
        fs::create_dir_all(&work).unwrap();
        let acme_root = dir.join("acme-root");
        let cert_dir = dir.join("certs");
        let account_key = dir.join("state/account.key");
        let (base, _mock) = start_mock(MockState {
            base: String::new(),
            fail_validation: true,
            validated: false,
            cert_pem: None,
            ca_key,
            ca_cert,
            work,
            acme_root: acme_root.clone(),
            domains: Vec::new(),
        });
        let err = issue(AcmeIssueConfig {
            cert_id: "certfail".into(),
            domains: vec!["example.test".into()],
            email: "admin@example.test".into(),
            directory_url: format!("{base}/directory"),
            cert_dir: cert_dir.to_string_lossy().to_string(),
            acme_root: acme_root.to_string_lossy().to_string(),
            account_key_path: account_key.to_string_lossy().to_string(),
            allow_local: true,
        })
        .unwrap_err();
        assert!(err.to_string().contains("mock validation failed"));
        assert!(!acme_root.join(".well-known/acme-challenge/tok123").exists());
        assert!(!cert_dir.join("certfail").exists());
        assert!(
            issue(AcmeIssueConfig {
                cert_id: "bad".into(),
                domains: vec!["*.example.test".into()],
                email: "admin@example.test".into(),
                directory_url: format!("{base}/directory"),
                cert_dir: cert_dir.to_string_lossy().to_string(),
                acme_root: acme_root.to_string_lossy().to_string(),
                account_key_path: account_key.to_string_lossy().to_string(),
                allow_local: true,
            })
            .is_err()
        );
    }
}
