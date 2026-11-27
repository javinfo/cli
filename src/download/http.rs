//! Shared proxy-aware segment fetcher with multi-step fallback ladder:
//! 1. Initial primary fetch (fast pass, defers failures to end of run).
//! 2. Backoff retries on the primary variant (`2s, 5s, 15s` default).
//! 3. Lazily probed & cached alternate variants (same-variant sibling host,
//!    then other variants nearest-height preferring higher on primary host,
//!    then on sibling host) — only when playlist returns 200 with identical
//!    segment count.
//! 4. Bounded gap bridging (`TS_NULL_PACKET`, max 3 consecutive & bounded total)
//!    and structured diagnostics reporting.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use bytes::Bytes;
use color_eyre::eyre::{eyre, Result, WrapErr};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;
use tracing::{debug, warn};

use crate::cli::SegmentFallbackMode;
use crate::serve::flavor::Flavor;
use crate::serve::hls;
use crate::util::http::{fetch_bytes, fetch_text};

use super::resolve::{
    host_of, parse_media_playlist, variant_label, FallbackVariant, ResolvedHls, SegmentSpec,
};

/// Environment variable accepting comma-separated segment indexes whose primary
/// variant fetch is forced to fail with a synthetic HTTP 403 (for testing the
/// retry / substitution / bridging ladder on live titles).
pub const ENV_TEST_FAIL_SEG: &str = "JAVINFO_TEST_FAIL_SEG";

/// Maximum consecutive bridged segments allowed before aborting.
pub const MAX_CONSECUTIVE_GAPS: usize = 3;

/// Hard cap on total bridged segments across a single title.
pub const MAX_TOTAL_GAPS: usize = 10;

