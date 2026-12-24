//! Resolve a DVD code → HLS stream playlist → ordered segment plan + fallback variants.

use std::collections::HashSet;
use std::sync::LazyLock;

use color_eyre::eyre::{bail, eyre, Result};
use regex::Regex;
use reqwest::Client;
use tracing::debug;

use crate::api::{JavinfoClient, MovieResponse, Streams};
use crate::serve::embed::resolve_master_playlist;
use crate::serve::flavor::{canonical_variant_key, is_bare_surrit, is_c_surrit, Flavor};
pub use crate::serve::flavor::sibling_surrit_url;
use crate::serve::hls::{self, resolve_url, RankedVariant};
use crate::util::http::{fetch_range_bytes, fetch_text};

/// Providers queried for HLS streams when `--provider` is not pinned.
pub const STREAM_PROVIDERS: [&str; 2] = ["missav", "sextb"];

const CANARY_MIN_SEGMENTS: usize = 6;
const CANARY_RANGE: &str = "bytes=0-65535";

static EXTINF_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^#EXTINF:([0-9]+(?:\.[0-9]+)?)").expect("extinf regex"));

/// A candidate alternate playlist to probe lazily if a segment of the chosen
/// primary variant fails after retries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackVariant {
    /// Human-readable variant label (e.g. `"720p"`, `"480p"`).
    pub label: String,
    pub height: Option<u32>,
    /// Upstream host name (e.g. `"surrit.com"`, `"c.surrit.com"`).
    pub host: String,
    /// Full playlist URL to probe once and cache on first segment failure.
    pub playlist_url: String,
    /// True when this is the same quality/variant path as the primary on a sibling host.
    pub same_variant: bool,
}

