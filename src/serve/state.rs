use reqwest::Client;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct AppState {
    pub client: Client,
    pub max_height: u32,
    /// code → variant playlist base directory (for rebuilding segment URLs).
    pub bases: Arc<RwLock<HashMap<String, String>>>,
}

impl AppState {
    pub fn new(client: Client, max_height: u32) -> Self {
        Self {
            client,
            max_height,
            bases: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}
