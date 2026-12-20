//! Types for `/resolve` and `/resolve/*` endpoints.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::types::Streams;

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveCore {
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub share_slug: String,
    #[serde(default)]
    pub found: bool,
    #[serde(default)]
    pub variants: Vec<String>,
    #[serde(default)]
    pub content_id_guess: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub link: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveCard {
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub data_uri: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveResponse {
    #[serde(flatten)]
    pub core: ResolveCore,
    #[serde(default)]
    pub card: Option<ResolveCard>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveBatchRequest {
    pub codes: Vec<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveBatchItem {
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub found: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveBatchResponse {
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub found: u64,
    #[serde(default)]
    pub results: Vec<ResolveBatchItem>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveShared {
    #[serde(default)]
    pub actresses: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub maker: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveCompareResponse {
    #[serde(default)]
    pub a: ResolveCore,
    #[serde(default)]
    pub b: ResolveCore,
    #[serde(default)]
    pub shared: ResolveShared,
    #[serde(default)]
    pub similarity: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvenanceCandidate {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub value: Value,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvenanceField {
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub candidates: Vec<ProvenanceCandidate>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveProvenanceResponse {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub found: bool,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, ProvenanceField>,
    #[serde(default)]
    pub data: BTreeMap<String, Value>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveAvailability {
    #[serde(default)]
    pub magnets: u64,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub sample: bool,
    #[serde(default)]
    pub trailer: bool,
    #[serde(default)]
    pub gallery: u64,
    #[serde(default)]
    pub subtitles: Vec<String>,
    #[serde(default)]
    pub uncensored: bool,
    #[serde(default)]
    pub score: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveStreamsResponse {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub found: bool,
    #[serde(default)]
    pub playback: String,
    #[serde(default)]
    pub availability: ResolveAvailability,
    #[serde(default)]
    pub streams: Option<Streams>,
    #[serde(default)]
    pub sample_url: Option<String>,
    #[serde(default)]
    pub gallery_count: u64,
    #[serde(default)]
    pub sources: Vec<String>,
}
