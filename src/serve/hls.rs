use regex::Regex;
use std::sync::LazyLock;

static STREAM_INF_HEIGHT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"RESOLUTION=\d+x(\d+)").expect("stream-inf height regex"));

static STREAM_INF_BANDWIDTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[,:\s])BANDWIDTH=(\d+)").expect("stream-inf bandwidth regex")
});

static EXT_X_KEY_ENCRYPTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^#EXT-X-KEY:.*METHOD=([^,\s]+)").expect("ext-x-key regex"));

static JPEG_SEG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^(video\d+)\.jpe?g\s*$").expect("jpeg segment regex"));

static MISSAV_SEG_EXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^video\d+\.(jpe?g)\s*$").expect("missav seg ext regex"));

static TS_SEG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^video\d+\.ts\s*$").expect("ts segment regex"));

static EMBED_M3U8: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"https?://[^\s"'\\<>]+\.m3u8[^\s"'\\<>]*"#).expect("embed playlist regex")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedVariant {
    pub height: Option<u32>,
    pub bandwidth: u64,
    pub url: String,
}

/// Rank the HLS variants by preference: fitting known heights descending
/// (`height DESC, bandwidth DESC`), then unknown-height entries by
/// `bandwidth DESC`, then over-cap variants (`height ASC, bandwidth DESC`).
///
/// A list rather than one pick because a master routinely advertises variants
/// that are already gone — sextb's 1080 link 404s on titles whose 720 and 480
/// links serve fine — so the caller walks down until a fetch succeeds.
pub fn rank_variants(master_url: &str, master_text: &str, max_h: u32) -> Vec<String> {
    rank_variants_with_meta(master_url, master_text, max_h)
        .into_iter()
        .map(|v| v.url)
        .collect()
}

pub fn rank_variants_with_meta(
    master_url: &str,
    master_text: &str,
    max_h: u32,
) -> Vec<RankedVariant> {
    let base = dirname(master_url);
    // `lines()` handles both LF and CRLF; splitting on ['\r','\n'] would leave an
    // empty token between \r and \n and push each variant URL to i+2, skipping it.
    let lines: Vec<&str> = master_text.lines().collect();
    let mut variants: Vec<RankedVariant> = Vec::new();

    for i in 0..lines.len() {
        let line = lines[i].trim();
        if !line.starts_with("#EXT-X-STREAM-INF:") {
            continue;
        }
        let height = STREAM_INF_HEIGHT
            .captures(line)
            .and_then(|caps| caps[1].parse::<u32>().ok());
        let bandwidth = STREAM_INF_BANDWIDTH
            .captures(line)
            .and_then(|caps| caps[1].parse::<u64>().ok())
            .unwrap_or(0);
        let next = lines.get(i + 1).map(|s| s.trim()).unwrap_or("");
        if next.is_empty() || next.starts_with('#') {
            continue;
        }
        let url = resolve_url(master_url, &base, next);
        variants.push(RankedVariant {
            height,
            bandwidth,
            url,
        });
    }

    if variants.is_empty() {
        return vec![RankedVariant {
            height: None,
            bandwidth: 0,
            url: master_url.to_string(),
        }];
    }

    sort_ranked_variants(&mut variants, max_h);
    variants
}

pub fn sort_ranked_variants(variants: &mut [RankedVariant], max_h: u32) {
    variants.sort_by_key(|a| variant_sort_key(a, max_h));
}

fn variant_sort_key(
    v: &RankedVariant,
    max_h: u32,
) -> (u8, std::cmp::Reverse<u32>, u32, std::cmp::Reverse<u64>) {
    match v.height {
        Some(h) if h <= max_h => (0, std::cmp::Reverse(h), 0, std::cmp::Reverse(v.bandwidth)),
        None => (1, std::cmp::Reverse(0), 0, std::cmp::Reverse(v.bandwidth)),
        Some(h) => (2, std::cmp::Reverse(0), h, std::cmp::Reverse(v.bandwidth)),
    }
}

/// Resolve an absolute, root-relative (`/path`), protocol-relative, or
/// directory-relative URL against `page_url`.
pub fn resolve_url(page_url: &str, base_dir: &str, target: &str) -> String {
    if let Some(joined) = reqwest::Url::parse(page_url)
        .ok()
        .and_then(|u| u.join(target).ok())
    {
        return joined.into();
    }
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

pub fn origin_of(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url).ok()?;
    u.origin()
        .is_tuple()
        .then(|| u.origin().ascii_serialization())
}

