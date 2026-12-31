//! Wasmtime Component Model plugin runtime with strict host ABI, fuel/epoch
//! timeouts, memory limits and synchronous host callbacks implemented by the
//! server (KV/HTTP/notify/capability).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wasmtime::component::{Component, Linker, bindgen};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap};
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::PluginError;

bindgen!({ path: "wit", world: "plugin" });
use rspanel::plugin::{capability, http, kv, log, notify, types};

pub const MAX_PAYLOAD_BYTES: usize = 256 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// Synchronous host callbacks invoked from WASM imports. Implementations are
/// responsible for permission checks (using the plugin's granted permissions
/// and current caller context) and for enforcing quota/business policy.
pub trait HostCallbacks: Send + Sync {
    fn kv_get(&self, key: &str) -> Result<Option<String>, String>;
    fn kv_set(&self, key: &str, value: &str) -> Result<(), String>;
    fn kv_delete(&self, key: &str) -> Result<bool, String>;
    fn kv_list_prefix(&self, prefix: &str, limit: u32) -> Result<Vec<String>, String>;
    fn log(&self, level: &str, message: &str);
    fn http(&self, req: HttpRequest) -> Result<HttpResponse, String>;
    fn notify(&self, title: &str, message: &str, host_id: Option<&str>) -> Result<(), String>;
    fn capability(
        &self,
        capability_id: &str,
        method: &str,
        params_json: &str,
        host_id: Option<&str>,
    ) -> Result<String, String>;
}

pub struct HostState {
    limits: StoreLimits,
    ctx: Option<Arc<dyn HostCallbacks>>,
    wasi: WasiCtx,
    table: ResourceTable,
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

fn ctx(state: &mut HostState) -> Result<Arc<dyn HostCallbacks>, String> {
    state
        .ctx
        .clone()
        .ok_or_else(|| "plugin host context unavailable".to_string())
}

fn valid_kv_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > 255 || key.chars().any(|c| c.is_control()) {
        return Err("kv key must be 1..=255 printable bytes".into());
    }
    Ok(())
}

impl kv::Host for HostState {
    fn get(&mut self, key: String) -> Result<Option<String>, String> {
        valid_kv_key(&key)?;
        ctx(self)?.kv_get(&key)
    }
    fn set(&mut self, key: String, value: String) -> Result<(), String> {
        valid_kv_key(&key)?;
        if value.len() > 64 * 1024 {
            return Err("kv value exceeds 64 KiB".into());
        }
        ctx(self)?.kv_set(&key, &value)
    }
    fn delete(&mut self, key: String) -> Result<bool, String> {
        valid_kv_key(&key)?;
        ctx(self)?.kv_delete(&key)
    }
    fn list_prefix(&mut self, prefix: String, limit: u32) -> Result<Vec<String>, String> {
        if prefix.len() > 255 || !(1..=1000).contains(&limit) {
            return Err("invalid list-prefix arguments".into());
        }
        ctx(self)?.kv_list_prefix(&prefix, limit)
    }
}

fn sanitize_log(message: &str) -> String {
    message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(2048)
        .collect()
}

impl log::Host for HostState {
    fn info(&mut self, message: String) {
        if let Some(c) = &self.ctx {
            c.log("info", &sanitize_log(&message));
        }
    }
    fn warn(&mut self, message: String) {
        if let Some(c) = &self.ctx {
            c.log("warn", &sanitize_log(&message));
        }
    }
    fn error(&mut self, message: String) {
        if let Some(c) = &self.ctx {
            c.log("error", &sanitize_log(&message));
        }
    }
}

impl http::Host for HostState {
    fn request(&mut self, req: types::HttpRequest) -> Result<types::HttpResponse, String> {
        let headers = req.headers.into_iter().collect::<Vec<_>>();
        if req.method.len() > 16
            || req.url.len() > 2048
            || req.body.len() > MAX_PAYLOAD_BYTES
            || headers.len() > 64
            || headers.iter().any(|(k, v)| {
                k.len() > 128
                    || v.len() > 1024
                    || k.contains(['\r', '\n'])
                    || v.contains(['\r', '\n'])
            })
        {
            return Err("http request exceeds limits".into());
        }
        let resp = ctx(self)?.http(HttpRequest {
            method: req.method,
            url: req.url,
            headers,
            body: req.body,
        })?;
        if resp.body.len() > 512 * 1024 || resp.headers.len() > 128 {
            return Err("http response exceeds limits".into());
        }
        Ok(types::HttpResponse {
            status: resp.status,
            headers: resp.headers,
            body: resp.body,
        })
    }
}

