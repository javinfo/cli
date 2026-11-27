//! Resolve a DVD code → HLS stream playlist → ordered segment plan.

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

#[derive(Debug, Clone)]
pub struct SegmentSpec {
    pub index: usize,
    pub primary_url: String,
    pub alt_urls: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedHls {
    pub variant_url: String,
    pub height: Option<u32>,
    pub duration_secs: f64,
    pub segments: Vec<SegmentSpec>,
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

/// Fetch master + variant playlists and produce an ordered segment plan.
pub async fn resolve_hls(
    http: &Client,
    master_url: &str,
    max_height: u32,
) -> Result<ResolvedHls> {
    let candidates = Flavor::master_candidates(master_url);
    let mut last_err: Option<color_eyre::eyre::Report> = None;

    for cand in candidates {
        let mut cand_master = cand;
        let mut master_txt =
            match fetch_text(http, &cand_master, Flavor::referer_for(&cand_master)).await {
                Ok(txt) => txt,
                Err(e) => {
                    debug!(candidate = %cand_master, "master unavailable, trying next: {e}");
                    last_err = Some(e);
                    continue;
                }
            };

        let mut cand_flavor = Flavor::detect(&cand_master);
        if !hls::is_playlist(&master_txt) {
            let Some(found) = hls::embedded_playlist(&master_txt).map(str::to_string) else {
                last_err = Some(eyre!(
                    "{cand_master} is not a playlist and carries no stream link — the stream may have expired"
                ));
                continue;
            };
            cand_flavor = Flavor::detect(&found);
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

        let ranked_with_heights = rank_variants_with_heights(&cand_master, &master_txt, max_height);
        let ranked_urls: Vec<String> = ranked_with_heights.iter().map(|(_, u)| u.clone()).collect();

        for (height, url) in &ranked_with_heights {
            match fetch_text(http, url, Flavor::referer_for(url)).await {
                Ok(txt) if hls::is_playlist(&txt) => {
                    return build_plan(cand_flavor, url, *height, &txt, &ranked_urls);
                }
                Ok(_) => {
                    debug!(variant = %url, "variant response was not an HLS playlist, trying next");
                }
                Err(e) => {
                    debug!(variant = %url, "variant unavailable, trying next: {e}");
                }
            }
        }

        last_err = Some(eyre!(
            "no variant of {cand_master} could be fetched ({} tried) — the stream may have expired",
            ranked_with_heights.len()
        ));
    }

    Err(last_err.unwrap_or_else(|| eyre!("could not resolve playlist {master_url}")))
}

fn build_plan(
    flavor: Flavor,
    variant_url: &str,
    height: Option<u32>,
    playlist: &str,
    ranked_urls: &[String],
) -> Result<ResolvedHls> {
    for line in playlist.lines() {
        let trimmed = line.trim();
        if let Some(caps) = EXT_X_KEY_ENCRYPTED.captures(trimmed) {
            let method = &caps[1];
            if !method.eq_ignore_ascii_case("NONE") {
                bail!("encrypted HLS streams (EXT-X-KEY METHOD={method}) are not supported yet");
            }
        }
    }

    let primary_base = hls::dirname(variant_url);
    let alts = match flavor {
        Flavor::Missav => hls::alt_bases(ranked_urls, &primary_base),
        Flavor::Sextb => Vec::new(),
    };

    let mut duration_secs = 0.0_f64;
    let mut segments = Vec::new();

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

        let primary_url = resolve_url(variant_url, &primary_base, line);
        let alt_urls = if matches!(flavor, Flavor::Missav) && !line.starts_with("http") {
            let rel = line.trim_start_matches("./");
            alts.iter().map(|base| format!("{base}{rel}")).collect()
        } else {
            Vec::new()
        };

        segments.push(SegmentSpec {
            index: segments.len(),
            primary_url,
            alt_urls,
        });
    }

    if segments.is_empty() {
        bail!("HLS playlist {variant_url} contains no media segments");
    }

    Ok(ResolvedHls {
        variant_url: variant_url.to_string(),
        height,
        duration_secs,
        segments,
    })
}

/// Rank variants like `hls::rank_variants`, preserving each variant's declared height.
pub fn rank_variants_with_heights(
    master_url: &str,
    master_text: &str,
    max_h: u32,
) -> Vec<(Option<u32>, String)> {
    let base = hls::dirname(master_url);
    let lines: Vec<&str> = master_text.lines().collect();
    let mut variants: Vec<(u32, String)> = Vec::new();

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
        variants.push((h, url));
    }

    if variants.is_empty() {
        return vec![(None, master_url.to_string())];
    }

    let (mut fit, mut over): (Vec<_>, Vec<_>) =
        variants.into_iter().partition(|(h, _)| *h <= max_h);
    fit.sort_by_key(|(h, _)| std::cmp::Reverse(*h));
    over.sort_by_key(|(h, _)| *h);

    fit.into_iter()
        .chain(over)
        .map(|(h, url)| (Some(h), url))
        .collect()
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
    fn builds_missav_plan_with_alt_urls_and_duration() {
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
        let ranked = vec![
            "https://c.surrit.com/id/720p/video.m3u8".to_string(),
            "https://c.surrit.com/id/480p/video.m3u8".to_string(),
        ];
        let plan = build_plan(
            Flavor::Missav,
            "https://c.surrit.com/id/720p/video.m3u8",
            Some(720),
            playlist,
            &ranked,
        )
        .unwrap();

        assert_eq!(plan.height, Some(720));
        assert!((plan.duration_secs - 7.5).abs() < 1e-6);
        assert_eq!(plan.segments.len(), 2);
        assert_eq!(
            plan.segments[0].primary_url,
            "https://c.surrit.com/id/720p/video0.jpeg"
        );
        assert_eq!(
            plan.segments[0].alt_urls,
            vec!["https://c.surrit.com/id/480p/video0.jpeg"]
        );
    }

    #[test]
    fn builds_sextb_plan_with_absolute_urls_and_no_alts() {
        let playlist = "\
#EXTM3U
#EXTINF:5.0,
https://lh3.googleusercontent.com/d/abc=d
#EXTINF:5.0,
https://lh3.googleusercontent.com/d/def=d
";
        let plan = build_plan(
            Flavor::Sextb,
            "https://cdn.turboviplay.com/data3/x/x.m3u8",
            Some(1080),
            playlist,
            &[],
        )
        .unwrap();

        assert_eq!(plan.segments.len(), 2);
        assert_eq!(
            plan.segments[0].primary_url,
            "https://lh3.googleusercontent.com/d/abc=d"
        );
        assert!(plan.segments[0].alt_urls.is_empty());
    }

    #[test]
    fn rejects_encrypted_playlists() {
        let playlist = "\
#EXTM3U
#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"
#EXTINF:4.0,
seg0.ts
";
        let err = build_plan(
            Flavor::Missav,
            "https://cdn.example/video.m3u8",
            None,
            playlist,
            &[],
        )
        .unwrap_err();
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
}
