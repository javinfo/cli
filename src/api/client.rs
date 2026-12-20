use std::path::Path;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use reqwest::multipart::{Form, Part};
use reqwest::{RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::config::Config;

use super::error::ApiError;
use super::types::{ApiErrorBody, MovieResponse, MovieResult, ProfileResponse};
use super::types_analytics::{
    IdolCostarsResponse, IdolOhlcResponse, IdolStatsResponse, IdolTimelineResponse,
    LeaderboardResponse, MarketResponse,
};
use super::types_catalog::{IdolResponse, IdolsRequest, IdolsResponse, QueryRequest, QueryResponse};
use super::types_discover::{
    CalendarResponse, DiscoverRandomResponse, DiscoverStatsResponse, DiscoveryList, DuelResponse,
    ForYouResponse, GenresResponse, SeriesResponse, SimilarResponse, StudiosResponse,
    SuggestResponse, TagsResponse,
};
use super::types_public::{HealthResponse, PublicStatusResponse, StatsResponse};
use super::types_resolve::{
    ResolveBatchRequest, ResolveBatchResponse, ResolveCompareResponse, ResolveProvenanceResponse,
    ResolveResponse, ResolveStreamsResponse,
};
use super::types_vision::{
    VisionCallMeta, VisionClipResponse, VisionFeedbackRequest, VisionFeedbackResponse,
    VisionImageResponse,
};

pub const DEFAULT_BASE_URL: &str = "https://api.javinfo.dev";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const VISION_IMAGE_TIMEOUT: Duration = Duration::from_secs(120);
const VISION_CLIP_TIMEOUT: Duration = Duration::from_secs(180);
const VISION_IMAGE_MAX_BYTES: u64 = 15 * 1024 * 1024;
const VISION_CLIP_MAX_BYTES: u64 = 50 * 1024 * 1024;

/// App attribution (https://docs.javinfo.dev/docs/attribution).
/// `javinfo.dev` is excluded from the rankings, so the repo is the canonical URL.
const APP_REFERER: &str = "https://github.com/javinfo/cli";
const APP_TITLE: &str = "javinfo CLI";
const APP_CATEGORIES: &str = "cli,metadata,streaming";

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

#[derive(Debug, Clone)]
pub struct JavinfoClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
}

#[derive(Debug, Serialize)]
struct MovieRequest<'a> {
    q: &'a str,
    /// Omitted → API default provider waterfall.
    #[serde(skip_serializing_if = "Option::is_none")]
    providers: Option<&'a str>,
}

impl JavinfoClient {
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Result<Self, ApiError> {
        Self::new_with_proxy(base_url, api_key, None)
    }

    /// Unauthenticated client for public endpoints (`/stats`, `/status.json`, `/health`, `/vision/frame/...`).
    pub fn public_only(base_url: impl Into<String>) -> Result<Self, ApiError> {
        Self::new_with_proxy(base_url, "", None)
    }

