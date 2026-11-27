use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::config::Config;

use super::error::ApiError;
use super::types::{ApiErrorBody, MovieResponse, ProfileResponse};

pub const DEFAULT_BASE_URL: &str = "https://api.javinfo.dev";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// App attribution (https://docs.javinfo.dev/docs/attribution).
/// `javinfo.dev` is excluded from the rankings, so the repo is the canonical URL.
const APP_REFERER: &str = "https://github.com/javinfo/cli";
const APP_TITLE: &str = "javinfo CLI";
const APP_CATEGORIES: &str = "cli,metadata,streaming";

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

    /// `POST /movie`. `providers` is optional (e.g. `"missav"` or `"fanza,missav"`).
    ///
    /// When `None`, the body omits `providers` so the API uses its default waterfall.
    pub async fn movie(
        &self,
        q: &str,
        providers: Option<&str>,
    ) -> Result<MovieResponse, ApiError> {
        let url = format!("{}/movie", self.base_url);
        let providers = providers
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let res = self
            .http
            .post(&url)
            .header("x-javinfo-key", &self.api_key)
            .header("content-type", "application/json")
            .json(&MovieRequest { q, providers })
            .send()
            .await?;

        decode_json(res).await
    }

    /// `GET /profile` — free read of balance, paid status, and RPM cap.
    pub async fn profile(&self) -> Result<ProfileResponse, ApiError> {
        let url = format!("{}/profile", self.base_url);
        let res = self
            .http
            .get(&url)
            .header("x-javinfo-key", &self.api_key)
            .send()
            .await?;

        decode_json(res).await
    }
}

async fn decode_json<T: DeserializeOwned>(res: reqwest::Response) -> Result<T, ApiError> {
    let status = res.status();
    let retry_after = res
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok());

    if status == StatusCode::OK {
        return res.json::<T>().await.map_err(ApiError::from_decode);
    }

    let body = res.json::<ApiErrorBody>().await.ok();
    Err(ApiError::from_status(status.as_u16(), body, retry_after))
}
