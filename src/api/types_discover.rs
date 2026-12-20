//! Types for `/discover/*` endpoints.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieCard {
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
    pub label: Option<String>,
    #[serde(default)]
    pub series: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub actresses: Vec<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryMeta {
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub scanned: u64,
    #[serde(default)]
    pub latency_ms: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryList {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<MovieCard>,
    #[serde(default)]
    pub meta: DiscoveryMeta,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestItem {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub extra: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestResponse {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<SuggestItem>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarScore {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub score: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarResponse {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<MovieCard>,
    #[serde(default)]
    pub seed: Option<MovieCard>,
    #[serde(default)]
    pub scores: Vec<SimilarScore>,
    #[serde(default)]
    pub meta: DiscoveryMeta,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuelResponse {
    #[serde(default)]
    pub seed: String,
    #[serde(default)]
    pub a: Option<MovieCard>,
    #[serde(default)]
    pub b: Option<MovieCard>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarDay {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub releases: Vec<MovieCard>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarResponse {
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub through: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub days: Vec<CalendarDay>,
    #[serde(default)]
    pub meta: DiscoveryMeta,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagCount {
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub count: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagsResponse {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<TagCount>,
    #[serde(default)]
    pub meta: DiscoveryMeta,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioCount {
    #[serde(default)]
    pub studio: String,
    #[serde(default)]
    pub count: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum StudiosResponse {
    Directory {
        #[serde(default)]
        source: String,
        #[serde(default)]
        count: u64,
        #[serde(default)]
        results: Vec<StudioCount>,
        #[serde(default)]
        meta: DiscoveryMeta,
    },
    Catalogue {
        #[serde(default)]
        source: String,
        #[serde(default)]
        studio: String,
        #[serde(default)]
        total: u64,
        #[serde(default)]
        count: u64,
        #[serde(default)]
        results: Vec<MovieCard>,
        #[serde(default)]
        meta: DiscoveryMeta,
    },
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesResponse {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub series: String,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<MovieCard>,
    #[serde(default)]
    pub meta: DiscoveryMeta,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreCount {
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub count: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenresResponse {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<GenreCount>,
    #[serde(default)]
    pub meta: DiscoveryMeta,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverRandomResponse {
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<MovieCard>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForYouBasis {
    #[serde(default)]
    pub queries: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub fallback: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForYouResponse {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<MovieCard>,
    #[serde(default)]
    pub basis: ForYouBasis,
    #[serde(default)]
    pub meta: DiscoveryMeta,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverStatsResponse {
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub sources: BTreeMap<String, u64>,
    #[serde(default)]
    pub as_of: String,
}
