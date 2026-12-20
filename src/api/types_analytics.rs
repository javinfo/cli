//! Types for `/analytics/*` endpoints.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsIdolDoc {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub name_ja: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub age: Option<f64>,
    #[serde(default)]
    pub height_cm: Option<f64>,
    #[serde(default)]
    pub cup: Option<String>,
    #[serde(default)]
    pub debut: Option<String>,
    #[serde(default)]
    pub birthplace: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreCountPair {
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub count: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioCountPair {
    #[serde(default)]
    pub studio: String,
    #[serde(default)]
    pub count: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdolStatsResponse {
    #[serde(default)]
    pub idol: AnalyticsIdolDoc,
    #[serde(default)]
    pub works: u64,
    #[serde(default)]
    pub works_by_source: BTreeMap<String, u64>,
    #[serde(default)]
    pub first_release: Option<String>,
    #[serde(default)]
    pub last_release: Option<String>,
    #[serde(default)]
    pub releases_last90: u64,
    #[serde(default)]
    pub avg_rating: Option<f64>,
    #[serde(default)]
    pub rated_titles: u64,
    #[serde(default)]
    pub studio_count: u64,
    #[serde(default)]
    pub top_genres: Vec<GenreCountPair>,
    #[serde(default)]
    pub top_studios: Vec<StudioCountPair>,
    #[serde(default)]
    pub cadence_days: Option<f64>,
    #[serde(default)]
    pub star_power: f64,
    #[serde(default)]
    pub star_power100: u64,
    #[serde(default)]
    pub as_of: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OhlcCandle {
    #[serde(default)]
    pub t: String,
    #[serde(default)]
    pub o: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default)]
    pub l: f64,
    #[serde(default)]
    pub c: f64,
    #[serde(default)]
    pub v: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdolOhlcResponse {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub metric: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub candles: Vec<OhlcCandle>,
    #[serde(default)]
    pub change_pct: f64,
    #[serde(default)]
    pub ema: Vec<f64>,
    #[serde(default)]
    pub total_releases: u64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub as_of: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostarEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub shared_titles: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdolCostarsResponse {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub results: Vec<CostarEntry>,
    #[serde(default)]
    pub as_of: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineMonth {
    #[serde(default)]
    pub month: String,
    #[serde(default)]
    pub releases: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdolTimelineResponse {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub debut: Option<String>,
    #[serde(default)]
    pub latest: Option<String>,
    #[serde(default)]
    pub peak_month: Option<String>,
    #[serde(default)]
    pub longest_gap_days: Option<f64>,
    #[serde(default)]
    pub months: Vec<TimelineMonth>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub as_of: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaderboardEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub name_ja: Option<String>,
    #[serde(default)]
    pub releases: u64,
    #[serde(default)]
    pub avg_rating: Option<f64>,
    #[serde(default)]
    pub studios: u64,
    #[serde(default)]
    pub last_release: Option<String>,
    #[serde(default)]
    pub score: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaderboardResponse {
    #[serde(default)]
    pub metric: String,
    #[serde(default)]
    pub range: u64,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub results: Vec<LeaderboardEntry>,
    #[serde(default)]
    pub as_of: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketVolumeWeek {
    #[serde(default)]
    pub week: String,
    #[serde(default)]
    pub releases: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreMover {
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub change_pct: f64,
    #[serde(default)]
    pub current: u64,
    #[serde(default)]
    pub previous: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketGenres {
    #[serde(default)]
    pub gainers: Vec<GenreMover>,
    #[serde(default)]
    pub losers: Vec<GenreMover>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketResponse {
    #[serde(default)]
    pub weeks: u64,
    #[serde(default)]
    pub volume: Vec<MarketVolumeWeek>,
    #[serde(default)]
    pub total_releases: u64,
    #[serde(default)]
    pub change_pct: f64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub genres: MarketGenres,
    #[serde(default)]
    pub as_of: String,
}
