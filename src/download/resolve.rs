//! Resolve a DVD code → HLS stream playlist → ordered segment plan + fallback variants.

use std::collections::HashSet;
use std::sync::LazyLock;

use color_eyre::eyre::{bail, eyre, Result};
use regex::Regex;
use reqwest::Client;
use tracing::debug;

use crate::api::{JavinfoClient, MovieResponse, Streams};
use crate::serve::flavor::Flavor;
use crate::serve::hls;
use crate::util::http::fetch_text;

/// Providers queried for HLS streams when `--provider` is not pinned.
pub const STREAM_PROVIDERS: [&str; 2] = ["missav", "sextb"];

static EXTINF_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^#EXTINF:([0-9]+(?:\.[0-9]+)?)").expect("extinf regex"));

static STREAM_INF_HEIGHT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"EXT-X-STREAM-INF:.*RESOLUTION=\d+x(\d+)").expect("stream-inf height regex")
});

static EXT_X_KEY_ENCRYPTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^#EXT-X-KEY:.*METHOD=([^,\s]+)").expect("ext-x-key regex")
});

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
        let mut cand_master = cand.clone();
        let mut master_txt =
            match fetch_text(http, &cand_master, Flavor::referer_for(&cand_master)).await {
                Ok(txt) => txt,
                Err(e) => {
                    debug!(candidate = %cand_master, "master unavailable, trying next: {e}");
                    if idx == 0 {
                        first_master_failed = true;
                    }
                    last_err = Some(e);
                    continue;
                }
            };

        if !hls::is_playlist(&master_txt) {
            let Some(found) = hls::embedded_playlist(&master_txt).map(str::to_string) else {
                last_err = Some(eyre!(
                    "{cand_master} is not a playlist and carries no stream link — the stream may have expired"
                ));
                continue;
            };
            match fetch_text(http, &found, Flavor::referer_for(&found)).await {
                Ok(txt) => {
                    master_txt = txt;
                    cand_master = found;
                }
                Err(e) => {
                    debug!(candidate = %found, "embedded master unavailable, trying next: {e}");
                    last_err = Some(e);
                    continue;
                }
            }
        }

        let ranked = rank_variants_with_heights(&cand_master, &master_txt, max_height);
        let has_fitting = ranked
            .iter()
            .any(|(h, _)| h.is_none_or(|height| height <= max_height));
        fetched_masters.push((cand_master, master_txt, idx == 0 && !first_master_failed));

        if has_fitting {
            break;
        }
    }

    if fetched_masters.is_empty() {
        return Err(last_err.unwrap_or_else(|| eyre!("could not resolve playlist {master_url}")));
    }

    // Collect deduplicated variant list across fetched masters (preferring the first
    // master's URL for each variant path, while honoring `max_height` ordering).
    let mut all_variants: Vec<(Option<u32>, String)> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    for (master_u, master_txt, _) in &fetched_masters {
        for (h, url) in rank_variants_with_heights(master_u, master_txt, max_height) {
            let key = canonical_variant_key(&url);
            if seen_keys.insert(key) {
                all_variants.push((h, url));
            }
        }
    }
    let ranked = sort_variants_for_max_height(&all_variants, max_height);

    // For each variant in `max_height` preference order, try `c.surrit.com` before
    // `surrit.com` (unless `c.surrit.com` master already failed). This ensures that
    // if `c.surrit.com/480p` is 404 while `surrit.com/480p` is 200, we select
    // `surrit.com/480p` instead of jumping to `c.surrit.com/720p`.
    for (height, url) in &ranked {
        let host_attempts = variant_host_attempts(url, first_master_failed);
        for attempt_url in host_attempts {
            match fetch_text(http, &attempt_url, Flavor::referer_for(&attempt_url)).await {
                Ok(txt) if hls::is_playlist(&txt) => {
                    return build_plan(
                        &attempt_url,
                        *height,
                        &txt,
                        &all_variants,
                        &dead_playlists,
                    );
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

    Err(last_err.unwrap_or_else(|| {
        eyre!(
            "no variant of {master_url} could be fetched ({} tried) — the stream may have expired",
            ranked.len()
        )
    }))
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

fn build_plan(
    variant_url: &str,
    height: Option<u32>,
    playlist: &str,
    all_variants: &[(Option<u32>, String)],
    dead_playlists: &HashSet<String>,
) -> Result<ResolvedHls> {
    let (duration_secs, seg_urls) = parse_media_playlist(variant_url, playlist)?;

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

    Ok(ResolvedHls {
        variant_url: variant_url.to_string(),
        variant_label: variant_label(height, variant_url),
        host: host_of(variant_url),
        height,
        duration_secs,
        segments,
        fallback_variants,
    })
}

/// Parse a media playlist into `(total_duration_secs, resolved_segment_urls)`.
///
/// Rejects encrypted streams (`EXT-X-KEY` with `METHOD != NONE`) and empty
/// playlists. Used both for primary playlist planning and lazy fallback probing.
pub fn parse_media_playlist(variant_url: &str, playlist: &str) -> Result<(f64, Vec<String>)> {
    for line in playlist.lines() {
        let trimmed = line.trim();
        if let Some(caps) = EXT_X_KEY_ENCRYPTED.captures(trimmed) {
            let method = &caps[1];
            if !method.eq_ignore_ascii_case("NONE") {
                bail!("encrypted HLS streams (EXT-X-KEY METHOD={method}) are not supported yet");
            }
        }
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

/// Rank variants like `hls::rank_variants`, preserving each variant's declared height.
pub fn rank_variants_with_heights(
    master_url: &str,
    master_text: &str,
    max_h: u32,
) -> Vec<(Option<u32>, String)> {
    let base = hls::dirname(master_url);
    let lines: Vec<&str> = master_text.lines().collect();
    let mut variants: Vec<(Option<u32>, String)> = Vec::new();

    for i in 0..lines.len() {
        let Some(caps) = STREAM_INF_HEIGHT.captures(lines[i]) else {
            continue;
        };
        let h: u32 = caps[1].parse().unwrap_or(0);
        let next = lines.get(i + 1).map(|s| s.trim()).unwrap_or("");
        if next.is_empty() || next.starts_with('#') {
            continue;
        }
        let url = resolve_url(master_url, &base, next);
        variants.push((Some(h), url));
    }

    if variants.is_empty() {
        return vec![(None, master_url.to_string())];
    }

    sort_variants_for_max_height(&variants, max_h)
}

fn sort_variants_for_max_height(
    variants: &[(Option<u32>, String)],
    max_h: u32,
) -> Vec<(Option<u32>, String)> {
    let (mut fit, mut over): (Vec<_>, Vec<_>) = variants
        .iter()
        .cloned()
        .partition(|(h, _)| h.is_none_or(|height| height <= max_h));
    fit.sort_by_key(|(h, _)| std::cmp::Reverse(h.unwrap_or(0)));
    over.sort_by_key(|(h, _)| h.unwrap_or(u32::MAX));
    fit.into_iter().chain(over).collect()
}

/// Swap `surrit.com` ↔ `c.surrit.com` on a MissAV URL, or `None` for other hosts.
pub fn sibling_surrit_url(url: &str) -> Option<String> {
    if let Some(rest) = url
        .strip_prefix("https://surrit.com/")
        .or_else(|| url.strip_prefix("http://surrit.com/"))
    {
        return Some(format!("https://c.surrit.com/{rest}"));
    }
    if let Some(rest) = url
        .strip_prefix("https://c.surrit.com/")
        .or_else(|| url.strip_prefix("http://c.surrit.com/"))
    {
        return Some(format!("https://surrit.com/{rest}"));
    }
    None
}

fn is_bare_surrit(url: &str) -> bool {
    url.starts_with("https://surrit.com/") || url.starts_with("http://surrit.com/")
}

fn is_c_surrit(url: &str) -> bool {
    url.starts_with("https://c.surrit.com/") || url.starts_with("http://c.surrit.com/")
}

/// Canonical variant identity key ignoring `surrit.com` vs `c.surrit.com` host prefix.
fn canonical_variant_key(url: &str) -> String {
    if let Some(rest) = url
        .strip_prefix("https://c.surrit.com/")
        .or_else(|| url.strip_prefix("http://c.surrit.com/"))
        .or_else(|| url.strip_prefix("https://surrit.com/"))
        .or_else(|| url.strip_prefix("http://surrit.com/"))
    {
        format!("surrit:{rest}")
    } else {
        url.to_string()
    }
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

fn resolve_url(page_url: &str, base_dir: &str, target: &str) -> String {
    if target.starts_with("http://") || target.starts_with("https://") {
        return target.to_string();
    }
    if target.starts_with('/')
        && let Some(origin) = origin_of(page_url)
    {
        return format!("{origin}{target}");
    }
    format!("{base_dir}{}", target.trim_start_matches("./"))
}

fn origin_of(url: &str) -> Option<&str> {
    let scheme_end = url.find("://")? + 3;
    match url[scheme_end..].find('/') {
        Some(idx) => Some(&url[..scheme_end + idx]),
        None => Some(url),
    }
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
}
