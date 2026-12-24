use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use tokio::sync::RwLock;

use super::session::SessionStore;

const DEFAULT_REFRESH_COOLDOWN: Duration = Duration::from_secs(30);
const DEFAULT_REFRESH_ERROR_COOLDOWN: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct AppState {
    pub client: Client,
    pub default_max_height: u32,
    pub port: u16,
    pub bind: String,
    pub refresh_cooldown: Duration,
    pub refresh_error_cooldown: Duration,
    pub sessions: Arc<RwLock<SessionStore>>,
}

impl AppState {
    pub fn new(client: Client, default_max_height: u32, port: u16, bind: String) -> Self {
        Self {
            client,
            default_max_height,
            port,
            bind,
            refresh_cooldown: DEFAULT_REFRESH_COOLDOWN,
            refresh_error_cooldown: DEFAULT_REFRESH_ERROR_COOLDOWN,
            sessions: Arc::new(RwLock::new(SessionStore::default())),
        }
    }
}
