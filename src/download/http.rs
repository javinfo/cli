//! Shared proxy-aware segment fetcher (retries, alt-variant fallback, PNG strip,
//! bounded BucketPunish gap bridging) used by both builtin and aria2c backends.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use bytes::Bytes;
use color_eyre::eyre::{eyre, Result, WrapErr};
use reqwest::{Client, StatusCode};
use tracing::{debug, warn};

use crate::serve::flavor::Flavor;
use crate::serve::hls;
use crate::util::http::fetch_bytes;

use super::resolve::SegmentSpec;

const MAX_RETRIES: u32 = 4;
const MAX_CONSECUTIVE_GAPS: u8 = 3;

#[derive(Debug)]
pub struct SegmentFetcher {
    client: Client,
    consecutive_gaps: AtomicU8,
}

impl SegmentFetcher {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            consecutive_gaps: AtomicU8::new(0),
        }
    }

    /// Fetch one segment, applying retries, MissAV alt-variant fallback,
    /// bounded `BucketPunish` gap bridging, and Sextb PNG header stripping.
    pub async fn fetch(&self, seg: &SegmentSpec) -> Result<Bytes> {
        let mut bucket_punish = false;
        let mut last_err = match self.fetch_url_with_retries(&seg.primary_url).await {
            Ok(Outcome::Body(buf)) => {
                self.consecutive_gaps.store(0, Ordering::Relaxed);
                return Ok(strip_disguise(buf));
            }
            Ok(Outcome::NotAvailable { status, body }) => {
                if status == StatusCode::FORBIDDEN && hls::is_bucket_punish(&body) {
                    bucket_punish = true;
                }
                eyre!(
                    "segment {} returned HTTP {} ({})",
                    seg.index,
                    status.as_u16(),
                    seg.primary_url
                )
            }
            Err(e) => e,
        };

        // Fall back across alternate quality variants (unmigrated bare surrit.com).
        for alt in &seg.alt_urls {
            match self.fetch_url_with_retries(alt).await {
                Ok(Outcome::Body(buf)) => {
                    self.consecutive_gaps.store(0, Ordering::Relaxed);
                    debug!(seg = seg.index, alt = %alt, "rescued segment from alt variant");
                    return Ok(strip_disguise(buf));
                }
                Ok(Outcome::NotAvailable { status, body }) => {
                    if status == StatusCode::FORBIDDEN && hls::is_bucket_punish(&body) {
                        bucket_punish = true;
                    }
                    last_err = eyre!(
                        "segment {} alt returned HTTP {} ({alt})",
                        seg.index,
                        status.as_u16()
                    );
                }
                Err(e) => {
                    last_err = e;
                }
            }
        }

        if bucket_punish {
            let prev = self.consecutive_gaps.fetch_add(1, Ordering::AcqRel);
            if prev < MAX_CONSECUTIVE_GAPS {
                warn!(
                    seg = seg.index,
                    gap = prev + 1,
                    "all variants returned BucketPunish; bridging with TS null packet"
                );
                return Ok(Bytes::from_static(&hls::TS_NULL_PACKET));
            }
        }

        Err(last_err)
    }

    async fn fetch_url_with_retries(&self, url: &str) -> Result<Outcome> {
        let referer = Flavor::referer_for(url);
        let mut last_err = eyre!("failed to fetch {url}");

        for attempt in 0..MAX_RETRIES {
            match fetch_bytes(&self.client, url, referer).await {
                Ok((status, body)) if status.is_success() => {
                    if body.is_empty() {
                        last_err = eyre!("empty response body for {url}");
                    } else {
                        return Ok(Outcome::Body(body));
                    }
                }
                Ok((status, body))
                    if matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) =>
                {
                    // Deterministic miss (or BucketPunish) — don't waste retries here.
                    return Ok(Outcome::NotAvailable { status, body });
                }
                Ok((status, _)) if is_retryable(status) => {
                    last_err = eyre!("upstream HTTP {} for {url}", status.as_u16());
                }
                Ok((status, _)) => {
                    return Err(eyre!("upstream HTTP {} for {url}", status.as_u16()));
                }
                Err(e) => {
                    last_err = e;
                }
            }

            if attempt + 1 < MAX_RETRIES {
                let backoff = Duration::from_millis(250 * (1u64 << attempt));
                tokio::time::sleep(backoff).await;
            }
        }

        Err(last_err)
    }
}

enum Outcome {
    Body(Bytes),
    NotAvailable { status: StatusCode, body: Bytes },
}