    pub fn new_with_proxy(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        proxy: Option<&str>,
    ) -> Result<Self, ApiError> {
        let ua = format!("javinfo-cli/{}", env!("CARGO_PKG_VERSION"));
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&ua).expect("user-agent is ascii"),
        );
        headers.insert("HTTP-Referer", HeaderValue::from_static(APP_REFERER));
        headers.insert("x-javinfo-title", HeaderValue::from_static(APP_TITLE));
        headers.insert(
            "x-javinfo-categories",
            HeaderValue::from_static(APP_CATEGORIES),
        );

        let mut builder = reqwest::Client::builder()
            .default_headers(headers)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT);

        if let Some(proxy_url) = proxy.map(str::trim).filter(|s| !s.is_empty()) {
            builder = builder.proxy(reqwest::Proxy::all(proxy_url)?);
        }

        let http = builder.build()?;

        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
        })
    }

    /// Build from env/config (`JAVINFO_API_KEY` → file).
    pub fn from_config() -> color_eyre::Result<Self> {
        Self::from_config_with_proxy(None)
    }

    /// Build from env/config with an optional explicit proxy override.
    pub fn from_config_with_proxy(proxy: Option<&str>) -> color_eyre::Result<Self> {
        let cfg = Config::load()?;
        let key = cfg.resolve_api_key()?;
        let base = cfg.base_url();
        Ok(Self::new_with_proxy(base, key, proxy)?)
    }

    /// Build an unauthenticated client using `base_url` from config without requiring an API key.
    pub fn public_from_config() -> color_eyre::Result<Self> {
        let cfg = Config::load()?;
        Ok(Self::public_only(cfg.base_url())?)
    }

    fn apply_auth(&self, req: RequestBuilder) -> RequestBuilder {
        if self.api_key.is_empty() {
            req
        } else {
            req.header("x-javinfo-key", &self.api_key)
        }
    }

    async fn get_authed<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<T, ApiError> {
        let url = format!("{}{}", self.base_url, path);
        let mut req = self.apply_auth(self.http.get(&url));
        if !params.is_empty() {
            req = req.query(params);
        }
        decode_json(req.send().await?).await
    }

    async fn get_public<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let url = format!("{}{}", self.base_url, path);
        decode_json(self.http.get(&url).send().await?).await
    }

    async fn post_authed<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ApiError> {
        let url = format!("{}{}", self.base_url, path);
        let req = self
            .apply_auth(self.http.post(&url))
            .header("content-type", "application/json")
            .json(body);
        decode_json(req.send().await?).await
    }

    /// `POST /movie`. `providers` is optional (e.g. `"missav"` or `"fanza,missav"`).
    ///
    /// When `None`, the body omits `providers` so the API uses its default waterfall.
    pub async fn movie(
        &self,
        q: &str,
        providers: Option<&str>,
    ) -> Result<MovieResponse, ApiError> {
        let providers = providers.map(str::trim).filter(|s| !s.is_empty());
        self.post_authed("/movie", &MovieRequest { q, providers })
            .await
    }

    /// `GET /profile` — free read of balance, paid status, and RPM cap.
    pub async fn profile(&self) -> Result<ProfileResponse, ApiError> {
        self.get_authed("/profile", &[]).await
    }

    // ── Catalog ──────────────────────────────────────────────────────

    /// `POST /query` — multi-result search and browse-by-filter.
    pub async fn query(&self, req: &QueryRequest) -> Result<QueryResponse, ApiError> {
        self.post_authed("/query", req).await
    }

    /// `GET /random` — random full DMM/FANZA movie results (bare JSON array).
    pub async fn random(&self, num: Option<u32>) -> Result<Vec<MovieResult>, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/random", &params).await
    }

    /// `POST /idols` — search and filter the merged performer index.
    pub async fn idols(&self, req: &IdolsRequest) -> Result<IdolsResponse, ApiError> {
        self.post_authed("/idols", req).await
    }

    /// `GET /idols/{id}` — single performer record.
    pub async fn idol(&self, id: &str) -> Result<IdolResponse, ApiError> {
        let path = format!("/idols/{}", encode_path_segment(id));
        self.get_authed(&path, &[]).await
    }

    // ── Discover ─────────────────────────────────────────────────────

    /// `GET /discover/trending`
    pub async fn discover_trending(
        &self,
        range: Option<u32>,
        num: Option<u32>,
        genre: Option<&str>,
    ) -> Result<DiscoveryList, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "range", range);
        push_opt_u32(&mut params, "num", num);
        push_opt_str(&mut params, "genre", genre);
        self.get_authed("/discover/trending", &params).await
    }

    /// `GET /discover/underrated`
    pub async fn discover_underrated(
        &self,
        min_age_days: Option<u32>,
        num: Option<u32>,
    ) -> Result<DiscoveryList, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "minAgeDays", min_age_days);
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/discover/underrated", &params).await
    }

    /// `GET /discover/suggestion` (canonical route; `/discover/suggest` is an alias in core).
    pub async fn discover_suggest(
        &self,
        q: &str,
        num: Option<u32>,
    ) -> Result<SuggestResponse, ApiError> {
        let mut params = vec![("q", q.to_string())];
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/discover/suggestion", &params).await
    }

    /// `GET /discover/similar`
    pub async fn discover_similar(
        &self,
        q: &str,
        num: Option<u32>,
    ) -> Result<SimilarResponse, ApiError> {
        let mut params = vec![("q", q.to_string())];
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/discover/similar", &params).await
    }

    /// `GET /discover/duel`
    pub async fn discover_duel(
        &self,
        seed: Option<&str>,
        genre: Option<&str>,
        performer: Option<&str>,
    ) -> Result<DuelResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_str(&mut params, "seed", seed);
        push_opt_str(&mut params, "genre", genre);
        push_opt_str(&mut params, "performer", performer);
        self.get_authed("/discover/duel", &params).await
    }

    /// `GET /discover/calendar`
    pub async fn discover_calendar(
        &self,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<CalendarResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_str(&mut params, "from", from);
        push_opt_str(&mut params, "to", to);
        self.get_authed("/discover/calendar", &params).await
    }

    /// `GET /discover/tags`
    pub async fn discover_tags(
        &self,
        range: Option<u32>,
        num: Option<u32>,
    ) -> Result<TagsResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "range", range);
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/discover/tags", &params).await
    }

    /// `GET /discover/studios` — directory when `q` is omitted, studio catalogue when set.
    pub async fn discover_studios(
        &self,
        q: Option<&str>,
        range: Option<u32>,
        num: Option<u32>,
        page: Option<u32>,
    ) -> Result<StudiosResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_str(&mut params, "q", q);
        push_opt_u32(&mut params, "range", range);
        push_opt_u32(&mut params, "num", num);
        push_opt_u32(&mut params, "page", page);
        self.get_authed("/discover/studios", &params).await
    }

    /// `GET /discover/series`
    pub async fn discover_series(
        &self,
        q: &str,
        num: Option<u32>,
        page: Option<u32>,
    ) -> Result<SeriesResponse, ApiError> {
        let mut params = vec![("q", q.to_string())];
        push_opt_u32(&mut params, "num", num);
        push_opt_u32(&mut params, "page", page);
        self.get_authed("/discover/series", &params).await
    }

    /// `GET /discover/genres`
    pub async fn discover_genres(&self, num: Option<u32>) -> Result<GenresResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/discover/genres", &params).await
    }

    /// `GET /discover/random`
    pub async fn discover_random(
        &self,
        genre: Option<&str>,
        performer: Option<&str>,
        studio: Option<&str>,
        censored: Option<&str>,
        num: Option<u32>,
    ) -> Result<DiscoverRandomResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_str(&mut params, "genre", genre);
        push_opt_str(&mut params, "performer", performer);
        push_opt_str(&mut params, "studio", studio);
        push_opt_str(&mut params, "censored", censored);
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/discover/random", &params).await
    }

    /// `GET /discover/for-you`
    pub async fn discover_for_you(
        &self,
        num: Option<u32>,
        lookback: Option<u32>,
    ) -> Result<ForYouResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "num", num);
        push_opt_u32(&mut params, "lookback", lookback);
        self.get_authed("/discover/for-you", &params).await
    }

    /// `GET /discover/stats`
    pub async fn discover_stats(&self) -> Result<DiscoverStatsResponse, ApiError> {
        self.get_authed("/discover/stats", &[]).await
    }

    // ── Analytics ────────────────────────────────────────────────────

    /// `GET /analytics/idols/stats`
    pub async fn analytics_idol_stats(&self, q: &str) -> Result<IdolStatsResponse, ApiError> {
        let params = vec![("q", q.to_string())];
        self.get_authed("/analytics/idols/stats", &params).await
    }

    /// `GET /analytics/idols/ohlc`
    pub async fn analytics_idol_ohlc(
        &self,
        q: &str,
        bucket: Option<&str>,
        limit: Option<u32>,
    ) -> Result<IdolOhlcResponse, ApiError> {
        let mut params = vec![("q", q.to_string())];
        push_opt_str(&mut params, "bucket", bucket);
        push_opt_u32(&mut params, "limit", limit);
        self.get_authed("/analytics/idols/ohlc", &params).await
    }

    /// `GET /analytics/idols/costars`
    pub async fn analytics_idol_costars(
        &self,
        q: &str,
        num: Option<u32>,
    ) -> Result<IdolCostarsResponse, ApiError> {
        let mut params = vec![("q", q.to_string())];
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/analytics/idols/costars", &params).await
    }

    /// `GET /analytics/idols/timeline`
    pub async fn analytics_idol_timeline(
        &self,
        q: &str,
    ) -> Result<IdolTimelineResponse, ApiError> {
        let params = vec![("q", q.to_string())];
        self.get_authed("/analytics/idols/timeline", &params).await
    }

    /// `GET /analytics/leaderboard`
    pub async fn analytics_leaderboard(
        &self,
        range: Option<u32>,
        metric: Option<&str>,
        num: Option<u32>,
    ) -> Result<LeaderboardResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "range", range);
        push_opt_str(&mut params, "metric", metric);
        push_opt_u32(&mut params, "num", num);
        self.get_authed("/analytics/leaderboard", &params).await
    }

    /// `GET /analytics/market`
    pub async fn analytics_market(
        &self,
        weeks: Option<u32>,
        movers: Option<u32>,
    ) -> Result<MarketResponse, ApiError> {
        let mut params = Vec::new();
        push_opt_u32(&mut params, "weeks", weeks);
        push_opt_u32(&mut params, "movers", movers);
        self.get_authed("/analytics/market", &params).await
    }

    // ── Resolve ──────────────────────────────────────────────────────

    /// `GET /resolve`
    pub async fn resolve(
        &self,
        q: &str,
        format: Option<&str>,
    ) -> Result<ResolveResponse, ApiError> {
        let mut params = vec![("q", q.to_string())];
        push_opt_str(&mut params, "format", format);
        self.get_authed("/resolve", &params).await
    }

    /// `POST /resolve/batch`
    pub async fn resolve_batch(
        &self,
        codes: &[String],
    ) -> Result<ResolveBatchResponse, ApiError> {
        self.post_authed(
            "/resolve/batch",
            &ResolveBatchRequest {
                codes: codes.to_vec(),
            },
        )
        .await
    }

    /// `GET /resolve/compare`
    pub async fn resolve_compare(
        &self,
        a: &str,
        b: &str,
    ) -> Result<ResolveCompareResponse, ApiError> {
        let params = vec![("a", a.to_string()), ("b", b.to_string())];
        self.get_authed("/resolve/compare", &params).await
    }

    /// `GET /resolve/provenance`
    pub async fn resolve_provenance(
        &self,
        q: &str,
    ) -> Result<ResolveProvenanceResponse, ApiError> {
        let params = vec![("q", q.to_string())];
        self.get_authed("/resolve/provenance", &params).await
    }

    /// `GET /resolve/streams`
    pub async fn resolve_streams(&self, q: &str) -> Result<ResolveStreamsResponse, ApiError> {
        let params = vec![("q", q.to_string())];
        self.get_authed("/resolve/streams", &params).await
    }

    // ── Vision ───────────────────────────────────────────────────────

    /// `POST /vision/image` — multipart upload (`file` field, <= 15 MiB, 120s timeout).
    pub async fn vision_image(
        &self,
        file_path: &Path,
    ) -> Result<(VisionImageResponse, VisionCallMeta), ApiError> {
        self.vision_upload(
            "/vision/image",
            file_path,
            VISION_IMAGE_MAX_BYTES,
            "upload.jpg",
            VISION_IMAGE_TIMEOUT,
        )
        .await
    }

    /// `POST /vision/clip` — multipart upload (`file` field, <= 50 MiB, 180s timeout).
    pub async fn vision_clip(
        &self,
        file_path: &Path,
    ) -> Result<(VisionClipResponse, VisionCallMeta), ApiError> {
        self.vision_upload(
            "/vision/clip",
            file_path,
            VISION_CLIP_MAX_BYTES,
            "upload.mp4",
            VISION_CLIP_TIMEOUT,
        )
        .await
    }

    /// `GET /vision/frame/{sig}/{exp}/{code}/{file}` — unauthenticated frame thumbnail fetch.
    pub async fn vision_frame(
        &self,
        thumb_url_or_path: &str,
    ) -> Result<(bytes::Bytes, Option<f64>), ApiError> {
        self.vision_frame_inner(thumb_url_or_path, false).await
    }

    /// `GET /vision/frame/{sig}/{exp}/{code}/{file}` enforcing same-origin with `base_url`.
    pub async fn vision_frame_same_origin(
        &self,
        thumb_url_or_path: &str,
    ) -> Result<(bytes::Bytes, Option<f64>), ApiError> {
        self.vision_frame_inner(thumb_url_or_path, true).await
    }

    async fn vision_frame_inner(
        &self,
        thumb_url_or_path: &str,
        require_same_origin: bool,
    ) -> Result<(bytes::Bytes, Option<f64>), ApiError> {
        let url = self.resolve_frame_url(thumb_url_or_path, require_same_origin)?;
        let res = self.http.get(&url).send().await?;
        let status = res.status();
        let retry_after = parse_retry_after(res.headers());
        let timestamp_s = res
            .headers()
            .get("x-frame-timestamp-s")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<f64>().ok());

        if status == StatusCode::OK {
            let body = res.bytes().await.map_err(ApiError::from_decode)?;
            return Ok((body, timestamp_s));
        }

        let body = res.json::<ApiErrorBody>().await.ok();
        Err(ApiError::from_status(status.as_u16(), body, retry_after))
    }

    /// `POST /vision/feedback`
    pub async fn vision_feedback(
        &self,
        req: &VisionFeedbackRequest,
    ) -> Result<VisionFeedbackResponse, ApiError> {
        self.post_authed("/vision/feedback", req).await
    }

    async fn vision_upload<T: DeserializeOwned>(
        &self,
        path: &str,
        file_path: &Path,
        max_bytes: u64,
        fallback_filename: &str,
        timeout: Duration,
    ) -> Result<(T, VisionCallMeta), ApiError> {
        let meta = tokio::fs::metadata(file_path).await.map_err(|e| {
            ApiError::from_status(
                400,
                Some(ApiErrorBody {
                    code: None,
                    message: Some(format!("could not read {}: {e}", file_path.display())),
                    error: None,
                }),
                None,
            )
        })?;
        check_upload_size(meta.len(), max_bytes)?;

        let bytes = tokio::fs::read(file_path).await.map_err(|e| {
            ApiError::from_status(
                400,
                Some(ApiErrorBody {
                    code: None,
                    message: Some(format!("could not read {}: {e}", file_path.display())),
                    error: None,
                }),
                None,
            )
        })?;
        check_upload_size(bytes.len() as u64, max_bytes)?;

        let filename = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_filename)
            .to_string();
        let mime = infer_mime(file_path);
        let part = Part::bytes(bytes)
            .file_name(filename)
            .mime_str(mime)
            .map_err(ApiError::from_reqwest)?;
        let form = Form::new().part("file", part);

        let url = format!("{}{}", self.base_url, path);
        let req = self
            .apply_auth(self.http.post(&url))
            .timeout(timeout)
            .multipart(form);
        let (body, headers) = decode_json_with_headers(req.send().await?).await?;
        Ok((body, parse_vision_meta(&headers)))
    }

    fn resolve_frame_url(
        &self,
        thumb_url_or_path: &str,
        require_same_origin: bool,
    ) -> Result<String, ApiError> {
        let bad = |msg: &str| {
            ApiError::from_status(
                400,
                Some(ApiErrorBody {
                    code: None,
                    message: Some(msg.into()),
                    error: None,
                }),
                None,
            )
        };

        let trimmed = thumb_url_or_path.trim();
        if trimmed.is_empty() || trimmed.contains('\\') {
            return Err(bad("expected a /vision/frame/... path or URL"));
        }

        let base =
            reqwest::Url::parse(&self.base_url).map_err(|_| bad("invalid API base URL"))?;

        let parsed = if trimmed.starts_with('/') {
            if trimmed.starts_with("//") || !trimmed.starts_with("/vision/frame/") {
                return Err(bad("expected a /vision/frame/... path or URL"));
            }
            base.join(trimmed)
                .map_err(|_| bad("expected a /vision/frame/... path or URL"))?
        } else {
            reqwest::Url::parse(trimmed)
                .map_err(|_| bad("expected a /vision/frame/... path or URL"))?
        };

        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(bad("expected an http(s) /vision/frame/... URL"));
        }
        let path = parsed.path();
        if !path.starts_with("/vision/frame/")
            || path.split('/').any(|s| {
                s == ".."
                    || s.eq_ignore_ascii_case("%2e%2e")
                    || s.eq_ignore_ascii_case(".%2e")
                    || s.eq_ignore_ascii_case("%2e.")
            })
        {
            return Err(bad("expected a /vision/frame/... path or URL"));
        }
        if require_same_origin && parsed.origin() != base.origin() {
            return Err(bad("frame URL origin does not match API base URL"));
        }
        Ok(parsed.to_string())
    }

    // ── Public (unauthenticated) ─────────────────────────────────────

    /// `GET /stats` — unauthenticated per-provider document counts.
    pub async fn stats(&self) -> Result<StatsResponse, ApiError> {
        self.get_public("/stats").await
    }

    /// `GET /status.json` — unauthenticated index reachability and counts.
    pub async fn public_status(&self) -> Result<PublicStatusResponse, ApiError> {
        self.get_public("/status.json").await
    }

    /// `GET /health` — unauthenticated liveness check.
    #[allow(dead_code)]
    pub async fn health(&self) -> Result<HealthResponse, ApiError> {
        self.get_public("/health").await
    }
}