#[derive(Debug, Clone)]
pub struct SegmentSpec {
    pub index: usize,
    pub primary_url: String,
    /// Optional pre-resolved alternate segment URLs (used mainly by unit tests;
    /// normal `resolve_hls` plans populate `ResolvedHls::fallback_variants` for
    /// lazy playlist probing instead).
    pub alt_urls: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedHls {
    pub variant_url: String,
    pub variant_label: String,
    pub host: String,
    pub height: Option<u32>,
    pub duration_secs: f64,
    pub segments: Vec<SegmentSpec>,
    pub fallback_variants: Vec<FallbackVariant>,
}

/// Resolve a code through the javinfo API (`missav` then `sextb` by default).
pub async fn resolve_movie_stream(
    client: &JavinfoClient,
    code: &str,
    pinned_provider: Option<&str>,
) -> Result<(String, MovieResponse, Streams)> {
    let providers: Vec<&str> = match pinned_provider.map(str::trim) {
        Some(name) if !name.is_empty() => vec![name],
        _ => STREAM_PROVIDERS.to_vec(),
    };

    for provider in providers.iter().copied() {
        debug!(code, provider, "resolve movie for download");
        match client.movie(code, Some(provider)).await {
            Ok(resp) => {
                if let Some(streams) = resp
                    .result
                    .as_ref()
                    .and_then(|r| r.extra.as_ref())
                    .and_then(|e| e.streams.clone())
                    .filter(|s| !s.master.trim().is_empty())
                {
                    return Ok((provider.to_string(), resp, streams));
                }
            }
            Err(e) => {
                debug!(code, provider, "provider did not resolve: {e}");
            }
        }
    }

    if let Some(pinned) = pinned_provider.map(str::trim).filter(|s| !s.is_empty()) {
        let rest: Vec<&str> = STREAM_PROVIDERS
            .iter()
            .copied()
            .filter(|p| *p != pinned)
            .collect();
        bail!(
            "no {pinned} match for `{code}` — drop `--provider` to try {}, or `javinfo movie {code}` for metadata",
            rest.join(" then ")
        );
    }

    bail!(
        "no HLS streams for `{code}` on {} — try another code or `javinfo movie {code}` for metadata",
        providers.join(" or ")
    );
}

/// Fetch master + variant playlists and produce an ordered segment plan plus
/// lazily-probed fallback variants across heights and `surrit.com` / `c.surrit.com`.
pub async fn resolve_hls(
    http: &Client,
    master_url: &str,
    max_height: u32,
) -> Result<ResolvedHls> {
    let candidates = Flavor::master_candidates(master_url);
    let mut last_err: Option<color_eyre::eyre::Report> = None;
    let mut dead_playlists: HashSet<String> = HashSet::new();

    // Fetch master playlists. Usually the first candidate works; if `c.surrit.com`
    // only advertises variants taller than `max_height`, also inspect `surrit.com`
    // so `--max-height 480` does not jump to `c.surrit.com/720p` when `surrit.com`
    // has `480p`.
    let mut fetched_masters: Vec<(String, String, bool)> = Vec::new();
    let mut first_master_failed = false;

    for (idx, cand) in candidates.iter().enumerate() {
        let resolved = match resolve_master_playlist(http, cand).await {
            Ok(resolved) => resolved,
            Err(e) => {
                debug!(candidate = %cand, "master unavailable, trying next: {e}");
                if idx == 0 {
                    first_master_failed = true;
                }
                last_err = Some(eyre!(e));
                continue;
            }
        };

        let ranked = hls::rank_variants_with_meta(&resolved.url, &resolved.body, max_height);
        let has_fitting = ranked
            .iter()
            .any(|v| v.height.is_none_or(|height| height <= max_height));
        fetched_masters.push((resolved.url, resolved.body, idx == 0 && !first_master_failed));

        if has_fitting {
            break;
        }
    }

    if fetched_masters.is_empty() {
        return Err(last_err.unwrap_or_else(|| eyre!("could not resolve playlist {master_url}")));
    }

    // Collect deduplicated variant list across fetched masters (preferring the first
    // master's URL for each variant path, while honoring `max_height` ordering).
    let mut ranked_variants: Vec<RankedVariant> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    for (master_u, master_txt, _) in &fetched_masters {
        for v in hls::rank_variants_with_meta(master_u, master_txt, max_height) {
            let key = canonical_variant_key(&v.url);
            if seen_keys.insert(key) {
                ranked_variants.push(v);
            }
        }
    }
    hls::sort_ranked_variants(&mut ranked_variants, max_height);
    let all_variants: Vec<(Option<u32>, String)> = ranked_variants
        .iter()
        .map(|v| (v.height, v.url.clone()))
        .collect();

    // For each variant in `max_height` preference order, try `c.surrit.com` before
    // `surrit.com` (unless `c.surrit.com` master already failed). This ensures that
    // if `c.surrit.com/480p` is 404 while `surrit.com/480p` is 200, we select
    // `surrit.com/480p` instead of jumping to `c.surrit.com/720p`.
    let mut canary_fallback: Option<(String, Option<u32>, f64, Vec<String>)> = None;
    for v in &ranked_variants {
        let host_attempts = variant_host_attempts(&v.url, first_master_failed);
        for attempt_url in host_attempts {
            let cached_media = fetched_masters
                .iter()
                .find(|(m_url, m_txt, _)| {
                    m_url == &attempt_url && !m_txt.contains("#EXT-X-STREAM-INF:")
                })
                .map(|(_, m_txt, _)| m_txt.clone());
            let fetched = match cached_media {
                Some(txt) => Ok(txt),
                None => fetch_text(http, &attempt_url, Flavor::headers_for).await,
            };
            match fetched {
                Ok(txt) if hls::is_playlist(&txt) => {
                    let (duration_secs, seg_urls) = match parse_media_playlist(&attempt_url, &txt) {
                        Ok(parsed) => parsed,
                        Err(e) => {
                            debug!(variant = %attempt_url, "variant playlist rejected, trying next: {e}");
                            dead_playlists.insert(attempt_url);
                            last_err = Some(e);
                            continue;
                        }
                    };
                    if canary_probe(http, &seg_urls).await {
                        return Ok(build_plan_from_parsed(
                            &attempt_url,
                            v.height,
                            duration_secs,
                            seg_urls,
                            &all_variants,
                            &dead_playlists,
                        ));
                    }
                    debug!(variant = %attempt_url, segs = seg_urls.len(), "variant failed canary probe, trying next");
                    if canary_fallback.is_none() {
                        canary_fallback = Some((attempt_url, v.height, duration_secs, seg_urls));
                    }
                }
                Ok(_) => {
                    debug!(variant = %attempt_url, "variant response was not an HLS playlist, trying next");
                    dead_playlists.insert(attempt_url);
                }
                Err(e) => {
                    debug!(variant = %attempt_url, "variant unavailable, trying next: {e}");
                    dead_playlists.insert(attempt_url);
                    last_err = Some(e);
                }
            }
        }
    }

    if let Some((attempt_url, height, duration_secs, seg_urls)) = canary_fallback {
        return Ok(build_plan_from_parsed(
            &attempt_url,
            height,
            duration_secs,
            seg_urls,
            &all_variants,
            &dead_playlists,
        ));
    }

    Err(last_err.unwrap_or_else(|| {
        eyre!(
            "no variant of {master_url} could be fetched ({} tried) — the stream may have expired",
            ranked_variants.len()
        )
    }))
}

/// Probe up to 2 segments (`N/2` and `N-1`) with a small byte range to detect
/// variants whose playlist is still cached while origin segments are gone.
/// Returns `true` when `seg_urls.len() < 6` or at least one probe succeeds with
/// HTTP 200/206 and a valid MPEG-TS prefix.
pub(crate) async fn canary_probe(http: &Client, seg_urls: &[String]) -> bool {
    let n = seg_urls.len();
    if n < CANARY_MIN_SEGMENTS {
        return true;
    }
    for idx in [n / 2, n - 1] {
        let url = &seg_urls[idx];
        match fetch_range_bytes(http, url, Flavor::headers_for, CANARY_RANGE).await {
            Ok((status, body))
                if matches!(
                    status,
                    reqwest::StatusCode::OK | reqwest::StatusCode::PARTIAL_CONTENT
                ) && hls::has_valid_ts_prefix(&body) =>
            {
                return true;
            }
            Ok((status, body)) => {
                debug!(
                    url = %url,
                    status = status.as_u16(),
                    len = body.len(),
                    "canary probe failed"
                );
            }
            Err(e) => {
                debug!(url = %url, "canary probe request failed: {e}");
            }
        }
    }
    false
}

fn variant_host_attempts(url: &str, skip_c_surrit: bool) -> Vec<String> {
    if is_c_surrit(url) {
        let mut out = Vec::with_capacity(2);
        if !skip_c_surrit {
            out.push(url.to_string());
        }
        if let Some(bare) = sibling_surrit_url(url) {
            out.push(bare);
        }
        out
    } else if is_bare_surrit(url) {
        let mut out = Vec::with_capacity(2);
        if !skip_c_surrit
            && let Some(c_url) = sibling_surrit_url(url)
        {
            out.push(c_url);
        }
        out.push(url.to_string());
        out
    } else {
        vec![url.to_string()]
    }
}

#[cfg(test)]
fn build_plan(
    variant_url: &str,
    height: Option<u32>,
    playlist: &str,
    all_variants: &[(Option<u32>, String)],
    dead_playlists: &HashSet<String>,
) -> Result<ResolvedHls> {
    let (duration_secs, seg_urls) = parse_media_playlist(variant_url, playlist)?;
    Ok(build_plan_from_parsed(
        variant_url,
        height,
        duration_secs,
        seg_urls,
        all_variants,
        dead_playlists,
    ))
}

fn build_plan_from_parsed(
    variant_url: &str,
    height: Option<u32>,
    duration_secs: f64,
    seg_urls: Vec<String>,
    all_variants: &[(Option<u32>, String)],
    dead_playlists: &HashSet<String>,
) -> ResolvedHls {
    let segments = seg_urls
        .into_iter()
        .enumerate()
        .map(|(index, primary_url)| SegmentSpec {
            index,
            primary_url,
            alt_urls: Vec::new(),
        })
        .collect();

    let fallback_variants =
        build_fallback_variants(variant_url, height, all_variants, dead_playlists);

    ResolvedHls {
        variant_url: variant_url.to_string(),
        variant_label: variant_label(height, variant_url),
        host: host_of(variant_url),
        height,
        duration_secs,
        segments,
        fallback_variants,
    }
}

/// Parse a media playlist into `(total_duration_secs, resolved_segment_urls)`.
///
/// Rejects encrypted streams (`EXT-X-KEY` with `METHOD != NONE`), fMP4 init
/// segments (`EXT-X-MAP:`), and empty playlists. Used both for primary playlist
/// planning and lazy fallback probing.
pub fn parse_media_playlist(variant_url: &str, playlist: &str) -> Result<(f64, Vec<String>)> {
    if let Some(reason) = hls::unsupported_playlist_reason(playlist) {
        bail!("{reason}");
    }

    let base_dir = hls::dirname(variant_url);
    let mut duration_secs = 0.0_f64;
    let mut urls = Vec::new();

    for raw in playlist.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if let Some(caps) = EXTINF_RE.captures(line)
                && let Ok(d) = caps[1].parse::<f64>()
            {
                duration_secs += d;
            }
            continue;
        }

