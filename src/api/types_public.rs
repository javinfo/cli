//! Types for unauthenticated public endpoints (`/stats`, `/status.json`, `/health`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Per-provider document counts from `GET /stats`.
#[allow(dead_code)]
pub type StatsResponse = BTreeMap<String, u64>;

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceHealth {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub documents: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicStatusResponse {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub sources: BTreeMap<String, SourceHealth>,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default)]
    pub time: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct HealthResponse {
    #[serde(default)]
    pub status: String,
}