fn push_opt_str(params: &mut Vec<(&'static str, String)>, key: &'static str, val: Option<&str>) {
    if let Some(s) = val.map(str::trim).filter(|s| !s.is_empty()) {
        params.push((key, s.to_string()));
    }
}

fn push_opt_u32(params: &mut Vec<(&'static str, String)>, key: &'static str, val: Option<u32>) {
    if let Some(v) = val {
        params.push((key, v.to_string()));
    }
}

fn encode_path_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for &b in seg.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX_UPPER[(b >> 4) as usize] as char);
            out.push(HEX_UPPER[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn check_upload_size(len: u64, max_bytes: u64) -> Result<(), ApiError> {
    if len == 0 {
        return Err(ApiError::from_status(
            400,
            Some(ApiErrorBody {
                code: None,
                message: Some("uploaded file is empty".into()),
                error: None,
            }),
            None,
        ));
    }
    if len > max_bytes {
        let max_mib = max_bytes / (1024 * 1024);
        return Err(ApiError::from_status(
            413,
            Some(ApiErrorBody {
                code: None,
                message: Some(format!("file is {len} bytes (limit is {max_mib} MiB)")),
                error: None,
            }),
            None,
        ));
    }
    Ok(())
}

fn infer_mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("avif") => "image/avif",
        Some("heic") => "image/heic",
        Some("heif") => "image/heif",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        Some("avi") => "video/x-msvideo",
        Some("ts" | "mts" | "m2ts") => "video/mp2t",
        _ => "application/octet-stream",
    }
}

fn parse_retry_after(headers: &HeaderMap) -> Option<u64> {
    headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
}

fn parse_header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_vision_meta(headers: &HeaderMap) -> VisionCallMeta {
    VisionCallMeta {
        request_id: parse_header_str(headers, "x-request-id"),
        cache: parse_header_str(headers, "x-cache"),
        balance_remaining: parse_header_str(headers, "x-balance-remaining"),
        promo_limit: parse_header_str(headers, "x-promo-limit").and_then(|s| s.parse().ok()),
        promo_remaining: parse_header_str(headers, "x-promo-remaining")
            .and_then(|s| s.parse().ok()),
        promo_reset: parse_header_str(headers, "x-promo-reset"),
    }
}

async fn decode_json<T: DeserializeOwned>(res: reqwest::Response) -> Result<T, ApiError> {
    decode_json_with_headers(res).await.map(|(body, _)| body)
}

async fn decode_json_with_headers<T: DeserializeOwned>(
    res: reqwest::Response,
) -> Result<(T, HeaderMap), ApiError> {
    let status = res.status();
    let headers = res.headers().clone();
    let retry_after = parse_retry_after(&headers);

    if status == StatusCode::OK {
        let body = res.json::<T>().await.map_err(ApiError::from_decode)?;
        return Ok((body, headers));
    }

    let body = res.json::<ApiErrorBody>().await.ok();
    Err(ApiError::from_status(status.as_u16(), body, retry_after))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::{SystemTime, UNIX_EPOCH};

    use axum::body::Bytes;
    use axum::extract::{Path as AxumPath, Query};
    use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::{json, Value};
    use tokio::net::TcpListener;

    use super::*;
    use crate::api::types_catalog::{IdolFilter, QueryFilter};

    async fn spawn_mock(app: Router) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    fn temp_file(name: &str, contents: &[u8]) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("javinfo-test-{nanos}-{name}"));
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[tokio::test]
    async fn catalog_endpoints_round_trip() {
        let app = Router::new()
            .route(
                "/query",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers.get("x-javinfo-key").unwrap(), "jvi_test");
                    assert_eq!(body["q"], "SSIS");
                    assert_eq!(body["providers"], json!(["fanza", "dmm"]));
                    assert_eq!(body["filter"]["runtimeMin"].as_f64(), Some(60.0));
                    Json(json!({
                        "q": "SSIS",
                        "source": "fanza",
                        "count": 1,
                        "total": 42,
                        "results": [{
                            "id": "ssis001",
                            "dvdId": "SSIS-001",
                            "title": "Sample",
                            "cover": "https://img.test/c.jpg",
                            "releaseDate": "2024-01-02",
                            "extra": {
                                "maker": "S1",
                                "type": "censored",
                                "rating": 8.5,
                                "categories": ["Solo"]
                            }
                        }]
                    }))
                }),
            )
            .route(
                "/random",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(q.get("num").map(String::as_str), Some("2"));
                    Json(json!([
                        { "dvdId": "SSIS-001", "titleEn": "One", "extra": {} },
                        { "dvdId": "SSIS-002", "titleEn": "Two", "extra": {} }
                    ]))
                }),
            )
            .route(
                "/idols",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(body["filter"]["cup"], "G");
                    assert_eq!(body["filter"]["heightMin"].as_f64(), Some(160.0));
                    Json(json!({
                        "q": "",
                        "source": "idols",
                        "count": 1,
                        "total": 10,
                        "results": [{
                            "id": "dmm-1005467",
                            "name": "Example Idol",
                            "nameJa": "例",
                            "image": null,
                            "tags": ["Tag"],
                            "pageUrl": null
                        }]
                    }))
                }),
            )
            .route(
                "/idols/{id}",
                get(|AxumPath(id): AxumPath<String>| async move {
                    assert_eq!(id, "dmm/100 5467");
                    Json(json!({
                        "q": id,
                        "source": "idols",
                        "result": {
                            "id": "dmm-1005467",
                            "name": "Example Idol",
                            "age": 24,
                            "heightCm": 162,
                            "sources": ["dmm"],
                            "ids": { "javdatabase": null, "dmm": 1005467 }
                        }
                    }))
                }),
            );

        let base = spawn_mock(app).await;
        let client = JavinfoClient::new(&base, "jvi_test").unwrap();

        let qr = client
            .query(&QueryRequest {
                q: "SSIS".into(),
                providers: Some(vec!["fanza".into(), "dmm".into()]),
                filter: Some(QueryFilter {
                    runtime_min: Some(60.0),
                    ..Default::default()
                }),
                num: Some(10),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(qr.count, 1);
        assert_eq!(qr.total, Some(42));
        let extra = qr.results[0].extra.as_ref().unwrap();
        assert_eq!(extra.item_type.as_deref(), Some("censored"));
        assert_eq!(extra.rating, Some(8.5));

        let rnd = client.random(Some(2)).await.unwrap();
        assert_eq!(rnd.len(), 2);
        assert_eq!(rnd[1].dvd_id.as_deref(), Some("SSIS-002"));

        let idols = client
            .idols(&IdolsRequest {
                filter: Some(IdolFilter {
                    cup: Some("G".into()),
                    height_min: Some(160.0),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(idols.results[0].id, "dmm-1005467");

        let idol = client.idol("dmm/100 5467").await.unwrap();
        assert_eq!(idol.result.ids.dmm, Some(1005467));
    }

    #[tokio::test]
    async fn discover_endpoints_and_studios_tagged_union() {
        let meta = json!({ "sources": ["fanza"], "scanned": 10, "latencyMs": 5 });
        let card = json!({ "code": "SSIS-001", "title": "Sample", "source": "fanza" });
        let app = Router::new()
            .route(
                "/discover/trending",
                get(move |Query(q): Query<HashMap<String, String>>| {
                    let meta = meta.clone();
                    let card = card.clone();
                    async move {
                        assert_eq!(q.get("range").map(String::as_str), Some("7"));
                        assert_eq!(q.get("genre").map(String::as_str), Some("Solo"));
                        Json(json!({ "source": "discover:trending", "count": 1, "results": [card], "meta": meta }))
                    }
                }),
            )
            .route(
                "/discover/underrated",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(q.get("minAgeDays").map(String::as_str), Some("180"));
                    Json(json!({ "source": "discover:underrated", "count": 0, "results": [], "meta": {} }))
                }),
            )
            .route(
                "/discover/suggestion",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(q.get("q").map(String::as_str), Some("ssis"));
                    Json(json!({ "q": "ssis", "count": 1, "results": [{ "kind": "code", "value": "SSIS-001", "label": "SSIS-001", "extra": "Sample" }] }))
                }),
            )
            .route(
                "/discover/similar",
                get(|| async {
                    Json(json!({
                        "source": "discover:similar",
                        "count": 1,
                        "results": [{ "code": "SSIS-002" }],
                        "seed": { "code": "SSIS-001" },
                        "scores": [{ "code": "SSIS-002", "score": 0.91 }],
                        "meta": {}
                    }))
                }),
            )
            .route(
                "/discover/duel",
                get(|| async {
                    Json(json!({ "seed": "2026-12-20", "a": { "code": "A-1" }, "b": { "code": "B-2" } }))
                }),
            )
            .route(
                "/discover/calendar",
                get(|| async {
                    Json(json!({
                        "from": "2026-12-01",
                        "to": "2026-12-02",
                        "through": "2026-12-02",
                        "truncated": false,
                        "count": 1,
                        "days": [{ "date": "2026-12-01", "count": 1, "releases": [{ "code": "SSIS-001" }] }],
                        "meta": {}
                    }))
                }),
            )
            .route(
                "/discover/tags",
                get(|| async {
                    Json(json!({ "source": "discover:tags", "count": 1, "results": [{ "tag": "Solo", "count": 100 }], "meta": {} }))
                }),
            )
            .route(
                "/discover/studios",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    if let Some(studio) = q.get("q") {
                        Json(json!({
                            "kind": "catalogue",
                            "source": "discover:studio",
                            "studio": studio,
                            "total": 99,
                            "count": 1,
                            "results": [{ "code": "SSIS-001" }],
                            "meta": {}
                        }))
                    } else {
                        Json(json!({
                            "kind": "directory",
                            "source": "discover:studios",
                            "count": 1,
                            "results": [{ "studio": "S1", "count": 1200 }],
                            "meta": {}
                        }))
                    }
                }),
            )
            .route(
                "/discover/series",
                get(|| async {
                    Json(json!({ "source": "discover:series", "series": "Best", "total": 5, "count": 0, "results": [], "meta": {} }))
                }),
            )
            .route(
                "/discover/genres",
                get(|| async {
                    Json(json!({ "source": "discover:genres", "count": 1, "results": [{ "genre": "Drama", "count": 500 }], "meta": {} }))
                }),
            )
            .route(
                "/discover/random",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(q.get("censored").map(String::as_str), Some("uncensored"));
                    Json(json!({ "count": 1, "results": [{ "code": "070321_001" }] }))
                }),
            )
            .route(
                "/discover/for-you",
                get(|| async {
                    Json(json!({
                        "source": "discover:for-you",
                        "count": 0,
                        "results": [],
                        "basis": { "queries": ["SSIS-001"], "tags": ["Solo"], "fallback": false },
                        "meta": {}
                    }))
                }),
            )
            .route(
                "/discover/stats",
                get(|| async {
                    Json(json!({ "total": 1000, "sources": { "fanza": 700, "dti": 300 }, "asOf": "2026-12-20T00:00:00Z" }))
                }),
            );

        let base = spawn_mock(app).await;
        let client = JavinfoClient::new(&base, "jvi_test").unwrap();

        assert_eq!(
            client
                .discover_trending(Some(7), Some(5), Some("Solo"))
                .await
                .unwrap()
                .count,
            1
        );
        assert_eq!(
            client
                .discover_underrated(Some(180), Some(10))
                .await
                .unwrap()
                .source,
            "discover:underrated"
        );
        assert_eq!(
            client.discover_suggest("ssis", Some(5)).await.unwrap().results[0].value,
            "SSIS-001"
        );
        assert_eq!(
            client.discover_similar("SSIS-001", Some(5)).await.unwrap().scores[0].score,
            0.91
        );
        assert_eq!(
            client.discover_duel(Some("2026-12-20"), None, None).await.unwrap().a.unwrap().code,
            "A-1"
        );
        assert_eq!(
            client
                .discover_calendar(Some("2026-12-01"), Some("2026-12-02"))
                .await
                .unwrap()
                .days
                .len(),
            1
        );
        assert_eq!(
            client.discover_tags(Some(30), Some(10)).await.unwrap().results[0].tag,
            "Solo"
        );

        match client.discover_studios(None, Some(365), Some(10), None).await.unwrap() {
            StudiosResponse::Directory { results, .. } => assert_eq!(results[0].studio, "S1"),
            other => panic!("expected Directory, got {other:?}"),
        }
        match client.discover_studios(Some("S1"), None, Some(10), Some(1)).await.unwrap() {
            StudiosResponse::Catalogue { studio, total, .. } => {
                assert_eq!(studio, "S1");
                assert_eq!(total, 99);
            }
            other => panic!("expected Catalogue, got {other:?}"),
        }

        assert_eq!(client.discover_series("Best", None, None).await.unwrap().total, 5);
        assert_eq!(client.discover_genres(None).await.unwrap().results[0].genre, "Drama");
        assert_eq!(
            client
                .discover_random(None, None, None, Some("uncensored"), Some(1))
                .await
                .unwrap()
                .results[0]
                .code,
            "070321_001"
        );
        assert!(!client.discover_for_you(Some(10), Some(20)).await.unwrap().basis.fallback);
        assert_eq!(client.discover_stats().await.unwrap().total, 1000);
    }

    #[tokio::test]
    async fn analytics_and_resolve_endpoints() {
        let app = Router::new()
            .route(
                "/analytics/idols/stats",
                get(|| async {
                    Json(json!({
                        "idol": { "id": "dmm-1", "name": "A" },
                        "works": 50,
                        "worksBySource": { "fanza": 50 },
                        "releasesLast90": 4,
                        "ratedTitles": 10,
                        "studioCount": 3,
                        "topGenres": [{ "genre": "Solo", "count": 40 }],
                        "topStudios": [{ "studio": "S1", "count": 30 }],
                        "starPower": 0.725,
                        "starPower100": 73,
                        "asOf": "2026-12-20T00:00:00Z"
                    }))
                }),
            )
            .route(
                "/analytics/idols/ohlc",
                get(|| async {
                    Json(json!({
                        "id": "dmm-1",
                        "metric": "cumulative_releases",
                        "source": "catalogue",
                        "bucket": "week",
                        "candles": [{ "t": "2026-12-01", "o": 1.0, "h": 2.0, "l": 1.0, "c": 2.0, "v": 1.0 }],
                        "changePct": 100.0,
                        "ema": [2.0],
                        "totalReleases": 2,
                        "truncated": false,
                        "asOf": "2026-12-20T00:00:00Z"
                    }))
                }),
            )
            .route(
                "/analytics/idols/costars",
                get(|| async {
                    Json(json!({ "id": "dmm-1", "count": 1, "results": [{ "name": "B", "sharedTitles": 3 }], "asOf": "2026-12-20T00:00:00Z" }))
                }),
            )
            .route(
                "/analytics/idols/timeline",
                get(|| async {
                    Json(json!({
                        "id": "dmm-1",
                        "debut": "2022-01-01",
                        "latest": "2026-12-01",
                        "peakMonth": "2024-05",
                        "longestGapDays": 60,
                        "months": [{ "month": "2024-05", "releases": 4 }],
                        "truncated": false,
                        "asOf": "2026-12-20T00:00:00Z"
                    }))
                }),
            )
            .route(
                "/analytics/leaderboard",
                get(|| async {
                    Json(json!({
                        "metric": "releases",
                        "range": 90,
                        "count": 1,
                        "truncated": false,
                        "results": [{ "name": "A", "releases": 12, "studios": 2, "score": 1.0 }],
                        "asOf": "2026-12-20T00:00:00Z"
                    }))
                }),
            )
            .route(
                "/analytics/market",
                get(|| async {
                    Json(json!({
                        "weeks": 12,
                        "volume": [{ "week": "2026-12-01", "releases": 120 }],
                        "totalReleases": 120,
                        "changePct": 5.2,
                        "truncated": false,
                        "genres": {
                            "gainers": [{ "genre": "Solo", "changePct": 12.5, "current": 90, "previous": 80 }],
                            "losers": []
                        },
                        "asOf": "2026-12-20T00:00:00Z"
                    }))
                }),
            )
            .route(
                "/resolve",
                get(|| async {
                    Json(json!({
                        "input": "ssis001",
                        "code": "SSIS-001",
                        "shareSlug": "abc",
                        "found": true,
                        "variants": ["SSIS-001"],
                        "contentIdGuess": "ssis001",
                        "sources": ["fanza"],
                        "link": "/movie?q=SSIS-001",
                        "card": { "format": "png", "mime": "image/png", "dataUri": "data:image/png;base64,AA==" }
                    }))
                }),
            )
            .route(
                "/resolve/batch",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(body["codes"], json!(["SSIS-001"]));
                    Json(json!({ "count": 1, "found": 1, "results": [{ "input": "SSIS-001", "code": "SSIS-001", "found": true }] }))
                }),
            )
            .route(
                "/resolve/compare",
                get(|| async {
                    Json(json!({
                        "a": { "code": "SSIS-001", "found": true },
                        "b": { "code": "SSIS-002", "found": true },
                        "shared": { "actresses": ["A"], "categories": ["Solo"], "maker": "S1" },
                        "similarity": 0.77
                    }))
                }),
            )
            .route(
                "/resolve/provenance",
                get(|| async {
                    Json(json!({
                        "code": "SSIS-001",
                        "found": true,
                        "sources": ["fanza"],
                        "fields": {
                            "title": {
                                "value": "Sample",
                                "source": "fanza",
                                "confidence": 1.0,
                                "candidates": [{ "source": "fanza", "value": "Sample" }]
                            }
                        },
                        "data": { "title": "Sample" }
                    }))
                }),
            )
            .route(
                "/resolve/streams",
                get(|| async {
                    Json(json!({
                        "code": "SSIS-001",
                        "found": true,
                        "playback": "hls",
                        "availability": { "magnets": 2, "stream": true, "sample": true, "trailer": false, "gallery": 10, "subtitles": ["en"], "uncensored": false, "score": 0.9 },
                        "streams": { "master": "https://surrit.com/x/playlist.m3u8", "variants": [] },
                        "sampleUrl": null,
                        "galleryCount": 10,
                        "sources": ["missav"]
                    }))
                }),
            );

        let base = spawn_mock(app).await;
        let client = JavinfoClient::new(&base, "jvi_test").unwrap();

        assert_eq!(client.analytics_idol_stats("dmm-1").await.unwrap().star_power100, 73);
        assert_eq!(client.analytics_idol_ohlc("dmm-1", Some("week"), Some(10)).await.unwrap().candles.len(), 1);
        assert_eq!(client.analytics_idol_costars("dmm-1", Some(5)).await.unwrap().results[0].shared_titles, 3);
        assert_eq!(client.analytics_idol_timeline("dmm-1").await.unwrap().peak_month.as_deref(), Some("2024-05"));
        assert_eq!(client.analytics_leaderboard(Some(90), Some("releases"), Some(5)).await.unwrap().results[0].releases, 12);
        assert_eq!(client.analytics_market(Some(12), Some(5)).await.unwrap().genres.gainers[0].genre, "Solo");

        let r = client.resolve("ssis001", Some("png")).await.unwrap();
        assert_eq!(r.core.code, "SSIS-001");
        assert!(r.card.unwrap().data_uri.starts_with("data:image/png;base64,"));
        assert_eq!(client.resolve_batch(&["SSIS-001".into()]).await.unwrap().found, 1);
        assert_eq!(client.resolve_compare("SSIS-001", "SSIS-002").await.unwrap().similarity, 0.77);
        assert_eq!(client.resolve_provenance("SSIS-001").await.unwrap().fields["title"].source, "fanza");
        assert_eq!(client.resolve_streams("SSIS-001").await.unwrap().playback, "hls");
    }

    #[tokio::test]
    async fn vision_upload_headers_frame_feedback_and_public_endpoints() {
        let app = Router::new()
            .route(
                "/vision/image",
                post(|headers: HeaderMap, body: Bytes| async move {
                    assert_eq!(headers.get("x-javinfo-key").unwrap(), "jvi_test");
                    let ct = headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap();
                    assert!(ct.starts_with("multipart/form-data"), "{ct}");
                    let raw = String::from_utf8_lossy(&body);
                    assert!(raw.contains("name=\"file\""), "{raw}");
                    assert!(raw.contains("filename=\"") && raw.contains("-shot.png\""), "{raw}");
                    assert!(raw.contains("image/png"), "{raw}");

                    let mut resp = Json(json!({
                        "match": "SSIS-001",
                        "confidence": 0.94,
                        "timestampS": 120.5,
                        "movie": { "code": "SSIS-001", "title": "Sample", "actresses": ["A"] },
                        "matchedFrames": [{ "timestampS": 120.5, "score": 0.94, "thumbUrl": "/vision/frame/sig/999/SSIS-001/120.webp" }],
                        "candidates": [{
                            "code": "SSIS-001",
                            "score": 0.94,
                            "matchedFrames": [{ "timestampS": 120.5, "score": 0.94, "thumbUrl": "/vision/frame/sig/999/SSIS-001/120.webp" }]
                        }]
                    }))
                    .into_response();
                    let h = resp.headers_mut();
                    h.insert("x-request-id", HeaderValue::from_static("req-123"));
                    h.insert("x-cache", HeaderValue::from_static("MISS"));
                    h.insert("x-balance-remaining", HeaderValue::from_static("1.2500"));
                    h.insert("x-promo-limit", HeaderValue::from_static("10"));
                    h.insert("x-promo-remaining", HeaderValue::from_static("9"));
                    h.insert("x-promo-reset", HeaderValue::from_static("2026-12-21T00:00:00Z"));
                    resp
                }),
            )
            .route(
                "/vision/clip",
                post(|headers: HeaderMap, body: Bytes| async move {
                    assert_eq!(headers.get("x-javinfo-key").unwrap(), "jvi_test");
                    let raw = String::from_utf8_lossy(&body);
                    assert!(raw.contains("name=\"file\""), "{raw}");
                    assert!(raw.contains("filename=\"") && raw.contains("-clip.mp4\""), "{raw}");
                    assert!(raw.contains("video/mp4"), "{raw}");
                    let mut resp = Json(json!({
                        "match": "SSIS-002",
                        "confidence": 0.88,
                        "timestampS": 42.0,
                        "movie": null,
                        "candidates": [{ "code": "SSIS-002", "score": 0.88 }]
                    }))
                    .into_response();
                    resp.headers_mut()
                        .insert("x-request-id", HeaderValue::from_static("req-clip"));
                    resp
                }),
            )
            .route(
                "/vision/frame/{sig}/{exp}/{code}/{file}",
                get(|headers: HeaderMap| async move {
                    assert!(headers.get("x-javinfo-key").is_none());
                    let mut resp = (StatusCode::OK, vec![0x52u8, 0x49, 0x46, 0x46]).into_response();
                    resp.headers_mut()
                        .insert("x-frame-timestamp-s", HeaderValue::from_static("120.5"));
                    resp
                }),
            )
            .route(
                "/vision/feedback",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(body["requestId"], "req-123");
                    assert_eq!(body["verdict"], "correct");
                    Json(json!({
                        "ok": true,
                        "id": "fb-1",
                        "requestId": "req-123",
                        "verdict": "correct",
                        "expectedCode": null
                    }))
                }),
            )
            .route(
                "/stats",
                get(|headers: HeaderMap| async move {
                    assert!(headers.get("x-javinfo-key").is_none());
                    Json(json!({ "fanza": 100, "dmm": 50, "dti": 25 }))
                }),
            )
            .route(
                "/status.json",
                get(|headers: HeaderMap| async move {
                    assert!(headers.get("x-javinfo-key").is_none());
                    Json(json!({
                        "status": "ok",
                        "sources": { "fanza": { "ok": true, "documents": 150 } },
                        "latencyMs": 12,
                        "time": "2026-12-20T00:00:00Z"
                    }))
                }),
            )
            .route(
                "/health",
                get(|headers: HeaderMap| async move {
                    assert!(headers.get("x-javinfo-key").is_none());
                    Json(json!({ "status": "ok" }))
                }),
            )
            .route(
                "/error-hono",
                get(|| async {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({ "error": "not configured" })),
                    )
                }),
            );

        let base = spawn_mock(app).await;
        let client = JavinfoClient::new(&base, "jvi_test").unwrap();
        let pub_client = JavinfoClient::public_only(&base).unwrap();

        let img_path = temp_file("shot.png", b"\x89PNG\r\n\x1a\nfake");
        let (img, meta) = client.vision_image(&img_path).await.unwrap();
        std::fs::remove_file(&img_path).ok();
        assert_eq!(img.matched_code.as_deref(), Some("SSIS-001"));
        assert_eq!(meta.request_id.as_deref(), Some("req-123"));
        assert_eq!(meta.cache.as_deref(), Some("MISS"));
        assert_eq!(meta.balance_remaining.as_deref(), Some("1.2500"));
        assert_eq!(meta.promo_limit, Some(10));
        assert_eq!(meta.promo_remaining, Some(9));
        assert_eq!(meta.promo_reset.as_deref(), Some("2026-12-21T00:00:00Z"));

        let clip_path = temp_file("clip.mp4", b"fake-mp4-bytes");
        let (clip, clip_meta) = client.vision_clip(&clip_path).await.unwrap();
        std::fs::remove_file(&clip_path).ok();
        assert_eq!(clip.matched_code.as_deref(), Some("SSIS-002"));
        assert_eq!(clip_meta.request_id.as_deref(), Some("req-clip"));

        // Relative path and absolute URL both work without sending x-javinfo-key.
        let (bytes, ts) = client
            .vision_frame("/vision/frame/sig/999/SSIS-001/120.webp")
            .await
            .unwrap();
        assert_eq!(&bytes[..], b"RIFF");
        assert_eq!(ts, Some(120.5));
        let (bytes2, _) = client
            .vision_frame(&format!("{base}/vision/frame/sig/999/SSIS-001/120.webp"))
            .await
            .unwrap();
        assert_eq!(&bytes2[..], b"RIFF");

        let fb = client
            .vision_feedback(&VisionFeedbackRequest {
                request_id: "req-123".into(),
                verdict: "correct".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(fb.ok);
        assert_eq!(fb.id, "fb-1");

        // Oversized image rejected client-side before upload.
        let oversized = temp_file("big.jpg", b"x");
        std::fs::File::options()
            .write(true)
            .open(&oversized)
            .unwrap()
            .set_len(VISION_IMAGE_MAX_BYTES + 1)
            .unwrap();
        let err = client.vision_image(&oversized).await.unwrap_err();
        std::fs::remove_file(&oversized).ok();
        assert!(err.to_string().contains("upload limit"), "{err}");

        // Public endpoints do not send x-javinfo-key even with public_only client.
        assert_eq!(pub_client.stats().await.unwrap()["dti"], 25);
        assert_eq!(pub_client.public_status().await.unwrap().status, "ok");
        assert_eq!(pub_client.health().await.unwrap().status, "ok");

        // Hono `{ "error": "..." }` payload parses through ApiError.
        let err = pub_client.get_public::<Value>("/error-hono").await.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("service unavailable"), "{msg}");
        assert!(msg.contains("not configured"), "{msg}");
    }

    #[test]
    fn resolve_frame_url_rejects_traversal_and_cross_origin() {
        let client = JavinfoClient::public_only("https://api.javinfo.dev").unwrap();

        assert_eq!(
            client
                .resolve_frame_url("/vision/frame/sig/1/CODE/1.webp", true)
                .unwrap(),
            "https://api.javinfo.dev/vision/frame/sig/1/CODE/1.webp"
        );
        assert_eq!(
            client
                .resolve_frame_url("https://api.javinfo.dev/vision/frame/sig/1/CODE/1.webp", true)
                .unwrap(),
            "https://api.javinfo.dev/vision/frame/sig/1/CODE/1.webp"
        );

        for bad in [
            "/vision/frame/../../profile",
            "/vision/frame/%2e%2e/%2e%2e/profile",
            "http://169.254.169.254/vision/frame/../../latest/meta-data/",
            "//evil.example/vision/frame/sig/1/CODE/1.webp",
            "file:///vision/frame/sig/1/CODE/1.webp",
            "https://api.javinfo.dev/vision/frame/..\\..\\profile",
        ] {
            assert!(
                client.resolve_frame_url(bad, false).is_err(),
                "should reject {bad} (non-same-origin)"
            );
            assert!(
                client.resolve_frame_url(bad, true).is_err(),
                "should reject {bad} (same-origin)"
            );
        }

        let cross_origin = "http://evil.example/vision/frame/sig/1/CODE/1.webp";
        assert!(client.resolve_frame_url(cross_origin, true).is_err());
        assert!(
            client
                .resolve_frame_url(
                    "https://api.javinfo.dev@evil.example/vision/frame/sig/1/CODE/1.webp",
                    true
                )
                .is_err()
        );
    }
}
