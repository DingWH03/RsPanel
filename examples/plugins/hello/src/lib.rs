//! Minimal example RsPanel plugin (WASM Component Model) used for docs, tests
//! and the packaged example artifact.
wit_bindgen::generate!({
    path: "../../../crates/rspanel-plugin/wit",
    world: "plugin",
});

use serde_json::{Value, json};

struct HelloPlugin;

impl Guest for HelloPlugin {
    fn init(_config_json: String) -> Result<(), String> {
        rspanel::plugin::log::info("hello plugin initialized");
        Ok(())
    }

    fn handle(req: Request) -> Result<Response, String> {
        let payload: Value = if req.payload_json.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(&req.payload_json) {
                Ok(v) => v,
                Err(e) => return Ok(error(400, &format!("invalid payload JSON: {e}"))),
            }
        };
        let ok = |v: Value| {
            Ok(Response {
                status: 200,
                payload_json: json!({"ok": true, "data": v}).to_string(),
            })
        };
        match req.method.as_str() {
            "ping" => Ok(Response {
                status: 200,
                payload_json: json!({
                    "ok": true,
                    "plugin": "com.example.hello",
                    "version": "1.0.0",
                    "abi": "1.0.0"
                })
                .to_string(),
            }),
            "kv.set" => {
                let key = payload.get("key").and_then(Value::as_str).unwrap_or("");
                let value = payload.get("value").and_then(Value::as_str).unwrap_or("");
                if key.is_empty() {
                    return Ok(error(400, "key is required"));
                }
                match rspanel::plugin::kv::set(key, value) {
                    Ok(()) => ok(json!({"key": key, "saved": true})),
                    Err(e) => Ok(error(403, &e)),
                }
            }
            "kv.get" => {
                let key = payload.get("key").and_then(Value::as_str).unwrap_or("");
                if key.is_empty() {
                    return Ok(error(400, "key is required"));
                }
                match rspanel::plugin::kv::get(key) {
                    Ok(value) => ok(json!({"key": key, "value": value})),
                    Err(e) => Ok(error(403, &e)),
                }
            }
            "notify" => {
                let title = payload.get("title").and_then(Value::as_str).unwrap_or("Hello");
                let message = payload
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Notification from example plugin");
                match rspanel::plugin::notify::send(title, message, req.host_id.as_deref()) {
                    Ok(()) => ok(json!({"notified": true})),
                    Err(e) => Ok(error(403, &e)),
                }
            }
            "metrics" => {
                let Some(host_id) = req.host_id.clone() else {
                    return Ok(error(400, "host_id is required for metrics"));
                };
                let params = payload
                    .get("params")
                    .cloned()
                    .unwrap_or_else(|| json!({"host_id": host_id}));
                let params_json = params.to_string();
                match rspanel::plugin::capability::call(
                    "host.metrics.read",
                    "host.metrics.snapshot",
                    &params_json,
                    Some(host_id.as_str()),
                ) {
                    Ok(raw) => match serde_json::from_str::<Value>(&raw) {
                        Ok(v) => ok(v),
                        Err(_) => ok(json!({"raw": raw})),
                    },
                    Err(e) => Ok(error(403, &e)),
                }
            }
            "sandbox_probe" => {
                let fs_ok = std::fs::read_to_string("/etc/hostname").is_ok();
                let env_home = std::env::var("HOME").ok();
                let args = std::env::args().count();
                let connect_addr: std::net::SocketAddr = "127.0.0.1:1".parse().unwrap();
                let net_ok = std::net::TcpStream::connect_timeout(
                    &connect_addr,
                    std::time::Duration::from_millis(100),
                )
                .is_ok();
                ok(json!({
                    "fs_read_ok": fs_ok,
                    "env_home": env_home,
                    "env_args": args,
                    "tcp_connect_ok": net_ok
                }))
            }
            "loop" => {
                let mut counter: u64 = 0;
                loop {
                    counter = counter.wrapping_add(core::hint::black_box(1));
                    if counter == u64::MAX {
                        break;
                    }
                }
                ok(json!({"unexpected": true}))
            }
            "trap" => {
                panic!("intentional plugin trap");
            }
            other => Ok(error(404, &format!("unknown method: {other}"))),
        }
    }
}

fn error(status: u16, message: &str) -> Response {
    Response {
        status,
        payload_json: json!({"ok": false, "error": message}).to_string(),
    }
}

export!(HelloPlugin);