impl notify::Host for HostState {
    fn send(
        &mut self,
        title: String,
        message: String,
        host_id: Option<String>,
    ) -> Result<(), String> {
        if title.is_empty() || title.len() > 200 || message.len() > 4096 {
            return Err("notification title/message exceeds limits".into());
        }
        ctx(self)?.notify(&title, &message, host_id.as_deref())
    }
}

impl capability::Host for HostState {
    fn call(
        &mut self,
        capability_id: String,
        method: String,
        params_json: String,
        host_id: Option<String>,
    ) -> Result<String, String> {
        if capability_id.len() > 128 || method.len() > 128 || params_json.len() > 64 * 1024 {
            return Err("capability call exceeds limits".into());
        }
        let res =
            ctx(self)?.capability(&capability_id, &method, &params_json, host_id.as_deref())?;
        if res.len() > MAX_RESPONSE_BYTES {
            return Err("capability result exceeds 256 KiB".into());
        }
        Ok(res)
    }
}

#[derive(Debug, Clone)]
pub struct PluginResponse {
    pub status: u16,
    pub payload_json: String,
}

pub struct LoadedPlugin {
    instance: Plugin,
    store: Mutex<Store<HostState>>,
    timeout_ms: u64,
    fuel: u64,
}

fn map_trap_simple(err: wasmtime::Error, context: &str) -> PluginError {
    if let Some(Trap::OutOfFuel) | Some(Trap::Interrupt) = err.downcast_ref::<Trap>() {
        return PluginError::ResourceLimit(format!("{context}: fuel/time limit exceeded"));
    }
    PluginError::Runtime(format!("{context}: {err}"))
}

fn map_trap(err: wasmtime::Error) -> PluginError {
    if let Some(Trap::OutOfFuel) | Some(Trap::Interrupt) = err.downcast_ref::<Trap>() {
        return PluginError::ResourceLimit("plugin exceeded fuel/time limit".into());
    }
    let message = err.to_string();
    let lower = message.to_ascii_lowercase();
    if lower.contains("fuel") || lower.contains("epoch") || lower.contains("timeout") {
        PluginError::ResourceLimit(message)
    } else {
        PluginError::Runtime(message)
    }
}

impl LoadedPlugin {
    fn prepare(
        &self,
        store: &mut Store<HostState>,
        ctx: Arc<dyn HostCallbacks>,
    ) -> Result<(), PluginError> {
        store.data_mut().ctx = Some(ctx);
        store
            .set_fuel(self.fuel)
            .map_err(|e| PluginError::Runtime(e.to_string()))?;
        store.set_epoch_deadline(self.timeout_ms.div_ceil(10).max(1));
        store.epoch_deadline_trap();
        Ok(())
    }

    pub fn call_init(
        &self,
        ctx: Arc<dyn HostCallbacks>,
        config_json: &str,
    ) -> Result<(), PluginError> {
        if config_json.len() > 64 * 1024 {
            return Err(PluginError::Runtime("init config too large".into()));
        }
        let mut guard = self
            .store
            .lock()
            .map_err(|_| PluginError::Runtime("plugin store lock poisoned".into()))?;
        self.prepare(&mut guard, ctx)?;
        let result = self.instance.call_init(&mut *guard, config_json);
        guard.data_mut().ctx = None;
        match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(msg)) => Err(PluginError::GuestError(msg)),
            Err(e) => Err(map_trap(e)),
        }
    }

    pub fn call_handle(
        &self,
        ctx: Arc<dyn HostCallbacks>,
        method: &str,
        payload_json: &str,
        host_id: Option<&str>,
    ) -> Result<PluginResponse, PluginError> {
        if method.is_empty() || method.len() > 128 || payload_json.len() > MAX_PAYLOAD_BYTES {
            return Err(PluginError::Runtime(
                "rpc method/payload exceeds limits".into(),
            ));
        }
        let mut guard = self
            .store
            .lock()
            .map_err(|_| PluginError::Runtime("plugin store lock poisoned".into()))?;
        self.prepare(&mut guard, ctx)?;
        let request = types::Request {
            method: method.to_string(),
            payload_json: payload_json.to_string(),
            host_id: host_id.map(str::to_string),
        };
        let result = self.instance.call_handle(&mut *guard, &request);
        guard.data_mut().ctx = None;
        match result {
            Ok(Ok(resp)) => {
                if resp.payload_json.len() > MAX_RESPONSE_BYTES {
                    return Err(PluginError::ResourceLimit(
                        "plugin response exceeds 256 KiB".into(),
                    ));
                }
                Ok(PluginResponse {
                    status: resp.status,
                    payload_json: resp.payload_json,
                })
            }
            Ok(Err(msg)) => Err(PluginError::GuestError(msg)),
            Err(e) => Err(map_trap(e)),
        }
    }
}