/// Return a reason when a media playlist requires unsupported HLS features:
/// encrypted segments (`EXT-X-KEY` with `METHOD != NONE`) or fMP4 init segments
/// (`EXT-X-MAP:`).
pub fn unsupported_playlist_reason(playlist: &str) -> Option<String> {
    for line in playlist.lines() {
        let trimmed = line.trim();
        if let Some(caps) = EXT_X_KEY_ENCRYPTED.captures(trimmed) {
            let method = &caps[1];
            if !method.eq_ignore_ascii_case("NONE") {
                return Some(format!(
                    "encrypted HLS streams (EXT-X-KEY METHOD={method}) are not supported yet"
                ));
            }
        }
        if trimmed
            .get(..11)
            .is_some_and(|p| p.eq_ignore_ascii_case("#EXT-X-MAP:"))
        {
            return Some(
                "fMP4 HLS streams (EXT-X-MAP init segments) are not supported yet".to_string(),
            );
        }
    }
    None
}

/// Detect whether a MissAV playlist uses `.jpg` or `.jpeg` segment names.
pub fn detect_missav_seg_ext(playlist: &str) -> String {
    match MISSAV_SEG_EXT.captures(playlist) {
        Some(caps) if caps[1].eq_ignore_ascii_case("jpg") => ".jpg".to_string(),
        _ => ".jpeg".to_string(),
    }
}

/// True when `buf` looks like valid MPEG-TS (at least one 188-byte packet
/// starting with `0x47`, or a disguised header followed by consecutive sync bytes).
pub fn has_valid_ts_prefix(buf: &[u8]) -> bool {
    (buf.len() >= 188 && buf[0] == 0x47) || fake_header_len(buf) > 0
}

/// True when a fetched body is an HLS playlist rather than a page.
pub fn is_playlist(body: &str) -> bool {
    body.trim_start().starts_with("#EXTM3U")
}

/// Pull the playlist URL out of a player embed page.
///
/// sextb hands out `turboplays.click/t/<id>` links for many titles: an HTML page
/// whose jwplayer config carries the only live CDN playlist (the `data3/<id>`
/// link, which is a different id from the one in the page URL). Without this the
/// proxy would hand a player 73 KB of HTML.
pub fn embedded_playlist(page: &str) -> Option<&str> {
    EMBED_M3U8.find(page).map(|m| m.as_str())
}

/// Relabel disguised MPEG-TS segments (`.jpeg` / `.jpg` → `.ts`).
pub fn rewrite_segment_names(playlist: &str) -> String {
    JPEG_SEG.replace_all(playlist, "$1.ts").into_owned()
}

/// Rewrite media playlist segments (absolute, root-relative, or relative)
/// into local `videoN.ts` names, returning the resolved URL table indexed by N.
///
/// Emitting the same `videoN.ts` shape missav produces keeps the router's
/// segment route and `count_ts_segments` working unchanged.
pub fn rewrite_segments_to_table(playlist: &str, variant_url: &str) -> (String, Vec<String>) {
    let base_dir = dirname(variant_url);
    let mut urls: Vec<String> = Vec::new();
    let mut out = String::with_capacity(playlist.len());

    for line in playlist.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            out.push_str(&format!("video{}.ts", urls.len()));
            urls.push(resolve_url(variant_url, &base_dir, trimmed));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }

    (out, urls)
}

/// Length of a fake image header sitting in front of MPEG-TS payload, or 0 when
/// the buffer is already clean TS.
///
/// sextb serves each segment as a real PNG with the TS glued on behind it — the
/// sync starts 941 bytes in, on every segment sampled. The prefix is scanned
/// rather than assumed: it is the upstream's choice, not a contract. The scan
/// requires five consecutive 188-byte packets to start with 0x47, so a stray
/// 0x47 *inside* the PNG cannot be mistaken for the sync point.
pub fn fake_header_len(buf: &[u8]) -> usize {
    if buf.first() == Some(&0x47) {
        return 0;
    }
    let limit = buf.len().saturating_sub(188 * 4 + 1).min(8_000);
    (0..limit)
        .find(|&j| (0..5).all(|n| buf.get(j + 188 * n) == Some(&0x47)))
        .unwrap_or(0)
}