/// Default backoff delays for deferred primary retries (3 tries: 2s, 5s, 15s).
pub const DEFAULT_DEFERRED_BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubstitutedSegment {
    pub index: usize,
    pub from_variant: String,
    pub host: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgedSegments {
    pub count: usize,
    pub indexes: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegmentReport {
    pub retried_segments: usize,
    pub substituted_segments: Vec<SubstitutedSegment>,
    pub bridged_segments: BridgedSegments,
    pub failed_segments: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct SegmentFetcherConfig {
    pub expected_segments: usize,
    pub fallback_variants: Vec<FallbackVariant>,
    pub fallback_mode: SegmentFallbackMode,
    pub deferred_backoff: Vec<Duration>,
    pub forced_fail_segments: HashSet<usize>,
}

impl Default for SegmentFetcherConfig {
    fn default() -> Self {
        Self {
            expected_segments: 0,
            fallback_variants: Vec::new(),
            fallback_mode: SegmentFallbackMode::AnyVariant,
            deferred_backoff: DEFAULT_DEFERRED_BACKOFF.to_vec(),
            forced_fail_segments: HashSet::new(),
        }
    }
}

impl SegmentFetcherConfig {
    pub fn from_resolved(hls: &ResolvedHls, fallback_mode: SegmentFallbackMode) -> Self {
        let forced_fail_segments = std::env::var(ENV_TEST_FAIL_SEG)
            .ok()
            .map(|raw| parse_forced_fail_segments(&raw))
            .unwrap_or_default();
        if !forced_fail_segments.is_empty() {
            warn!(
                env = ENV_TEST_FAIL_SEG,
                segments = ?forced_fail_segments,
                "test hook active: forcing primary variant failure on configured segments"
            );
        }
        Self {
            expected_segments: hls.segments.len(),
            fallback_variants: hls.fallback_variants.clone(),
            fallback_mode,
            deferred_backoff: DEFAULT_DEFERRED_BACKOFF.to_vec(),
            forced_fail_segments,
        }
    }
}

pub fn parse_forced_fail_segments(raw: &str) -> HashSet<usize> {
    raw.split(',')
        .filter_map(|part| part.trim().parse::<usize>().ok())
        .collect()
}

pub fn max_total_gaps(total_segments: usize) -> usize {
    if total_segments < 10 {
        MAX_CONSECUTIVE_GAPS
    } else {
        (total_segments / 20).clamp(MAX_CONSECUTIVE_GAPS, MAX_TOTAL_GAPS)
    }
}

pub fn max_consecutive_run(sorted_indexes: &[usize]) -> usize {
    let mut best = 0usize;
    let mut run = 0usize;
    let mut prev: Option<usize> = None;
    for &idx in sorted_indexes {
        if prev.is_some_and(|p| idx == p + 1) {
            run += 1;
        } else {
            run = 1;
        }
        if run > best {
            best = run;
        }
        prev = Some(idx);
    }
    best
}

pub fn within_gap_budget(sorted_indexes: &[usize], total_segments: usize) -> bool {
    sorted_indexes.len() <= max_total_gaps(total_segments)
        && max_consecutive_run(sorted_indexes) <= MAX_CONSECUTIVE_GAPS
}

struct CachedFallback {
    meta: FallbackVariant,
    /// `Some(urls)` if playlist returned HTTP 200 `#EXTM3U` with the exact same
    /// segment count as the primary variant; `None` if unavailable or mismatched.
    urls: OnceCell<Option<Vec<String>>>,
}

impl std::fmt::Debug for CachedFallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedFallback")
            .field("meta", &self.meta)
            .field("probed", &self.urls.initialized())
            .finish()
    }
}

#[derive(Debug, Default)]
struct RelayStats {
    retried: usize,
    substituted: Vec<SubstitutedSegment>,
    bridged: Vec<usize>,
    failed: Vec<usize>,
}

pub struct PrimaryHit {
    pub bytes: Bytes,
    pub retried: bool,
}

pub struct PrimaryFailure {
    pub err: color_eyre::eyre::Report,
    pub bridgeable: bool,
    pub bucket_punish: bool,
}

pub enum DeferredOutcome {
    RetriedPrimary(Bytes),
    Substituted {
        bytes: Bytes,
        from_variant: String,
        host: String,
    },
    Unrecovered {
        err: color_eyre::eyre::Report,
        bridgeable: bool,
    },
}

#[derive(Debug)]
pub struct SegmentFetcher {
    client: Client,
    expected_segments: usize,
    fallback_mode: SegmentFallbackMode,
    deferred_backoff: Vec<Duration>,
    forced_fail_segments: HashSet<usize>,
    fallbacks: Vec<CachedFallback>,
    relay_stats: Mutex<RelayStats>,
}

impl SegmentFetcher {
    #[cfg(test)]
    pub fn new(client: Client) -> Self {
        Self::with_config(client, SegmentFetcherConfig::default())
    }

    pub fn with_config(client: Client, config: SegmentFetcherConfig) -> Self {
        let fallbacks = config
            .fallback_variants
            .into_iter()
            .map(|meta| CachedFallback {
                meta,
                urls: OnceCell::new(),
            })
            .collect();

        Self {
            client,
            expected_segments: config.expected_segments,
            fallback_mode: config.fallback_mode,
            deferred_backoff: config.deferred_backoff,
            forced_fail_segments: config.forced_fail_segments,
            fallbacks,
            relay_stats: Mutex::new(RelayStats::default()),
        }
    }

    /// Pass-1 fast fetch against the primary variant only.
    ///
    /// Retries once quickly (250ms) on transient 429/5xx/network blips, and
    /// immediately returns `Err(PrimaryFailure)` on 403/404 or persistent errors
    /// so the caller can re-queue the segment to the end of the run without
    /// stalling healthy segments.
    pub async fn fetch_primary_initial(
        &self,
        seg: &SegmentSpec,
    ) -> std::result::Result<PrimaryHit, PrimaryFailure> {
        if self.forced_fail_segments.contains(&seg.index) {
            debug!(
                seg = seg.index,
                "forcing primary failure via {ENV_TEST_FAIL_SEG}"
            );
            return Err(PrimaryFailure {
                err: eyre!(
                    "segment {} forced primary failure via {ENV_TEST_FAIL_SEG} ({})",
                    seg.index,
                    seg.primary_url
                ),
                bridgeable: true,
                bucket_punish: false,
            });
        }

        let mut last_err = eyre!("failed to fetch {}", seg.primary_url);
        for attempt in 0..2u32 {
            match self.fetch_once(&seg.primary_url).await {
                FetchOnce::Body(buf) => {
                    return Ok(PrimaryHit {
                        bytes: strip_disguise(buf),
                        retried: attempt > 0,
                    });
                }
                FetchOnce::NotAvailable { status, body } => {
                    let bucket_punish =
                        status == StatusCode::FORBIDDEN && hls::is_bucket_punish(&body);
                    return Err(PrimaryFailure {
                        err: eyre!(
                            "segment {} returned HTTP {} ({})",
                            seg.index,
                            status.as_u16(),
                            seg.primary_url
                        ),
                        bridgeable: true,
                        bucket_punish,
                    });
                }
                FetchOnce::Retryable(e) => {
                    last_err = e;
                    if attempt == 0 {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
                FetchOnce::Fatal(e) => {
                    return Err(PrimaryFailure {
                        err: e,
                        bridgeable: false,
                        bucket_punish: false,
                    });
                }
            }
        }

        Err(PrimaryFailure {
            err: last_err,
            bridgeable: false,
            bucket_punish: false,
        })
    }

    /// Pass-2 deferred recovery ladder for a segment whose Pass-1 fetch failed:
    /// 1. Retry the primary variant with backoff (`2s, 5s, 15s` default).
    /// 2. Probe and try allowed fallback variants (same-variant sibling host,
    ///    then other variants nearest-height preferring higher on primary host,
    ///    then on sibling host), caching each playlist probe once.
    /// 3. Return `Unrecovered` so the caller can apply bounded gap bridging.
    pub async fn fetch_deferred(
        &self,
        seg: &SegmentSpec,
        initial_bucket_punish: bool,
        initial_bridgeable: bool,
    ) -> DeferredOutcome {
        let mut bucket_punish = initial_bucket_punish;
        let mut bridgeable = initial_bridgeable || initial_bucket_punish;
        let mut last_err = eyre!("segment {} failed ({})", seg.index, seg.primary_url);

        // Step 1: retry primary variant with backoff.
        if self.forced_fail_segments.contains(&seg.index) {
            debug!(
                seg = seg.index,
                "skipping primary retries due to {ENV_TEST_FAIL_SEG}"
            );
            bridgeable = true;
            last_err = eyre!(
                "segment {} forced primary failure via {ENV_TEST_FAIL_SEG} ({})",
                seg.index,
                seg.primary_url
            );
        } else {
            for (attempt, delay) in self.deferred_backoff.iter().enumerate() {
                if !delay.is_zero() {
                    tokio::time::sleep(*delay).await;
                }
                match self.fetch_once(&seg.primary_url).await {
                    FetchOnce::Body(buf) => {
                        debug!(
                            seg = seg.index,
                            attempt = attempt + 1,
                            "segment recovered on primary retry"
                        );
                        return DeferredOutcome::RetriedPrimary(strip_disguise(buf));
                    }
                    FetchOnce::NotAvailable { status, body } => {
                        bridgeable = true;
                        let is_bp =
                            status == StatusCode::FORBIDDEN && hls::is_bucket_punish(&body);
                        if is_bp {
                            bucket_punish = true;
                        }
                        last_err = eyre!(
                            "segment {} returned HTTP {} ({})",
                            seg.index,
                            status.as_u16(),
                            seg.primary_url
                        );
                        // Deterministic Alibaba OSS BucketPunish rarely clears on long
                        // sleeps — after one re-check, move on to alternate variants.
                        if is_bp && (initial_bucket_punish || attempt >= 1) {
                            break;
                        }
                    }
                    FetchOnce::Retryable(e) => {
                        last_err = e;
                    }
                    FetchOnce::Fatal(e) => {
                        last_err = e;
                        break;
                    }
                }
            }
        }

        // Step 2 & 3: lazily probe and try allowed fallback variants.
        if self.fallback_mode != SegmentFallbackMode::None {
            for fb in &self.fallbacks {
                if self.fallback_mode == SegmentFallbackMode::SameVariant && !fb.meta.same_variant {
                    continue;
                }

                let Some(alt_urls) = self.probe_fallback(fb).await else {
                    continue;
                };
                let Some(alt_url) = alt_urls.get(seg.index) else {
                    continue;
                };

                match self.fetch_alt_url(alt_url).await {
                    AltFetch::Body(buf) => {
                        debug!(
                            seg = seg.index,
                            from_variant = %fb.meta.label,
                            host = %fb.meta.host,
                            "rescued segment from fallback variant"
                        );
                        return DeferredOutcome::Substituted {
                            bytes: strip_disguise(buf),
                            from_variant: fb.meta.label.clone(),
                            host: fb.meta.host.clone(),
                        };
                    }
                    AltFetch::NotAvailable { status, body } => {
                        bridgeable = true;
                        if status == StatusCode::FORBIDDEN && hls::is_bucket_punish(&body) {
                            bucket_punish = true;
                        }
                        last_err = eyre!(
                            "segment {} fallback {}@{} returned HTTP {} ({alt_url})",
                            seg.index,
                            fb.meta.label,
                            fb.meta.host,
                            status.as_u16()
                        );
                    }
                    AltFetch::Err(e) => {
                        last_err = e;
                    }
                }
            }

            // Legacy pre-resolved `seg.alt_urls` support (for simple callers / tests).
            if self.fallback_mode == SegmentFallbackMode::AnyVariant {
                for alt_url in &seg.alt_urls {
                    match self.fetch_alt_url(alt_url).await {
                        AltFetch::Body(buf) => {
                            debug!(seg = seg.index, alt = %alt_url, "rescued segment from alt url");
                            return DeferredOutcome::Substituted {
                                bytes: strip_disguise(buf),
                                from_variant: variant_label(None, alt_url),
                                host: host_of(alt_url),
                            };
                        }
                        AltFetch::NotAvailable { status, body } => {
                            bridgeable = true;
                            if status == StatusCode::FORBIDDEN && hls::is_bucket_punish(&body) {
                                bucket_punish = true;
                            }
                            last_err = eyre!(
                                "segment {} alt returned HTTP {} ({alt_url})",
                                seg.index,
                                status.as_u16()
                            );
                        }
                        AltFetch::Err(e) => {
                            last_err = e;
                        }
                    }
                }
            }
        }

        let _ = bucket_punish;
        DeferredOutcome::Unrecovered {
            err: last_err,
            bridgeable,
        }
    }

    /// Single-call full fetch (initial → deferred retries → fallback variants →
    /// bounded gap bridging), recording diagnostics internally. Used by the
    /// `aria2c` loopback relay and direct callers/tests.
    pub async fn fetch(&self, seg: &SegmentSpec) -> Result<Bytes> {
        let (initial_bp, initial_bridgeable) = match self.fetch_primary_initial(seg).await {
            Ok(hit) => {
                if hit.retried
                    && let Ok(mut stats) = self.relay_stats.lock()
                {
                    stats.retried += 1;
                }
                return Ok(hit.bytes);
            }
            Err(fail) => (fail.bucket_punish, fail.bridgeable),
        };

        match self
            .fetch_deferred(seg, initial_bp, initial_bridgeable)
            .await
        {
            DeferredOutcome::RetriedPrimary(buf) => {
                if let Ok(mut stats) = self.relay_stats.lock() {
                    stats.retried += 1;
                }
                Ok(buf)
            }
            DeferredOutcome::Substituted {
                bytes,
                from_variant,
                host,
            } => {
                if let Ok(mut stats) = self.relay_stats.lock() {
                    stats.substituted.push(SubstitutedSegment {
                        index: seg.index,
                        from_variant,
                        host,
                    });
                }
                Ok(bytes)
            }
            DeferredOutcome::Unrecovered { err, bridgeable } => {
                if bridgeable
                    && let Ok(mut stats) = self.relay_stats.lock()
                {
                    let mut candidate = stats.bridged.clone();
                    if !candidate.contains(&seg.index) {
                        candidate.push(seg.index);
                        candidate.sort_unstable();
                    }
                    let total = self.expected_segments.max(candidate.len());
                    if within_gap_budget(&candidate, total) {
                        warn!(
                            seg = seg.index,
                            bridged_count = candidate.len(),
                            "all variants unavailable; bridging segment gap"
                        );
                        stats.bridged = candidate;
                        return Ok(Bytes::from_static(&hls::TS_NULL_PACKET));
                    }
                    if !stats.failed.contains(&seg.index) {
                        stats.failed.push(seg.index);
                    }
                } else if let Ok(mut stats) = self.relay_stats.lock()
                    && !stats.failed.contains(&seg.index)
                {
                    stats.failed.push(seg.index);
                }
                Err(err)
            }
        }
    }

    /// Snapshot and normalize diagnostics collected by `fetch()` (used by `aria2c`).
    pub fn relay_report(&self) -> SegmentReport {
        let Ok(stats) = self.relay_stats.lock() else {
            return SegmentReport::default();
        };
        let mut substituted = stats.substituted.clone();
        substituted.sort_by_key(|s| s.index);
        let mut bridged = stats.bridged.clone();
        bridged.sort_unstable();
        bridged.dedup();
        let mut failed = stats.failed.clone();
        failed.sort_unstable();
        failed.dedup();
        SegmentReport {
            retried_segments: stats.retried,
            substituted_segments: substituted,
            bridged_segments: BridgedSegments {
                count: bridged.len(),
                indexes: bridged,
            },
            failed_segments: failed,
        }
    }

    async fn probe_fallback<'a>(&self, fb: &'a CachedFallback) -> Option<&'a [String]> {
        let cached = fb
            .urls
            .get_or_init(|| async {
                let url = &fb.meta.playlist_url;
                let referer = Flavor::referer_for(url);
                match fetch_text(&self.client, url, referer).await {
                    Ok(txt) if hls::is_playlist(&txt) => {
                        match parse_media_playlist(url, &txt) {
                            Ok((_, segs))
                                if self.expected_segments == 0
                                    || segs.len() == self.expected_segments =>
                            {
                                debug!(
                                    variant = %fb.meta.label,
                                    host = %fb.meta.host,
                                    segments = segs.len(),
                                    "cached fallback playlist"
                                );
                                Some(segs)
                            }
                            Ok((_, segs)) => {
                                debug!(
                                    variant = %fb.meta.label,
                                    host = %fb.meta.host,
                                    got = segs.len(),
                                    expected = self.expected_segments,
                                    "ignoring fallback playlist with mismatched segment count"
                                );
                                None
                            }
                            Err(e) => {
                                debug!(
                                    variant = %fb.meta.label,
                                    host = %fb.meta.host,
                                    "ignoring unparseable fallback playlist: {e}"
                                );
                                None
                            }
                        }
                    }
                    Ok(_) => {
                        debug!(
                            variant = %fb.meta.label,
                            host = %fb.meta.host,
                            "fallback playlist response was not HLS; caching miss"
                        );
                        None
                    }
                    Err(e) => {
                        debug!(
                            variant = %fb.meta.label,
                            host = %fb.meta.host,
                            "fallback playlist unavailable; caching miss: {e}"
                        );
                        None
                    }
                }
            })
            .await;

        cached.as_deref()
    }

    async fn fetch_alt_url(&self, url: &str) -> AltFetch {
        let mut last_err = eyre!("failed to fetch {url}");
        for attempt in 0..2u32 {
            match self.fetch_once(url).await {
                FetchOnce::Body(buf) => return AltFetch::Body(buf),
                FetchOnce::NotAvailable { status, body } => {
                    return AltFetch::NotAvailable { status, body };
                }
                FetchOnce::Retryable(e) => {
                    last_err = e;
                    if attempt == 0 {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                }
                FetchOnce::Fatal(e) => return AltFetch::Err(e),
            }
        }
        AltFetch::Err(last_err)
    }

    async fn fetch_once(&self, url: &str) -> FetchOnce {
        let referer = Flavor::referer_for(url);
        match fetch_bytes(&self.client, url, referer).await {
            Ok((status, body)) if status.is_success() => {
                if body.is_empty() {
                    FetchOnce::Retryable(eyre!("empty response body for {url}"))
                } else {
                    FetchOnce::Body(body)
                }
            }
            Ok((status, body))
                if matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) =>
            {
                FetchOnce::NotAvailable { status, body }
            }
            Ok((status, _)) if is_retryable(status) => {
                FetchOnce::Retryable(eyre!("upstream HTTP {} for {url}", status.as_u16()))
            }
            Ok((status, _)) => {
                FetchOnce::Fatal(eyre!("upstream HTTP {} for {url}", status.as_u16()))
            }
            Err(e) => FetchOnce::Retryable(e),
        }
    }
}

enum FetchOnce {
    Body(Bytes),
    NotAvailable { status: StatusCode, body: Bytes },
    Retryable(color_eyre::eyre::Report),
    Fatal(color_eyre::eyre::Report),
}

enum AltFetch {
    Body(Bytes),
    NotAvailable { status: StatusCode, body: Bytes },
    Err(color_eyre::eyre::Report),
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

/// True when `path` is our 188-byte `TS_NULL_PACKET` gap-bridge marker.
pub fn is_null_bridge_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() != hls::TS_NULL_PACKET.len() as u64 {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    bytes.as_slice() == hls::TS_NULL_PACKET
}

/// True when a segment file on disk looks complete enough to resume past:
/// no in-progress `.aria2` control file, at least one 188-byte MPEG-TS packet,
/// starting with sync byte `0x47`, and NOT a bridged null-packet placeholder
/// (so resumed runs get another chance to recover bridged segments).
pub fn is_valid_ts_file(path: &Path) -> bool {
    if !has_ts_header_without_aria2_ctrl(path) {
        return false;
    }
    !is_null_bridge_file(path)
}

/// True when a segment file was written completely (either real TS or an
/// intentionally bridged `TS_NULL_PACKET`), with no in-progress `.aria2` file.
pub fn is_completed_segment_file(path: &Path) -> bool {
    has_ts_header_without_aria2_ctrl(path)
}

fn has_ts_header_without_aria2_ctrl(path: &Path) -> bool {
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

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

    fn fast_config(expected_segments: usize, fallback_variants: Vec<FallbackVariant>) -> SegmentFetcherConfig {
        SegmentFetcherConfig {
            expected_segments,
            fallback_variants,
            fallback_mode: SegmentFallbackMode::AnyVariant,
            deferred_backoff: vec![
                Duration::from_millis(1),
                Duration::from_millis(1),
                Duration::from_millis(1),
            ],
            forced_fail_segments: HashSet::new(),
        }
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
                "/dead/seg.jpeg",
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

        let fetcher = SegmentFetcher::with_config(Client::new(), fast_config(6, vec![]));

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
        for idx in 2..5 {
            let dead = SegmentSpec {
                index: idx,
                primary_url: format!("{base}/dead/seg.jpeg"),
                alt_urls: vec![],
            };
            let gap = fetcher.fetch(&dead).await.unwrap();
            assert_eq!(gap.as_ref(), &hls::TS_NULL_PACKET);
        }
        let fourth = SegmentSpec {
            index: 5,
            primary_url: format!("{base}/dead/seg.jpeg"),
            alt_urls: vec![],
        };
        assert!(fetcher.fetch(&fourth).await.is_err());
    }

    #[tokio::test]
    async fn probes_fallback_playlists_once_skips_404_and_mismatched_counts() {
        let dead_probes = Arc::new(AtomicUsize::new(0));
        let mismatch_probes = Arc::new(AtomicUsize::new(0));
        let good_probes = Arc::new(AtomicUsize::new(0));
        let ts_720 = valid_ts(0x72);

        let dp = Arc::clone(&dead_probes);
        let mp = Arc::clone(&mismatch_probes);
        let gp = Arc::clone(&good_probes);
        let ts_720_c = ts_720.clone();

        let app = Router::new()
            .route(
                "/480p/video0.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, "refused") }),
            )
            .route(
                "/480p/video1.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, "refused") }),
            )
            .route(
                "/dead/video.m3u8",
                get(move || {
                    let dp = Arc::clone(&dp);
                    async move {
                        dp.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::NOT_FOUND, "missing")
                    }
                }),
            )
            .route(
                "/mismatch/video.m3u8",
                get(move || {
                    let mp = Arc::clone(&mp);
                    async move {
                        mp.fetch_add(1, Ordering::SeqCst);
                        // Only 1 segment vs expected 2 -> must be ignored.
                        "#EXTM3U\n#EXTINF:4.0,\nvideo0.jpeg\n"
                    }
                }),
            )
            .route(
                "/720p/video.m3u8",
                get(move || {
                    let gp = Arc::clone(&gp);
                    async move {
                        gp.fetch_add(1, Ordering::SeqCst);
                        "#EXTM3U\n#EXTINF:4.0,\nvideo0.jpeg\n#EXTINF:4.0,\nvideo1.jpeg\n"
                    }
                }),
            )
            .route(
                "/720p/video0.jpeg",
                get({
                    let b = ts_720_c.clone();
                    move || {
                        let b = b.clone();
                        async move { b }
                    }
                }),
            )
            .route(
                "/720p/video1.jpeg",
                get(move || {
                    let b = ts_720_c.clone();
                    async move { b }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");

        let fallbacks = vec![
            FallbackVariant {
                label: "480p".into(),
                height: Some(480),
                host: "c.surrit.com".into(),
                playlist_url: format!("{base}/dead/video.m3u8"),
                same_variant: true,
            },
            FallbackVariant {
                label: "1080p".into(),
                height: Some(1080),
                host: "surrit.com".into(),
                playlist_url: format!("{base}/mismatch/video.m3u8"),
                same_variant: false,
            },
            FallbackVariant {
                label: "720p".into(),
                height: Some(720),
                host: "surrit.com".into(),
                playlist_url: format!("{base}/720p/video.m3u8"),
                same_variant: false,
            },
        ];

        let fetcher = SegmentFetcher::with_config(Client::new(), fast_config(2, fallbacks));

        for idx in 0..2 {
            let seg = SegmentSpec {
                index: idx,
                primary_url: format!("{base}/480p/video{idx}.jpeg"),
                alt_urls: vec![],
            };
            match fetcher.fetch_deferred(&seg, false, true).await {
                DeferredOutcome::Substituted {
                    bytes,
                    from_variant,
                    host,
                } => {
                    assert_eq!(bytes.as_ref(), ts_720.as_slice());
                    assert_eq!(from_variant, "720p");
                    assert_eq!(host, "surrit.com");
                }
                other => panic!("expected substitution, got {}", match other {
                    DeferredOutcome::RetriedPrimary(_) => "retried",
                    DeferredOutcome::Substituted { .. } => "sub",
                    DeferredOutcome::Unrecovered { err, .. } => panic!("unrecovered: {err}"),
                }),
            }
        }

        // Each fallback playlist was probed exactly ONCE across both failed segments!
        assert_eq!(dead_probes.load(Ordering::SeqCst), 1);
        assert_eq!(mismatch_probes.load(Ordering::SeqCst), 1);
        assert_eq!(good_probes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn transient_403_recovers_on_deferred_primary_retry() {
        let calls = Arc::new(AtomicUsize::new(0));
        let ts_480 = valid_ts(0x48);
        let c = Arc::clone(&calls);
        let b = ts_480.clone();

        let app = Router::new().route(
            "/480p/video0.jpeg",
            get(move || {
                let c = Arc::clone(&c);
                let b = b.clone();
                async move {
                    let n = c.fetch_add(1, Ordering::SeqCst);
                    if n < 2 {
                        (StatusCode::FORBIDDEN, Vec::from(&b"transient 403"[..]))
                    } else {
                        (StatusCode::OK, b)
                    }
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let fetcher = SegmentFetcher::with_config(Client::new(), fast_config(1, vec![]));
        let seg = SegmentSpec {
            index: 0,
            primary_url: format!("http://{addr}/480p/video0.jpeg"),
            alt_urls: vec![],
        };

        // Call 0 fails on Pass 1.
        assert!(fetcher.fetch_primary_initial(&seg).await.is_err());

        // Call 1 fails on deferred retry #1, Call 2 succeeds on deferred retry #2.
        match fetcher.fetch_deferred(&seg, false, true).await {
            DeferredOutcome::RetriedPrimary(got) => assert_eq!(got.as_ref(), ts_480.as_slice()),
            _ => panic!("expected recovery on primary retry"),
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn gap_budget_checks_consecutive_and_total_limits() {
        assert_eq!(max_consecutive_run(&[]), 0);
        assert_eq!(max_consecutive_run(&[5, 10, 20]), 1);
        assert_eq!(max_consecutive_run(&[5, 6, 7, 20]), 3);
        assert_eq!(max_consecutive_run(&[5, 6, 7, 8]), 4);

        assert!(within_gap_budget(&[10, 50, 100, 200], 2619));
        assert!(!within_gap_budget(&[10, 11, 12, 13], 2619)); // 4 consecutive > 3
        assert!(!within_gap_budget(
            &[1, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100],
            2619
        )); // 11 total > 10
    }

    #[test]
    fn valid_ts_file_rejects_in_progress_aria2_and_null_bridge() {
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
        assert!(is_completed_segment_file(&seg));
        assert!(!is_null_bridge_file(&seg));

        let ctrl = dir.join("seg_000000.ts.aria2");
        std::fs::write(&ctrl, b"partial").unwrap();
        assert!(!is_valid_ts_file(&seg));
        assert!(!is_completed_segment_file(&seg));
        std::fs::remove_file(&ctrl).unwrap();

        // 188-byte TS_NULL_PACKET is recognized as a null bridge (completed, but retried on resume).
        std::fs::write(&seg, hls::TS_NULL_PACKET).unwrap();
        assert!(is_null_bridge_file(&seg));
        assert!(!is_valid_ts_file(&seg));
        assert!(is_completed_segment_file(&seg));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_forced_fail_env_var() {
        let set = parse_forced_fail_segments("1998, 42, bad, 0");
        assert!(set.contains(&1998));
        assert!(set.contains(&42));
        assert!(set.contains(&0));
        assert_eq!(set.len(), 3);
    }
}