        urls.push(resolve_url(variant_url, &base_dir, line));
    }

    if urls.is_empty() {
        bail!("HLS playlist {variant_url} contains no media segments");
    }

    Ok((duration_secs, urls))
}

/// Build the ordered fallback ladder for a chosen primary variant:
///
/// 1. Same variant on the sibling host (`surrit.com` ↔ `c.surrit.com`), if not
///    already known dead.
/// 2. Other variants on the primary host, nearest height preferring higher
///    (e.g. `480 -> 720 -> 1080 -> 360`).
/// 3. Other variants on the sibling host, in the same height order.
///
/// Every entry is probed lazily once and cached when a segment actually fails.
pub fn build_fallback_variants(
    primary_url: &str,
    primary_height: Option<u32>,
    all_variants: &[(Option<u32>, String)],
    dead_playlists: &HashSet<String>,
) -> Vec<FallbackVariant> {
    let primary_key = canonical_variant_key(primary_url);
    let primary_is_c = is_c_surrit(primary_url);
    let primary_is_bare = is_bare_surrit(primary_url);

    // Collect distinct other variants, rebased onto primary's host when surrit family.
    let mut other_primary_host: Vec<(Option<u32>, String)> = Vec::new();
    let mut seen_other: HashSet<String> = HashSet::new();
    for (h, url) in all_variants {
        let key = canonical_variant_key(url);
        if key == primary_key || !seen_other.insert(key) {
            continue;
        }
        let rebased = if primary_is_c && is_bare_surrit(url) {
            sibling_surrit_url(url).unwrap_or_else(|| url.clone())
        } else if primary_is_bare && is_c_surrit(url) {
            sibling_surrit_url(url).unwrap_or_else(|| url.clone())
        } else {
            url.clone()
        };
        other_primary_host.push((*h, rebased));
    }

    let ordered_others = order_fallback_variants(primary_height, other_primary_host);

    let mut out: Vec<FallbackVariant> = Vec::new();
    let mut emitted_urls: HashSet<String> = HashSet::new();
    emitted_urls.insert(primary_url.to_string());

    // 1. Same variant on sibling host (preserves resolution).
    if let Some(sib_url) = sibling_surrit_url(primary_url)
        && !dead_playlists.contains(&sib_url)
        && emitted_urls.insert(sib_url.clone())
    {
        out.push(FallbackVariant {
            label: variant_label(primary_height, &sib_url),
            height: primary_height,
            host: host_of(&sib_url),
            playlist_url: sib_url,
            same_variant: true,
        });
    }

    // 2. Other variants on the primary host (nearest height preferring higher).
    for (h, url) in &ordered_others {
        if dead_playlists.contains(url) || !emitted_urls.insert(url.clone()) {
            continue;
        }
        out.push(FallbackVariant {
            label: variant_label(*h, url),
            height: *h,
            host: host_of(url),
            playlist_url: url.clone(),
            same_variant: false,
        });
    }

    // 3. Other variants on the sibling host (nearest height preferring higher).
    for (h, url) in &ordered_others {
        let Some(sib_url) = sibling_surrit_url(url) else {
            continue;
        };
        if dead_playlists.contains(&sib_url) || !emitted_urls.insert(sib_url.clone()) {
            continue;
        }
        out.push(FallbackVariant {
            label: variant_label(*h, &sib_url),
            height: *h,
            host: host_of(&sib_url),
            playlist_url: sib_url,
            same_variant: false,
        });
    }

    out
}

