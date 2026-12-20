//! Types for `/vision/*` endpoints.

use serde::{Deserialize, Serialize};

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionMovie {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub title_ja: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub runtime_mins: Option<f64>,
    #[serde(default)]
    pub maker: Option<String>,
    #[serde(default)]
    pub actresses: Vec<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub rating: Option<f64>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionMatchedFrame {
    #[serde(default)]
    pub timestamp_s: f64,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub thumb_url: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionImageCandidate {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub matched_frames: Vec<VisionMatchedFrame>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionImageResponse {
    #[serde(default, rename = "match")]
    pub matched_code: Option<String>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub timestamp_s: Option<f64>,
    #[serde(default)]
    pub movie: Option<VisionMovie>,
    #[serde(default)]
    pub candidates: Vec<VisionImageCandidate>,
    #[serde(default)]
    pub matched_frames: Vec<VisionMatchedFrame>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionClipCandidate {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub score: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionClipResponse {
    #[serde(default, rename = "match")]
    pub matched_code: Option<String>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub timestamp_s: Option<f64>,
    #[serde(default)]
    pub movie: Option<VisionMovie>,
    #[serde(default)]
    pub candidates: Vec<VisionClipCandidate>,
}

/// Response headers surfaced by `/vision/image` and `/vision/clip`.
#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionCallMeta {
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub cache: Option<String>,
    #[serde(default)]
    pub balance_remaining: Option<String>,
    #[serde(default)]
    pub promo_limit: Option<u64>,
    #[serde(default)]
    pub promo_remaining: Option<u64>,
    #[serde(default)]
    pub promo_reset: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionFeedbackRequest {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub verdict: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicted_match: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionFeedbackResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub request_id: String,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub expected_code: Option<String>,
}
