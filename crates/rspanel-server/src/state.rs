use rspanel_agent_client::AgentClient;
use rspanel_core::config::ServerConfig;
use rspanel_proto::EventEnvelope;
use rspanel_storage::Store;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use tokio::sync::{Mutex, broadcast};

#[derive(Debug, Clone)]
pub struct TerminalSession {
    pub session_id: String,
    pub stream_id: String,
    pub user_id: String,
    pub host_id: String,
    pub socket_path: PathBuf,
    pub created_at: i64,
    pub last_activity: Arc<std::sync::atomic::AtomicI64>,
}

#[derive(Debug, Clone)]
pub struct PublishedEvent {
    pub id: u64,
    pub envelope: EventEnvelope,
}

/// Bounded in-process event bus with short in-memory replay history for SSE clients.
pub struct EventBus {
    tx: broadcast::Sender<PublishedEvent>,
    seq: AtomicU64,
    history: StdMutex<VecDeque<PublishedEvent>>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(64));
        Self {
            tx,
            seq: AtomicU64::new(0),
            history: StdMutex::new(VecDeque::new()),
        }
    }

    pub fn publish(&self, envelope: EventEnvelope) -> u64 {
        let id = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let event = PublishedEvent { id, envelope };
        if let Ok(mut history) = self.history.lock() {
            history.push_back(event.clone());
            while history.len() > 512 {
                history.pop_front();
            }
        }
        let _ = self.tx.send(event);
        id
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PublishedEvent> {
        self.tx.subscribe()
    }

    pub fn recent_events(&self, since_ts: i64) -> Vec<PublishedEvent> {
        self.history
            .lock()
            .map(|h| {
                h.iter()
                    .filter(|e| e.envelope.ts >= since_ts)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn replay_since(&self, last_id: u64) -> Vec<PublishedEvent> {
        if last_id == 0 {
            return Vec::new();
        }
        self.history
            .lock()
            .map(|h| h.iter().filter(|e| e.id > last_id).cloned().collect())
            .unwrap_or_default()
    }
}

pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub config_path: PathBuf,
    pub security_entrance: RwLock<String>,
    pub store: Store,
    pub agent: AgentClient,
    pub master_key: Arc<Vec<u8>>,
    pub events: Arc<EventBus>,
    pub plugins: Arc<crate::plugins::PluginManager>,
    pub terminals: Arc<Mutex<HashMap<String, TerminalSession>>>,
    pub login_limiter: StdMutex<HashMap<String, (u32, i64)>>,
}