/// Order alternate variants by nearest height preferring higher:
/// e.g. for `480`, `[360, 720, 1080]` becomes `[720, 1080, 360]`.
pub fn order_fallback_variants(
    primary_height: Option<u32>,
    others: Vec<(Option<u32>, String)>,
) -> Vec<(Option<u32>, String)> {
    let Some(target) = primary_height else {
        // Without a known primary height, prefer taller variants first.
        let mut sorted = others;
        sorted.sort_by_key(|(h, _)| std::cmp::Reverse(h.unwrap_or(0)));
        return sorted;
    };

    let mut equal = Vec::new();
    let mut higher = Vec::new();
    let mut lower = Vec::new();
    let mut unknown = Vec::new();

    for item in others {
        match item.0 {
            Some(h) if h == target => equal.push(item),
            Some(h) if h > target => higher.push(item),
            Some(_) => lower.push(item),
            None => unknown.push(item),
        }
    }

    // Nearest higher first (ascending), then nearest lower first (descending).
    higher.sort_by_key(|(h, _)| h.unwrap_or(u32::MAX));
    lower.sort_by_key(|(h, _)| std::cmp::Reverse(h.unwrap_or(0)));

    equal
        .into_iter()
        .chain(higher)
        .chain(lower)
        .chain(unknown)
        .collect()
}

/// Rank variants using `hls::rank_variants_with_meta`, preserving each variant's declared height.
#[allow(dead_code)]
pub fn rank_variants_with_heights(
    master_url: &str,
    master_text: &str,
    max_h: u32,
) -> Vec<(Option<u32>, String)> {
    hls::rank_variants_with_meta(master_url, master_text, max_h)
        .into_iter()
        .map(|v| (v.height, v.url))
        .collect()
}