pub struct PluginRuntime {
    engine: Engine,
    max_memory_mb: u64,
    max_execution_ms: u64,
    stop: Arc<AtomicBool>,
}

impl PluginRuntime {
    pub fn new(max_memory_mb: u64, max_execution_ms: u64) -> Result<Self, PluginError> {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.wasm_component_model(true);
        let engine = Engine::new(&config).map_err(|e| PluginError::Runtime(e.to_string()))?;
        let stop = Arc::new(AtomicBool::new(false));
        let ticker_engine = engine.clone();
        let ticker_stop = stop.clone();
        std::thread::Builder::new()
            .name("rspanel-plugin-epoch".into())
            .spawn(move || {
                while !ticker_stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                    ticker_engine.increment_epoch();
                }
            })
            .map_err(|e| PluginError::Runtime(format!("spawn epoch ticker: {e}")))?;
        Ok(Self {
            engine,
            max_memory_mb: max_memory_mb.clamp(1, 64),
            max_execution_ms: max_execution_ms.clamp(100, 5000),
            stop,
        })
    }

    pub fn max_memory_mb(&self) -> u64 {
        self.max_memory_mb
    }

    pub fn max_execution_ms(&self) -> u64 {
        self.max_execution_ms
    }

    pub fn load(
        &self,
        wasm: &[u8],
        manifest_memory_mb: Option<u64>,
        manifest_timeout_ms: Option<u64>,
    ) -> Result<LoadedPlugin, PluginError> {
        let memory_mb = manifest_memory_mb
            .unwrap_or(self.max_memory_mb)
            .clamp(1, self.max_memory_mb);
        let timeout_ms = manifest_timeout_ms
            .unwrap_or(self.max_execution_ms)
            .clamp(1, self.max_execution_ms);
        let component = Component::new(&self.engine, wasm)
            .map_err(|e| PluginError::Runtime(format!("compile component: {e}")))?;
        let limits = StoreLimitsBuilder::new()
            .memory_size((memory_mb * 1024 * 1024) as usize)
            .instances(4)
            .memories(4)
            .tables(8)
            .build();
        // Minimal WASI context: no preopened directories, no environment, no
        // arguments, closed stdio, and all socket addresses denied by default.
        let wasi = WasiCtxBuilder::new().build();
        let mut store = Store::new(
            &self.engine,
            HostState {
                limits,
                ctx: None,
                wasi,
                table: ResourceTable::new(),
            },
        );
        store.limiter(|s| &mut s.limits);
        let mut linker: Linker<HostState> = Linker::new(&self.engine);
        type SelfData = wasmtime::component::HasSelf<HostState>;
        kv::add_to_linker::<_, SelfData>(&mut linker, |s: &mut HostState| s)
            .map_err(|e| PluginError::Runtime(e.to_string()))?;
        log::add_to_linker::<_, SelfData>(&mut linker, |s: &mut HostState| s)
            .map_err(|e| PluginError::Runtime(e.to_string()))?;
        http::add_to_linker::<_, SelfData>(&mut linker, |s: &mut HostState| s)
            .map_err(|e| PluginError::Runtime(e.to_string()))?;
        notify::add_to_linker::<_, SelfData>(&mut linker, |s: &mut HostState| s)
            .map_err(|e| PluginError::Runtime(e.to_string()))?;
        capability::add_to_linker::<_, SelfData>(&mut linker, |s: &mut HostState| s)
            .map_err(|e| PluginError::Runtime(e.to_string()))?;
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)
            .map_err(|e| PluginError::Runtime(format!("add WASI stubs: {e}")))?;
        store
            .set_fuel(50_000_000)
            .map_err(|e| PluginError::Runtime(e.to_string()))?;
        store.set_epoch_deadline(timeout_ms.div_ceil(10).max(1) * 10);
        store.epoch_deadline_trap();
        let instance = Plugin::instantiate(&mut store, &component, &linker)
            .map_err(|e| map_trap_simple(e, "instantiate component"))?;
        let fuel = timeout_ms
            .saturating_mul(20_000)
            .clamp(100_000, 200_000_000);
        Ok(LoadedPlugin {
            instance,
            store: Mutex::new(store),
            timeout_ms,
            fuel,
        })
    }
}