/// Index N out of a `videoN.ts` segment name.
pub fn segment_index(file: &str) -> Option<usize> {
    file.strip_prefix("video")?
        .strip_suffix(".ts")?
        .parse()
        .ok()
}

pub fn count_ts_segments(playlist: &str) -> usize {
    TS_SEG.find_iter(playlist).count()
}

/// Standard 188-byte MPEG-TS null packet (PID `0x1FFF`, ISO/IEC 13818-1).
///
/// Returned only as a bounded skip when every quality variant of an unmigrated
/// `surrit.com` title returns Alibaba OSS `BucketPunish` for an isolated
/// evicted segment, so VLC/mpv advance past the 4-second hole instead of
/// aborting playback or breaking seeks.
pub const TS_NULL_PACKET: [u8; 188] = {
    let mut pkt = [0xFFu8; 188];
    pkt[0] = 0x47;
    pkt[1] = 0x1F;
    pkt[2] = 0xFF;
    pkt[3] = 0x10;
    pkt
};

/// True when an upstream 403 body is Alibaba Cloud OSS `BucketPunish`.
pub fn is_bucket_punish(body: &[u8]) -> bool {
    body.windows(b"BucketPunish".len())
        .any(|w| w == b"BucketPunish")
}

/// True when an upstream 403 body indicates the object is missing at origin
/// (Alibaba Cloud OSS `BucketPunish` or `AccessDenied`).
pub fn is_hard_origin_missing(body: &[u8]) -> bool {
    is_bucket_punish(body)
        || body
            .windows(b"AccessDenied".len())
            .any(|w| w == b"AccessDenied")
}