pub fn host_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn variant_label(height: Option<u32>, url: &str) -> String {
    if let Some(h) = height {
        return format!("{h}p");
    }
    // Try extracting the parent path component (e.g. `.../720p/video.m3u8` -> `720p`).
    if let Ok(parsed) = reqwest::Url::parse(url) {
        let mut segs: Vec<&str> = parsed
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        if segs.len() >= 2 {
            segs.pop();
            if let Some(dir) = segs.last() {
                return (*dir).to_string();
            }
        }
    }
    "unknown".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_fallback_variants_nearest_higher_then_nearest_lower() {
        let others = vec![
            (Some(360), "https://surrit.com/id/360p/video.m3u8".into()),
            (Some(1080), "https://surrit.com/id/1080p/video.m3u8".into()),
            (Some(720), "https://surrit.com/id/720p/video.m3u8".into()),
        ];

        let from_480: Vec<Option<u32>> = order_fallback_variants(Some(480), others.clone())
            .into_iter()
            .map(|(h, _)| h)
            .collect();
        assert_eq!(from_480, vec![Some(720), Some(1080), Some(360)]);

        let from_720: Vec<Option<u32>> = order_fallback_variants(
            Some(720),
            vec![
                (Some(360), "a".into()),
                (Some(480), "b".into()),
                (Some(1080), "c".into()),
            ],
        )
        .into_iter()
        .map(|(h, _)| h)
        .collect();
        assert_eq!(from_720, vec![Some(1080), Some(480), Some(360)]);

        let from_1080: Vec<Option<u32>> = order_fallback_variants(
            Some(1080),
            vec![
                (Some(360), "a".into()),
                (Some(480), "b".into()),
                (Some(720), "c".into()),
            ],
        )
        .into_iter()
        .map(|(h, _)| h)
        .collect();
        assert_eq!(from_1080, vec![Some(720), Some(480), Some(360)]);
    }

    #[test]
    fn builds_surrit_fallback_ladder_skipping_known_dead_playlists() {
        // Simulates HUNTC-252 --max-height 480 where c.surrit.com/480p was 404
        // during resolution and surrit.com/480p won as primary.
        let all = vec![
            (Some(360), "https://c.surrit.com/id/360p/video.m3u8".into()),
            (Some(480), "https://c.surrit.com/id/480p/video.m3u8".into()),
            (Some(720), "https://c.surrit.com/id/720p/video.m3u8".into()),
        ];
        let mut dead = HashSet::new();
        dead.insert("https://c.surrit.com/id/480p/video.m3u8".to_string());

        let fallbacks = build_fallback_variants(
            "https://surrit.com/id/480p/video.m3u8",
            Some(480),
            &all,
            &dead,
        );

        let summary: Vec<(&str, &str, bool)> = fallbacks
            .iter()
            .map(|f| (f.label.as_str(), f.host.as_str(), f.same_variant))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("720p", "surrit.com", false),
                ("360p", "surrit.com", false),
                ("720p", "c.surrit.com", false),
                ("360p", "c.surrit.com", false),
            ]
        );
    }

    #[test]
    fn builds_c_surrit_primary_with_same_variant_sibling_first() {
        // When primary is c.surrit.com/720p, surrit.com/720p (same variant) is first.
        let all = vec![
            (Some(360), "https://c.surrit.com/id/360p/video.m3u8".into()),
            (Some(480), "https://c.surrit.com/id/480p/video.m3u8".into()),
            (Some(720), "https://c.surrit.com/id/720p/video.m3u8".into()),
        ];

        let fallbacks = build_fallback_variants(
            "https://c.surrit.com/id/720p/video.m3u8",
            Some(720),
            &all,
            &HashSet::new(),
        );

        let summary: Vec<(&str, &str, bool)> = fallbacks
            .iter()
            .map(|f| (f.label.as_str(), f.host.as_str(), f.same_variant))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("720p", "surrit.com", true),
                ("480p", "c.surrit.com", false),
                ("360p", "c.surrit.com", false),
                ("480p", "surrit.com", false),
                ("360p", "surrit.com", false),
            ]
        );
    }

    #[test]
    fn builds_missav_plan_with_fallback_variants_and_duration() {
        let playlist = "\
#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:4
#EXTINF:4.000000,
video0.jpeg
#EXTINF:3.500000,
video1.jpeg
#EXT-X-ENDLIST
";
        let all = vec![
            (Some(720), "https://c.surrit.com/id/720p/video.m3u8".into()),
            (Some(480), "https://c.surrit.com/id/480p/video.m3u8".into()),
        ];
        let plan = build_plan(
            "https://c.surrit.com/id/720p/video.m3u8",
            Some(720),
            playlist,
            &all,
            &HashSet::new(),
        )
        .unwrap();

        assert_eq!(plan.height, Some(720));
        assert_eq!(plan.variant_label, "720p");
        assert_eq!(plan.host, "c.surrit.com");
        assert!((plan.duration_secs - 7.5).abs() < 1e-6);
        assert_eq!(plan.segments.len(), 2);
        assert_eq!(
            plan.segments[0].primary_url,
            "https://c.surrit.com/id/720p/video0.jpeg"
        );
        assert_eq!(plan.fallback_variants[0].label, "720p");
        assert_eq!(plan.fallback_variants[0].host, "surrit.com");
        assert!(plan.fallback_variants[0].same_variant);
    }

    #[test]
    fn builds_sextb_plan_with_absolute_urls_and_no_fallbacks() {
        let playlist = "\
#EXTM3U
#EXTINF:5.0,
https://lh3.googleusercontent.com/d/abc=d
#EXTINF:5.0,
https://lh3.googleusercontent.com/d/def=d
";
        let plan = build_plan(
            "https://cdn.turboviplay.com/data3/x/x.m3u8",
            Some(1080),
            playlist,
            &[],
            &HashSet::new(),
        )
        .unwrap();

        assert_eq!(plan.segments.len(), 2);
        assert_eq!(
            plan.segments[0].primary_url,
            "https://lh3.googleusercontent.com/d/abc=d"
        );
        assert!(plan.fallback_variants.is_empty());
    }

    #[test]
    fn rejects_encrypted_playlists() {
        let playlist = "\
#EXTM3U
#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"
#EXTINF:4.0,
seg0.ts
";
        let err = parse_media_playlist("https://cdn.example/video.m3u8", playlist).unwrap_err();
        assert!(err.to_string().contains("AES-128"));
    }

    #[test]
    fn resolves_root_relative_and_relative_urls() {
        assert_eq!(
            resolve_url(
                "https://cdn.example/a/b/video.m3u8",
                "https://cdn.example/a/b/",
                "/x/seg0.ts"
            ),
            "https://cdn.example/x/seg0.ts"
        );
        assert_eq!(
            resolve_url(
                "https://cdn.example/a/b/video.m3u8",
                "https://cdn.example/a/b/",
                "./seg0.ts"
            ),
            "https://cdn.example/a/b/seg0.ts"
        );
    }

    #[test]
    fn swaps_surrit_and_c_surrit_siblings() {
        assert_eq!(
            sibling_surrit_url("https://surrit.com/abc/480p/video.m3u8").as_deref(),
            Some("https://c.surrit.com/abc/480p/video.m3u8")
        );
        assert_eq!(
            sibling_surrit_url("https://c.surrit.com/abc/480p/video.m3u8").as_deref(),
            Some("https://surrit.com/abc/480p/video.m3u8")
        );
        assert_eq!(sibling_surrit_url("https://example.com/a/video.m3u8"), None);
    }

    #[test]
    fn rejects_ext_x_map_playlists() {
        let playlist = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI=\"init.mp4\"
#EXTINF:4.0,
seg0.m4s
";
        let err = parse_media_playlist("https://cdn.example/video.m3u8", playlist).unwrap_err();
        assert!(err.to_string().contains("EXT-X-MAP"));
    }

    #[tokio::test]
    async fn resolve_hls_skips_canary_rotted_variant_and_picks_healthy_variant() {
        use axum::http::StatusCode;
        use axum::routing::get;
        use axum::Router;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let mut ts = vec![0x47u8];
        ts.resize(188, 0x11);

        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720
720p/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1000000,RESOLUTION=854x480
480p/video.m3u8
";
        let media = "\
#EXTM3U
#EXT-X-TARGETDURATION:4
#EXTINF:4.0,
video0.jpeg
#EXTINF:4.0,
video1.jpeg
#EXTINF:4.0,
video2.jpeg
#EXTINF:4.0,
video3.jpeg
#EXTINF:4.0,
video4.jpeg
#EXTINF:4.0,
video5.jpeg
#EXT-X-ENDLIST
";

        let rotted_hits = Arc::new(AtomicUsize::new(0));
        let rh = Arc::clone(&rotted_hits);
        let ts_c = ts.clone();

        let app = Router::new()
            .route("/playlist.m3u8", get(move || async move { master }))
            .route("/720p/video.m3u8", get(move || async move { media }))
            .route("/480p/video.m3u8", get(move || async move { media }))
            .route(
                "/720p/{seg}",
                get(move || {
                    let rh = Arc::clone(&rh);
                    async move {
                        rh.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>")
                    }
                }),
            )
            .route(
                "/480p/{seg}",
                get(move || {
                    let b = ts_c.clone();
                    async move { (StatusCode::PARTIAL_CONTENT, b) }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let hls = resolve_hls(&Client::new(), &format!("http://{addr}/playlist.m3u8"), 720)
            .await
            .unwrap();
        assert_eq!(hls.height, Some(480));
        assert_eq!(rotted_hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn resolve_hls_falls_back_to_first_playlist_when_all_canaries_fail() {
        use axum::http::StatusCode;
        use axum::routing::get;
        use axum::Router;

        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720
720p/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1000000,RESOLUTION=854x480
480p/video.m3u8
";
        let media = "\
#EXTM3U
#EXTINF:4.0,
video0.jpeg
#EXTINF:4.0,
video1.jpeg
#EXTINF:4.0,
video2.jpeg
#EXTINF:4.0,
video3.jpeg
#EXTINF:4.0,
video4.jpeg
#EXTINF:4.0,
video5.jpeg
";
        let app = Router::new()
            .route("/playlist.m3u8", get(move || async move { master }))
            .route("/720p/video.m3u8", get(move || async move { media }))
            .route("/480p/video.m3u8", get(move || async move { media }))
            .route(
                "/720p/{seg}",
                get(|| async { (StatusCode::FORBIDDEN, "bad") }),
            )
            .route(
                "/480p/{seg}",
                get(|| async { (StatusCode::OK, b"not-ts".as_slice()) }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let hls = resolve_hls(&Client::new(), &format!("http://{addr}/playlist.m3u8"), 720)
            .await
            .unwrap();
        assert_eq!(hls.height, Some(720));
    }

    #[tokio::test]
    async fn resolve_hls_skips_canary_probe_for_short_playlists() {
        use axum::routing::get;
        use axum::Router;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let playlist_hits = Arc::new(AtomicUsize::new(0));
        let ph = Arc::clone(&playlist_hits);
        let seg_hits = Arc::new(AtomicUsize::new(0));
        let sh = Arc::clone(&seg_hits);
        let media = "#EXTM3U\n#EXTINF:4.0,\nvideo0.jpeg\n#EXTINF:4.0,\nvideo1.jpeg\n#EXTINF:4.0,\nvideo2.jpeg\n";
        let app = Router::new()
            .route(
                "/video.m3u8",
                get(move || {
                    let ph = Arc::clone(&ph);
                    async move {
                        ph.fetch_add(1, Ordering::SeqCst);
                        media
                    }
                }),
            )
            .route(
                "/{seg}",
                get(move || {
                    let sh = Arc::clone(&sh);
                    async move {
                        sh.fetch_add(1, Ordering::SeqCst);
                        b"not-ts".as_slice()
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let hls = resolve_hls(&Client::new(), &format!("http://{addr}/video.m3u8"), 720)
            .await
            .unwrap();
        assert_eq!(hls.segments.len(), 3);
        assert_eq!(playlist_hits.load(Ordering::SeqCst), 1);
        assert_eq!(seg_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn resolve_hls_resolves_f4stream_embed_with_relative_png_segments_and_canary() {
        use axum::extract::{Path as AxumPath, RawQuery};
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::Redirect;
        use axum::routing::get;
        use axum::Router;
        use std::sync::{Arc, Mutex};

        let mut ts = vec![0x47u8];
        ts.resize(188, 0x22);

        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720
720p/index.txt
";
        let media = "\
#EXTM3U
#EXT-X-TARGETDURATION:4
#EXTINF:4.0,
seg_00000.png
#EXTINF:4.0,
seg_00001.png
#EXTINF:4.0,
seg_00002.png
#EXTINF:4.0,
seg_00003.png
#EXTINF:4.0,
seg_00004.png
#EXTINF:4.0,
seg_00005.png
#EXTINF:4.0,
seg_00006.png
#EXTINF:4.0,
seg_00007.png
#EXT-X-ENDLIST
";

        let seen_api = Arc::new(Mutex::new(
            None::<(Option<String>, Option<String>, Option<String>)>,
        ));
        let seen_api_c = Arc::clone(&seen_api);
        let probed_segs = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
        let probed_segs_c = Arc::clone(&probed_segs);
        let ts_c = ts.clone();

        let app = Router::new()
            .route("/e/abc", get(|| async { Redirect::permanent("/e/abc-final") }))
            .route(
                "/e/abc-final",
                get(|| async {
                    r#"<div data-video-id="550e8400-e29b-41d4-a716-446655440000" data-api="/api/play/550e8400-e29b-41d4-a716-446655440000"></div>"#
                }),
            )
            .route(
                "/api/play/550e8400-e29b-41d4-a716-446655440000",
                get(move |headers: HeaderMap, RawQuery(query): RawQuery| {
                    let seen_api_c = Arc::clone(&seen_api_c);
                    async move {
                        let origin = headers
                            .get(reqwest::header::ORIGIN)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let referer = headers
                            .get(reqwest::header::REFERER)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        *seen_api_c.lock().unwrap() = Some((origin, referer, query));
                        r#"{"src":"/hls/abc/playlist.txt","url":"/v/tok-abc"}"#
                    }
                }),
            )
            .route("/hls/abc/playlist.txt", get(move || async move { master }))
            .route("/hls/abc/720p/index.txt", get(move || async move { media }))
            .route(
                "/hls/abc/720p/{seg}",
                get(move |AxumPath(seg): AxumPath<String>, headers: HeaderMap| {
                    let probed_segs_c = Arc::clone(&probed_segs_c);
                    let ts_c = ts_c.clone();
                    async move {
                        let range = headers
                            .get(reqwest::header::RANGE)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let status = if range.is_some() {
                            StatusCode::PARTIAL_CONTENT
                        } else {
                            StatusCode::OK
                        };
                        probed_segs_c.lock().unwrap().push((seg, range));
                        (status, ts_c)
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = crate::util::http::build_client().unwrap();
        let hls = resolve_hls(&client, &format!("{base}/e/abc"), 720)
            .await
            .unwrap();

        assert_eq!(hls.height, Some(720));
        assert_eq!(hls.variant_label, "720p");
        assert_eq!(hls.variant_url, format!("{base}/hls/abc/720p/index.txt"));
        assert!((hls.duration_secs - 32.0).abs() < 1e-6);
        assert_eq!(hls.segments.len(), 8);
        for (i, seg) in hls.segments.iter().enumerate() {
            assert_eq!(
                seg.primary_url,
                format!("{base}/hls/abc/720p/seg_{i:05}.png")
            );
        }

        let (origin, referer, query) = seen_api.lock().unwrap().clone().unwrap();
        assert_eq!(origin.as_deref(), Some(base.as_str()));
        assert_eq!(referer.as_deref(), Some(format!("{base}/").as_str()));
        let parsed_query =
            reqwest::Url::parse(&format!("http://localhost/?{}", query.unwrap())).unwrap();
        let params: std::collections::HashMap<String, String> = parsed_query
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(params.get("ab").map(String::as_str), Some("0"));
        assert_eq!(params.get("sb").map(String::as_str), Some("1"));
        assert_eq!(
            params.get("r").map(String::as_str),
            Some("https://sextb.net/")
        );

        let probes = probed_segs.lock().unwrap().clone();
        assert!(!probes.is_empty(), "canary_probe should have probed segments");
        assert!(
            probes
                .iter()
                .any(|(seg, range)| (seg == "seg_00004.png" || seg == "seg_00007.png")
                    && range.as_deref() == Some(CANARY_RANGE)),
            "expected canary probe on seg_00004.png or seg_00007.png with {CANARY_RANGE}, got {probes:?}"
        );
    }

    #[tokio::test]
    async fn resolve_hls_falls_back_to_f4stream_url_field_when_src_fails() {
        use axum::http::StatusCode;
        use axum::response::Redirect;
        use axum::routing::get;
        use axum::Router;

        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720
720p/index.txt
";
        let media = "\
#EXTM3U
#EXTINF:4.0,
seg_00000.png
#EXTINF:4.0,
seg_00001.png
#EXT-X-ENDLIST
";

        let app = Router::new()
            .route(
                "/e/vid-fallback",
                get(|| async { r#"<div data-api="/api/play/vid-fallback"></div>"# }),
            )
            .route(
                "/api/play/vid-fallback",
                get(|| async { r#"{"src":"/dead/playlist.txt","url":"/v/token"}"# }),
            )
            .route(
                "/dead/playlist.txt",
                get(|| async { (StatusCode::FORBIDDEN, "denied") }),
            )
            .route(
                "/v/token",
                get(|| async { Redirect::temporary("/edge/playlist.txt") }),
            )
            .route("/edge/playlist.txt", get(move || async move { master }))
            .route("/edge/720p/index.txt", get(move || async move { media }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = crate::util::http::build_client().unwrap();
        let hls = resolve_hls(&client, &format!("{base}/e/vid-fallback"), 720)
            .await
            .unwrap();

        assert_eq!(hls.height, Some(720));
        assert_eq!(hls.variant_url, format!("{base}/edge/720p/index.txt"));
        assert_eq!(hls.segments.len(), 2);
        assert_eq!(
            hls.segments[0].primary_url,
            format!("{base}/edge/720p/seg_00000.png")
        );
        assert_eq!(
            hls.segments[1].primary_url,
            format!("{base}/edge/720p/seg_00001.png")
        );
    }

    #[tokio::test]
    async fn resolve_hls_keeps_legacy_m3u8_embed_fallback() {
        use axum::routing::get;
        use axum::Router;
        use std::sync::{Arc, Mutex};

        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_holder_c = Arc::clone(&base_holder);

        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1800000,RESOLUTION=1280x720
720p/video.m3u8
";
        let media = "\
#EXTM3U
#EXTINF:5.0,
video0.jpeg
#EXTINF:5.0,
video1.jpeg
#EXT-X-ENDLIST
";

        let app = Router::new()
            .route(
                "/legacy-embed",
                get(move || {
                    let base = base_holder_c.lock().unwrap().clone();
                    async move {
                        format!(
                            r#"<html><script>jwplayer("v").setup({{sources:[{{file:"{base}/legacy/master.m3u8"}}]}})</script></html>"#
                        )
                    }
                }),
            )
            .route("/legacy/master.m3u8", get(move || async move { master }))
            .route(
                "/legacy/720p/video.m3u8",
                get(move || async move { media }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        *base_holder.lock().unwrap() = base.clone();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = crate::util::http::build_client().unwrap();
        let hls = resolve_hls(&client, &format!("{base}/legacy-embed"), 720)
            .await
            .unwrap();

        assert_eq!(hls.height, Some(720));
        assert_eq!(hls.variant_url, format!("{base}/legacy/720p/video.m3u8"));
        assert!((hls.duration_secs - 10.0).abs() < 1e-6);
        assert_eq!(hls.segments.len(), 2);
        assert_eq!(
            hls.segments[0].primary_url,
            format!("{base}/legacy/720p/video0.jpeg")
        );
        assert_eq!(
            hls.segments[1].primary_url,
            format!("{base}/legacy/720p/video1.jpeg")
        );
    }
}
