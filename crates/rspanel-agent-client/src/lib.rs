//! Local agent client (HTTP over Unix Domain Socket, JSON-RPC 2.0).
use rspanel_proto::{AgentHealth, RpcError, RpcMeta, RpcRequest, RpcResponse};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

#[derive(Debug, Error)]
pub enum AgentClientError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("agent timed out after {0:?}")]
    Timeout(Duration),
    #[error("invalid HTTP response: {0}")]
    Http(String),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("agent rpc error [{code_name}]: {message}")]
    Rpc {
        rpc_code: i32,
        code_name: String,
        message: String,
    },
}

impl AgentClientError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Timeout(_) => "timeout",
            Self::Rpc { code_name, .. } => match code_name.as_str() {
                "permission_denied" => "permission_denied",
                "not_found" => "not_found",
                "invalid_argument" => "invalid_argument",
                "path_outside_scope" => "path_outside_scope",
                "dependency_missing" => "dependency_missing",
                "config_validation_failed" => "config_validation_failed",
                "apply_failed_rolled_back" => "apply_failed_rolled_back",
                "not_supported" => "not_supported",
                "operation_conflict" => "operation_conflict",
                "host_mismatch" => "host_mismatch",
                _ => "agent_error",
            },
            _ => "agent_error",
        }
    }
}

#[derive(Clone)]
pub struct AgentClient {
    socket: PathBuf,
    host_id: String,
    timeout: Duration,
}

impl AgentClient {
    pub fn new(socket: impl Into<PathBuf>, host_id: impl Into<String>, timeout_ms: u64) -> Self {
        Self {
            socket: socket.into(),
            host_id: host_id.into(),
            timeout: Duration::from_millis(timeout_ms.max(500)),
        }
    }
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Clone this client with a different per-request timeout (for long-running jobs).
    pub fn with_timeout(&self, timeout: Duration) -> Self {
        Self {
            socket: self.socket.clone(),
            host_id: self.host_id.clone(),
            timeout: timeout.max(Duration::from_millis(500)),
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, AgentClientError> {
        self.call_with_meta(method, params, None, None, None).await
    }

    pub async fn call_with_meta(
        &self,
        method: &str,
        params: Value,
        job_id: Option<&str>,
        operation_id: Option<&str>,
        fencing_token: Option<&str>,
    ) -> Result<Value, AgentClientError> {
        let req = RpcRequest {
            jsonrpc: "2.0".into(),
            id: uuid::Uuid::now_v7().to_string(),
            method: method.into(),
            params,
            meta: Some(RpcMeta {
                request_id: uuid::Uuid::now_v7().to_string(),
                host_id: self.host_id.clone(),
                actor: Value::Object(Default::default()),
                job_id: job_id.map(str::to_string),
                operation_id: operation_id.map(str::to_string),
                fencing_token: fencing_token.map(str::to_string),
            }),
        };
        let body = serde_json::to_vec(&req)?;
        let (status, resp_body) = self.http("POST", "/rpc/v1", Some(&body)).await?;
        if !(200..300).contains(&status) {
            return Err(AgentClientError::Http(format!(
                "status {status}: {}",
                String::from_utf8_lossy(&resp_body)
            )));
        }
        let response: RpcResponse = serde_json::from_slice(&resp_body)?;
        if let Some(err) = response.error {
            return Err(map_rpc_error(err));
        }
        Ok(response.result.unwrap_or(Value::Null))
    }

    pub async fn health(&self) -> Result<AgentHealth, AgentClientError> {
        let (status, body) = self.http("GET", "/health/v1", None).await?;
        if !(200..300).contains(&status) {
            return Err(AgentClientError::Http(format!("status {status}")));
        }
        Ok(serde_json::from_slice(&body)?)
    }

    async fn http(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<(u16, Vec<u8>), AgentClientError> {
        let fut = async {
            let mut stream = UnixStream::connect(&self.socket).await?;
            let mut req = format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nUser-Agent: rspanel-agent-client\r\nConnection: close\r\n"
            );
            if let Some(b) = body {
                req.push_str("Content-Type: application/json\r\n");
                req.push_str(&format!("Content-Length: {}\r\n", b.len()));
            }
            req.push_str("\r\n");
            stream.write_all(req.as_bytes()).await?;
            if let Some(b) = body {
                stream.write_all(b).await?;
            }
            stream.flush().await?;
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await?;
            let split = raw
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .ok_or_else(|| AgentClientError::Http("missing header terminator".into()))?;
            let head = String::from_utf8_lossy(&raw[..split]);
            let mut lines = head.lines();
            let status_line = lines.next().unwrap_or("");
            let status: u16 = status_line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| AgentClientError::Http(format!("bad status line: {status_line}")))?;
            let mut content_length: Option<usize> = None;
            let mut chunked = false;
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    let k = k.to_ascii_lowercase();
                    let v = v.trim();
                    if k == "content-length" {
                        content_length = v.parse().ok();
                    }
                    if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
                        chunked = true;
                    }
                }
            }
            let body_raw = &raw[split + 4..];
            let body = if chunked {
                decode_chunked(body_raw)?
            } else if let Some(n) = content_length {
                body_raw[..n.min(body_raw.len())].to_vec()
            } else {
                body_raw.to_vec()
            };
            Ok((status, body))
        };
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(r) => r,
            Err(_) => Err(AgentClientError::Timeout(self.timeout)),
        }
    }
}

fn map_rpc_error(err: RpcError) -> AgentClientError {
    let code_name = err
        .data
        .as_ref()
        .and_then(|d| d.get("code"))
        .and_then(|v| v.as_str())
        .unwrap_or("internal")
        .to_string();
    AgentClientError::Rpc {
        rpc_code: err.code,
        code_name,
        message: err.message,
    }
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, AgentClientError> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            return Err(AgentClientError::Http("bad chunked encoding".into()));
        };
        let size_str = String::from_utf8_lossy(&data[..pos]);
        let size = usize::from_str_radix(size_str.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| AgentClientError::Http("bad chunk size".into()))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err(AgentClientError::Http("truncated chunk".into()));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}
