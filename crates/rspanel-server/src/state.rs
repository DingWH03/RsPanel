use rspanel_agent_client::AgentClient;
use rspanel_core::config::ServerConfig;
use rspanel_proto::EventEnvelope;
use rspanel_storage::Store;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast};

#[derive(Debug, Clone)]
pub struct TerminalSession {
    pub session_id: String,
    pub user_id: String,
    pub host_id: String,
    pub socket_path: PathBuf,
}

pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub store: Store,
    pub agent: AgentClient,
    pub master_key: Arc<Vec<u8>>,
    pub events: broadcast::Sender<EventEnvelope>,
    pub terminals: Arc<Mutex<HashMap<String, TerminalSession>>>,
}
