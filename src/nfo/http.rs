//! Shared HTTP for `/movie` + media GETs (max 10 in flight).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use color_eyre::eyre::{eyre, Result, WrapErr};
use tokio::sync::Semaphore;

use crate::api::{ApiError, JavinfoClient, MovieResponse};

pub const NFO_MAX_IN_FLIGHT: usize = 10;
const MEDIA_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_TRIES: u32 = 3;

#[derive(Clone)]
pub struct NfoHttp {
    movie: JavinfoClient,
    media: reqwest::Client,
    sem: Arc<Semaphore>,
    pub abort: Arc<AtomicBool>,
}

impl NfoHttp {
    pub fn new(movie: JavinfoClient) -> Result<Self> {
        let ua = format!("javinfo-cli/{}", env!("CARGO_PKG_VERSION"));
        let media = reqwest::Client::builder()
            .timeout(MEDIA_TIMEOUT)
            .user_agent(ua)
            .gzip(true)
            .build()
            .wrap_err("could not build media HTTP client")?;
        Ok(Self {
            movie,
            media,
            sem: Arc::new(Semaphore::new(NFO_MAX_IN_FLIGHT)),
            abort: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn aborted(&self) -> bool {
        self.abort.load(Ordering::SeqCst)
    }

    pub fn abort(&self) {
        self.abort.store(true, Ordering::SeqCst);
    }

    pub async fn lookup(&self, q: &str, providers: &str) -> Result<MovieResponse, ApiError> {
        let mut last = None;
        for attempt in 1..=MAX_TRIES {
            if self.aborted() {
                return Err(ApiError::Unauthorized);
            }
            let _permit = self
                .sem
                .acquire()
                .await
                .map_err(|_| ApiError::Decode("http semaphore closed".into()))?;
            match self.movie.movie(q, Some(providers)).await {
                Ok(r) => return Ok(r),
                Err(e @ ApiError::Unauthorized) | Err(e @ ApiError::PaymentRequired) => {
                    drop(_permit);
                    self.abort();
                    return Err(e);
                }
                Err(e) if e.retry_after().is_some() || matches!(e, ApiError::RateLimited { .. }) => {
                    let wait = e.retry_after().filter(|s| *s > 0).unwrap_or(2);
                    drop(_permit);
                    last = Some(e);
                    if attempt == MAX_TRIES {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                }
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| ApiError::RateLimited {
            message: "rate limited".into(),
            retry_after: None,
        }))
    }

    pub async fn get_bytes(&self, url: &str) -> Result<bytes::Bytes> {
        let mut last = eyre!("download failed");
        for attempt in 1..=MAX_TRIES {
            let _permit = self
                .sem
                .acquire()
                .await
                .map_err(|_| eyre!("http semaphore closed"))?;
            let res = self.media.get(url).send().await;
            match res {
                Ok(resp) if resp.status().as_u16() == 429 => {
                    let wait = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(2u64);
                    drop(_permit);
                    last = eyre!("rate limited fetching media");
                    if attempt == MAX_TRIES {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(wait.max(1))).await;
                }
                Ok(resp) if resp.status().is_success() => {
                    return resp
                        .bytes()
                        .await
                        .wrap_err_with(|| format!("could not read body from {url}"));
                }
                Ok(resp) => {
                    return Err(eyre!("HTTP {} for {url}", resp.status()));
                }
                Err(e) => {
                    drop(_permit);
                    last = eyre!("could not fetch {url}: {e}");
                    if attempt == MAX_TRIES {
                        break;
                    }
                }
            }
        }
        Err(last)
    }
}