fn is_retryable(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::REQUEST_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

pub fn strip_disguise(buf: Bytes) -> Bytes {
    let skip = hls::fake_header_len(&buf);
    if skip > 0 {
        buf.slice(skip..)
    } else {
        buf
    }
}

/// Download a cover image with browser-shaped headers and retries.
pub async fn fetch_cover(client: &Client, url: &str) -> Result<Bytes> {
    let referer = Flavor::referer_for(url);
    let mut last_err = eyre!("could not fetch cover {url}");
    for attempt in 0..3u32 {
        match fetch_bytes(client, url, referer).await {
            Ok((status, body)) if status.is_success() && !body.is_empty() => {
                return Ok(body);
            }
            Ok((status, _)) if is_retryable(status) => {
                last_err = eyre!("cover HTTP {} for {url}", status.as_u16());
            }
            Ok((status, _)) => {
                return Err(eyre!("cover HTTP {} for {url}", status.as_u16()));
            }
            Err(e) => {
                last_err = e;
            }
        }
        if attempt + 1 < 3 {
            tokio::time::sleep(Duration::from_millis(300 * (1u64 << attempt))).await;
        }
    }
    Err(last_err)
}

pub fn segment_filename(index: usize) -> String {
    format!("seg_{index:06}.ts")
}

pub fn segment_path(part_dir: &Path, index: usize) -> PathBuf {
    part_dir.join(segment_filename(index))
}

/// True when a segment file on disk looks complete enough to resume past:
/// no in-progress `.aria2` control file, at least one 188-byte MPEG-TS packet,
/// and starting with sync byte `0x47`.
pub fn is_valid_ts_file(path: &Path) -> bool {
    let mut aria2_ctrl = path.as_os_str().to_os_string();
    aria2_ctrl.push(".aria2");
    if Path::new(&aria2_ctrl).exists() {
        return false;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() < 188 {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut first = [0u8; 1];
    std::io::Read::read_exact(&mut f, &mut first).is_ok() && first[0] == 0x47
}

/// Atomically write a segment file (`*.tmp` → rename) so partial writes never
/// masquerade as completed segments on resume.
pub async fn write_segment_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = dest.with_extension("ts.tmp");
    tokio::fs::write(&tmp, bytes)
        .await
        .wrap_err_with(|| format!("could not write {}", tmp.display()))?;
    tokio::fs::rename(&tmp, dest)
        .await
        .wrap_err_with(|| format!("could not rename {} -> {}", tmp.display(), dest.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use axum::Router;
    use tokio::net::TcpListener;

    fn valid_ts(fill: u8) -> Vec<u8> {
        let mut out = Vec::with_capacity(188 * 6);
        for _ in 0..6 {
            out.push(0x47);
            out.extend_from_slice(&[fill; 187]);
        }
        out
    }

    #[tokio::test]
    async fn fetcher_falls_back_strips_png_and_bridges_bucket_punish() {
        let ts_alt = valid_ts(0x22);
        let mut png_wrapped = vec![0x89, 0x50, 0x4E, 0x47];
        png_wrapped.resize(200, 0x00);
        png_wrapped.extend_from_slice(&valid_ts(0x33));

        let ts_alt_clone = ts_alt.clone();
        let png_clone = png_wrapped.clone();

        let app = Router::new()
            .route(
                "/primary/seg0.jpeg",
                get(|| async {
                    (
                        StatusCode::FORBIDDEN,
                        "<Error><Code>BucketPunish</Code></Error>",
                    )
                }),
            )
            .route(
                "/alt/seg0.jpeg",
                get(move || {
                    let b = ts_alt_clone.clone();
                    async move { b }
                }),
            )
            .route(
                "/sextb/seg1",
                get(move || {
                    let b = png_clone.clone();
                    async move { b }
                }),
            )
            .route(
                "/dead/seg2.jpeg",
                get(|| async {
                    (
                        StatusCode::FORBIDDEN,
                        "<Error><Code>BucketPunish</Code></Error>",
                    )
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");

        let fetcher = SegmentFetcher::new(Client::new());

        // 1. Primary BucketPunish rescued by alt variant.
        let got0 = fetcher
            .fetch(&SegmentSpec {
                index: 0,
                primary_url: format!("{base}/primary/seg0.jpeg"),
                alt_urls: vec![format!("{base}/alt/seg0.jpeg")],
            })
            .await
            .unwrap();
        assert_eq!(got0.as_ref(), ts_alt.as_slice());

        // 2. PNG header stripped automatically.
        let got1 = fetcher
            .fetch(&SegmentSpec {
                index: 1,
                primary_url: format!("{base}/sextb/seg1"),
                alt_urls: vec![],
            })
            .await
            .unwrap();
        assert_eq!(got1.as_ref(), valid_ts(0x33).as_slice());

        // 3. Up to 3 consecutive BucketPunish holes bridged; 4th errors.
        let dead = SegmentSpec {
            index: 2,
            primary_url: format!("{base}/dead/seg2.jpeg"),
            alt_urls: vec![],
        };
        for _ in 0..3 {
            let gap = fetcher.fetch(&dead).await.unwrap();
            assert_eq!(gap.as_ref(), &hls::TS_NULL_PACKET);
        }
        assert!(fetcher.fetch(&dead).await.is_err());
    }

    #[test]
    fn valid_ts_file_rejects_in_progress_aria2_control_file() {
        let dir = std::env::temp_dir().join(format!(
            "javinfo-ts-check-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let seg = dir.join("seg_000000.ts");
        std::fs::write(&seg, valid_ts(0x11)).unwrap();
        assert!(is_valid_ts_file(&seg));

        let ctrl = dir.join("seg_000000.ts.aria2");
        std::fs::write(&ctrl, b"partial").unwrap();
        assert!(!is_valid_ts_file(&seg));

        std::fs::remove_file(&ctrl).unwrap();
        assert!(is_valid_ts_file(&seg));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