impl Drop for PluginRuntime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct MockHost {
        kv: Mutex<std::collections::BTreeMap<String, String>>,
        notifications: AtomicUsize,
    }
    impl MockHost {
        fn new() -> Self {
            Self {
                kv: Mutex::new(Default::default()),
                notifications: AtomicUsize::new(0),
            }
        }
    }
    impl HostCallbacks for MockHost {
        fn kv_get(&self, key: &str) -> Result<Option<String>, String> {
            Ok(self.kv.lock().unwrap().get(key).cloned())
        }
        fn kv_set(&self, key: &str, value: &str) -> Result<(), String> {
            self.kv
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }
        fn kv_delete(&self, key: &str) -> Result<bool, String> {
            Ok(self.kv.lock().unwrap().remove(key).is_some())
        }
        fn kv_list_prefix(&self, prefix: &str, limit: u32) -> Result<Vec<String>, String> {
            Ok(self
                .kv
                .lock()
                .unwrap()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .take(limit as usize)
                .cloned()
                .collect())
        }
        fn log(&self, _level: &str, _message: &str) {}
        fn http(&self, _req: HttpRequest) -> Result<HttpResponse, String> {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: "{}".into(),
            })
        }
        fn notify(
            &self,
            _title: &str,
            _message: &str,
            _host_id: Option<&str>,
        ) -> Result<(), String> {
            self.notifications.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn capability(
            &self,
            _capability_id: &str,
            _method: &str,
            _params_json: &str,
            _host_id: Option<&str>,
        ) -> Result<String, String> {
            Ok("{\"ok\":true}".into())
        }
    }

    fn example_wasm() -> Option<Vec<u8>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/plugins/hello/plugin.wasm");
        std::fs::read(path).ok()
    }

    #[test]
    fn runs_component_with_host_imports_and_limits() {
        let Some(wasm) = example_wasm() else {
            return;
        };
        let runtime = PluginRuntime::new(64, 5000).unwrap();
        let loaded = runtime.load(&wasm, Some(32), Some(3000)).unwrap();
        let host = Arc::new(MockHost::new());
        loaded.call_init(host.clone(), "{}").unwrap();
        let resp = loaded
            .call_handle(host.clone(), "kv.set", r#"{"key":"k","value":"v"}"#, None)
            .unwrap();
        assert_eq!(resp.status, 200);
        let resp = loaded
            .call_handle(host.clone(), "kv.get", r#"{"key":"k"}"#, None)
            .unwrap();
        assert!(resp.payload_json.contains("\"v\""));
        let probe = loaded
            .call_handle(host.clone(), "sandbox_probe", "{}", None)
            .unwrap();
        let probe_json: serde_json::Value = serde_json::from_str(&probe.payload_json).unwrap();
        let data = &probe_json["data"];
        assert_eq!(data["fs_read_ok"], false, "plugin must not read host files");
        assert!(
            data["env_home"].is_null(),
            "plugin must not see host environment"
        );
        assert_eq!(data["env_args"], 0, "plugin must not see host args");
        assert_eq!(
            data["tcp_connect_ok"], false,
            "plugin must not open host sockets"
        );
        let resp = loaded
            .call_handle(
                host.clone(),
                "notify",
                r#"{"title":"t","message":"m"}"#,
                None,
            )
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(host.notifications.load(Ordering::SeqCst), 1);
        let err = loaded
            .call_handle(host.clone(), "loop", "{}", None)
            .unwrap_err();
        assert!(matches!(err, PluginError::ResourceLimit(_)), "{err}");
        let err = loaded
            .call_handle(host.clone(), "trap", "{}", None)
            .unwrap_err();
        assert!(matches!(err, PluginError::Runtime(_)), "{err}");
        // A trapped instance is not reusable; the host reloads/restarts it and
        // plugin KV data survives in the host store.
        drop(loaded);
        let reloaded = runtime.load(&wasm, Some(32), Some(3000)).unwrap();
        reloaded.call_init(host.clone(), "{}").unwrap();
        let resp = reloaded
            .call_handle(host, "kv.get", r#"{"key":"k"}"#, None)
            .unwrap();
        assert!(resp.payload_json.contains("\"v\""));
    }
}