/// Alternate variant base directories from a ranked variant list, preserving
/// preference order and excluding `primary_base` and duplicates.
pub fn alt_bases(ranked_variants: &[String], primary_base: &str) -> Vec<String> {
    let mut out = Vec::new();
    for url in ranked_variants {
        let dir = dirname(url);
        if dir != primary_base && !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

/// Directory portion of a URL (everything up to and including the last `/`
/// before any `?` or `#`, and after `://`).
pub fn dirname(url: &str) -> String {
    let without_qf = url.split(['?', '#']).next().unwrap_or(url);
    let path_start = without_qf.find("://").map(|i| i + 3).unwrap_or(0);
    match without_qf[path_start..].rfind('/') {
        Some(rel) => without_qf[..=path_start + rel].to_string(),
        None if path_start > 0 => format!("{without_qf}/"),
        None => without_qf.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = r#"#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360
360/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1400000,RESOLUTION=1280x720
720/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=2800000,RESOLUTION=1920x1080
1080/video.m3u8
"#;

    #[test]
    fn picks_highest_not_exceeding_max() {
        let urls = rank_variants("https://cdn.example/playlist.m3u8", MASTER, 720);
        assert_eq!(urls[0], "https://cdn.example/720/video.m3u8");
    }

    #[test]
    fn handles_crlf_master() {
        let crlf = MASTER.replace('\n', "\r\n");
        let urls = rank_variants("https://cdn.example/playlist.m3u8", &crlf, 1080);
        assert_eq!(urls[0], "https://cdn.example/1080/video.m3u8");
    }

    #[test]
    fn falls_back_to_lowest_when_none_fit() {
        let urls = rank_variants("https://cdn.example/playlist.m3u8", MASTER, 240);
        assert_eq!(urls[0], "https://cdn.example/360/video.m3u8");
    }

    #[test]
    fn ranks_every_variant_so_a_dead_one_can_be_skipped() {
        // A dead 1080 leaves 720 then 360 to try, in that order.
        let urls = rank_variants("https://cdn.example/playlist.m3u8", MASTER, 1080);
        assert_eq!(
            urls,
            vec![
                "https://cdn.example/1080/video.m3u8",
                "https://cdn.example/720/video.m3u8",
                "https://cdn.example/360/video.m3u8",
            ]
        );
        // Over-cap variants stay available, shortest first, behind every fit.
        let capped = rank_variants("https://cdn.example/playlist.m3u8", MASTER, 360);
        assert_eq!(
            capped,
            vec![
                "https://cdn.example/360/video.m3u8",
                "https://cdn.example/720/video.m3u8",
                "https://cdn.example/1080/video.m3u8",
            ]
        );
        // A master with no variants is its own only candidate.
        assert_eq!(
            rank_variants("https://cdn.example/playlist.m3u8", "#EXTM3U\n", 1080),
            vec!["https://cdn.example/playlist.m3u8"]
        );
    }

    #[test]
    fn rewrites_jpeg_segments() {
        let body = "#EXTM3U\nvideo0.jpeg\nvideo1.jpg\n";
        let out = rewrite_segment_names(body);
        assert!(out.contains("video0.ts"));
        assert!(out.contains("video1.ts"));
        assert!(!out.contains(".jpeg"));
        assert!(!out.contains(".jpg"));
    }

    #[test]
    fn counts_ts_lines() {
        let body = "video0.ts\n#EXTINF\nvideo1.ts\n";
        assert_eq!(count_ts_segments(body), 2);
    }

    // Shape of a real sextb variant playlist: absolute, signed, on a foreign host.
    const SEXTB: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:5.000000,\n\
https://lh3.googleusercontent.com/d/1RhykhFPtJiuL1gGZSDYmI_XwcYM1QLg8=d\n\
#EXTINF:5.000000,\n\
https://lh3.googleusercontent.com/d/183IFbQf2EkYRvZ0lmtbH5VTmwK-du5XG=d\n";

    #[test]
    fn segments_become_local_names_and_a_resolved_url_table() {
        let (body, urls) =
            rewrite_segments_to_table(SEXTB, "https://cdn.turboviplay.com/data3/a/a.m3u8");
        assert!(body.contains("video0.ts"));
        assert!(body.contains("video1.ts"));
        assert!(
            !body.contains("googleusercontent"),
            "upstream URLs must not leak to the player"
        );
        assert_eq!(urls.len(), 2);
        assert!(
            urls[0].ends_with("1QLg8=d"),
            "the signed suffix must survive"
        );
        // The router and the meta line both count on this staying `videoN.ts`.
        assert_eq!(count_ts_segments(&body), 2);
    }

    #[test]
    fn segment_table_rewrite_keeps_directives_and_resolves_relative_urls() {
        let (body, _) =
            rewrite_segments_to_table(SEXTB, "https://cdn.turboviplay.com/data3/a/a.m3u8");
        assert!(body.contains("#EXT-X-TARGETDURATION:5"));
        assert_eq!(body.matches("#EXTINF:5.000000,").count(), 2);

        let mixed = "#EXTM3U\n\
#EXT-X-TARGETDURATION:4\n\
#EXTINF:4.0,\n\
seg_00000.png\n\
#EXTINF:4.0,\n\
./seg_00001.png\n\
#EXTINF:4.0,\n\
/other/seg_00002.png\n\
#EXTINF:4.0,\n\
https://cdn.example/abs/seg_00003.png?sig=1\n";
        let (rewritten, urls) =
            rewrite_segments_to_table(mixed, "https://edge1.f4s.top/hls/abc/playlist.txt");
        assert_eq!(count_ts_segments(&rewritten), 4);
        assert!(rewritten.contains("video0.ts"));
        assert!(rewritten.contains("video1.ts"));
        assert!(rewritten.contains("video2.ts"));
        assert!(rewritten.contains("video3.ts"));
        assert!(!rewritten.contains("seg_00000.png"));
        assert_eq!(
            urls,
            vec![
                "https://edge1.f4s.top/hls/abc/seg_00000.png",
                "https://edge1.f4s.top/hls/abc/seg_00001.png",
                "https://edge1.f4s.top/other/seg_00002.png",
                "https://cdn.example/abs/seg_00003.png?sig=1",
            ]
        );
    }

    #[test]
    fn strips_a_png_header_but_leaves_clean_ts_alone() {
        // 1x1 PNG signature + IHDR, then TS packets on a 188-byte stride.
        let mut buf = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        buf.resize(230, 0x00);
        for n in 0..6 {
            buf.resize(230 + n * 188, 0x11);
            buf.push(0x47);
            buf.resize(230 + n * 188 + 188, 0x11);
        }
        assert_eq!(fake_header_len(&buf), 230);

        let clean = {
            let mut v = Vec::new();
            for _ in 0..6 {
                v.push(0x47);
                v.resize(v.len() + 187, 0x00);
            }
            v
        };
        assert_eq!(fake_header_len(&clean), 0);
    }

    #[test]
    fn a_stray_0x47_inside_the_header_is_not_a_sync_point() {
        let mut buf = vec![0x89, 0x50, 0x4e, 0x47];
        buf.push(0x47); // decoy, not on a 188-byte stride
        buf.resize(100, 0x00);
        for n in 0..6 {
            buf.resize(100 + n * 188, 0x11);
            buf.push(0x47);
            buf.resize(100 + n * 188 + 188, 0x11);
        }
        assert_eq!(fake_header_len(&buf), 100);
    }

    #[test]
    fn unrecognisable_payload_is_left_untouched() {
        assert_eq!(fake_header_len(&[0u8; 50]), 0);
        assert_eq!(fake_header_len(&[]), 0);
    }

    #[test]
    fn finds_the_playlist_inside_an_embed_page() {
        // Shape of the turboplays page: the link sits in the jwplayer setup call,
        // after a poster URL that must not be mistaken for it.
        let page = r#"<html><body><script>
            jwplayer("v").setup({image:"https://cdn001.imggle.net/cover-player.jpg",
            sources:[{file:"https://cdn.turboviplay.com/data3/69b5bf444ed48/69b5bf444ed48.m3u8"}]});
            </script></body></html>"#;
        assert_eq!(
            embedded_playlist(page),
            Some("https://cdn.turboviplay.com/data3/69b5bf444ed48/69b5bf444ed48.m3u8")
        );
        assert_eq!(embedded_playlist("<html>no player here</html>"), None);
    }

    #[test]
    fn tells_a_playlist_from_a_page() {
        assert!(is_playlist("#EXTM3U\n#EXT-X-VERSION:3\n"));
        assert!(is_playlist("\n  #EXTM3U\n"));
        assert!(!is_playlist("<html><head><title>404</title>"));
    }

    #[test]
    fn parses_the_segment_index() {
        assert_eq!(segment_index("video0.ts"), Some(0));
        assert_eq!(segment_index("video137.ts"), Some(137));
        assert_eq!(segment_index("video0.jpeg"), None);
        assert_eq!(segment_index("nope.ts"), None);
    }

    #[test]
    fn collects_alt_bases_excluding_primary_and_dupes() {
        let ranked = vec![
            "https://surrit.com/id/480p/video.m3u8".to_string(),
            "https://surrit.com/id/360p/video.m3u8".to_string(),
            "https://surrit.com/id/720p/video.m3u8".to_string(),
            "https://surrit.com/id/1080p/video.m3u8".to_string(),
            "https://surrit.com/id/480p/other.m3u8".to_string(),
        ];
        assert_eq!(
            alt_bases(&ranked, "https://surrit.com/id/720p/"),
            vec![
                "https://surrit.com/id/480p/",
                "https://surrit.com/id/360p/",
                "https://surrit.com/id/1080p/",
            ]
        );
    }

    #[test]
    fn detects_oss_bucket_punish_body() {
        let xml = b"<?xml version=\"1.0\"?><Error><Code>BucketPunish</Code></Error>";
        assert!(is_bucket_punish(xml));
        assert!(is_hard_origin_missing(xml));
        assert!(!is_bucket_punish(b"<html>403 Forbidden</html>"));
        assert!(!is_bucket_punish(b""));
    }

    #[test]
    fn detects_access_denied_as_hard_origin_missing() {
        let xml = b"<?xml version=\"1.0\"?><Error><Code>AccessDenied</Code></Error>";
        assert!(!is_bucket_punish(xml));
        assert!(is_hard_origin_missing(xml));
        assert!(!is_hard_origin_missing(b"<html>403 Forbidden</html>"));
    }

    #[test]
    fn ranks_variants_with_bandwidth_tiebreak_missing_resolution_and_root_relative_url() {
        let master = r#"#EXTM3U
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=5000000,BANDWIDTH=1200000,RESOLUTION=1280x720
/720-low/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1280x720
720-high/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=900000
audio-or-unknown-low/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3000000
audio-or-unknown-high/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1500000,RESOLUTION=1920x1080
1080-low/video.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=4500000,RESOLUTION=1920x1080
1080-high/video.m3u8
"#;
        let urls = rank_variants("https://cdn.example/a/playlist.m3u8", master, 720);
        assert_eq!(
            urls,
            vec![
                "https://cdn.example/a/720-high/video.m3u8",
                "https://cdn.example/720-low/video.m3u8",
                "https://cdn.example/a/audio-or-unknown-high/video.m3u8",
                "https://cdn.example/a/audio-or-unknown-low/video.m3u8",
                "https://cdn.example/a/1080-high/video.m3u8",
                "https://cdn.example/a/1080-low/video.m3u8",
            ]
        );
    }

    #[test]
    fn rejects_encrypted_and_ext_x_map_playlists() {
        assert_eq!(
            unsupported_playlist_reason("#EXTM3U\n#EXT-X-KEY:METHOD=NONE\nseg.ts\n"),
            None
        );
        assert!(
            unsupported_playlist_reason("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\nseg.ts\n")
                .unwrap()
                .contains("AES-128")
        );
        assert!(
            unsupported_playlist_reason("#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\nseg.m4s\n")
                .unwrap()
                .contains("EXT-X-MAP")
        );
    }

    #[test]
    fn detects_missav_segment_extension_and_ts_prefix() {
        assert_eq!(detect_missav_seg_ext("#EXTM3U\nvideo0.jpg\n"), ".jpg");
        assert_eq!(detect_missav_seg_ext("#EXTM3U\nvideo0.JPG\r\n"), ".jpg");
        assert_eq!(detect_missav_seg_ext("#EXTM3U\nvideo0.jpeg\n"), ".jpeg");
        assert_eq!(detect_missav_seg_ext("#EXTM3U\n"), ".jpeg");

        let mut ts = vec![0x47u8];
        ts.resize(188, 0);
        assert!(has_valid_ts_prefix(&ts));
        assert!(!has_valid_ts_prefix(&ts[..100]));
        assert!(!has_valid_ts_prefix(b"not-a-ts-segment"));
    }

    #[test]
    fn null_packet_is_valid_188_byte_ts_sync() {
        assert_eq!(TS_NULL_PACKET.len(), 188);
        assert_eq!(&TS_NULL_PACKET[..4], &[0x47, 0x1F, 0xFF, 0x10]);
        assert!(TS_NULL_PACKET[4..].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn resolves_crlf_dotdot_scheme_relative_uppercase_query_and_byterange() {
        let playlist = "#EXTM3U\r\n\
#EXT-X-VERSION:4\r\n\
#EXT-X-BYTERANGE:1024@0\r\n\
#EXTINF:4.0,\r\n\
../seg_00000.png\r\n\
#EXT-X-BYTERANGE:2048@1024\r\n\
#EXTINF:4.0,\r\n\
//cdn.f4s.top/seg.png\r\n\
#EXTINF:4.0,\r\n\
HTTPS://CDN.EXAMPLE/abs/seg_00002.png?sig=1\r\n\
#EXTINF:4.0,\r\n\
seg_00003.png\r\n";
        let variant_url = "https://edge1.f4s.top/hls/abc/playlist.txt?r=https://sextb.net/&sig=a/b";
        assert_eq!(dirname(variant_url), "https://edge1.f4s.top/hls/abc/");
        assert_eq!(dirname("https://host?id=1"), "https://host/");

        let (rewritten, urls) = rewrite_segments_to_table(playlist, variant_url);
        assert!(rewritten.contains("#EXT-X-BYTERANGE:1024@0\n"));
        assert!(rewritten.contains("#EXT-X-BYTERANGE:2048@1024\n"));
        assert!(!rewritten.contains('\r'));
        assert_eq!(count_ts_segments(&rewritten), 4);
        assert_eq!(
            urls,
            vec![
                "https://edge1.f4s.top/hls/seg_00000.png",
                "https://cdn.f4s.top/seg.png",
                "https://cdn.example/abs/seg_00002.png?sig=1",
                "https://edge1.f4s.top/hls/abc/seg_00003.png",
            ]
        );
    }

    #[test]
    fn origin_of_strips_userinfo_and_query() {
        assert_eq!(
            origin_of("https://user:pass@f4splay.vip:443/e/123").as_deref(),
            Some("https://f4splay.vip")
        );
        assert_eq!(
            origin_of("https://host?id=1").as_deref(),
            Some("https://host")
        );
        assert_eq!(origin_of("file:///tmp/playlist.m3u8"), None);
        assert_eq!(origin_of("not-a-url"), None);
    }
}
