use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use reqwest::StatusCode;
use serde::Serialize;

use crate::config::Config;

use super::error::ApiError;
use super::types::{ApiErrorBody, MovieResponse};

pub const DEFAULT_BASE_URL: &str = "https://api.javinfo.dev";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct JavinfoClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
}

#[derive(Debug, Serialize)]
struct MovieRequest<'a> {
    q: &'a str,
    providers: &'a str,
}

impl JavinfoClient {
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Result<Self, ApiError> {
        let ua = format!("javinfo-cli/{}", env!("CARGO_PKG_VERSION"));
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&ua).expect("user-agent is ascii"),
        );

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()?;

        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
        })
    }

    /// Build from env/config (`JAVINFO_API_KEY` → file).
    pub fn from_config() -> color_eyre::Result<Self> {
        let cfg = Config::load()?;
        let key = cfg.resolve_api_key()?;
        let base = cfg.base_url();
        Ok(Self::new(base, key)?)
    }

    /// `POST /movie` with pinned providers (e.g. `"missav"`).
    pub async fn movie(&self, q: &str, providers: &str) -> Result<MovieResponse, ApiError> {
        let url = format!("{}/movie", self.base_url);
        let res = self
            .http
            .post(&url)
            .header("x-javinfo-key", &self.api_key)
            .header("content-type", "application/json")
            .json(&MovieRequest { q, providers })
            .send()
            .await?;

        let status = res.status();
        let retry_after = res
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok());

        if status == StatusCode::OK {
            return res
                .json::<MovieResponse>()
                .await
                .map_err(|e| ApiError::Decode(e.to_string()));
        }

        let body = res.json::<ApiErrorBody>().await.ok();
        Err(ApiError::from_status(status.as_u16(), body, retry_after))
    }
}
