use std::sync::Arc;

use reqwest::Client;
use tokio::sync::RwLock;

use super::session::SessionStore;

#[derive(Clone)]
pub struct AppState {
    pub client: Client,
    pub default_max_height: u32,
    pub port: u16,
    pub bind: String,
    pub sessions: Arc<RwLock<SessionStore>>,
}

impl AppState {
    pub fn new(client: Client, default_max_height: u32, port: u16, bind: String) -> Self {
        Self {
            client,
            default_max_height,
            port,
            bind,
            sessions: Arc::new(RwLock::new(SessionStore::default())),
        }
    }
}
