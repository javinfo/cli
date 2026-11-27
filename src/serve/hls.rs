use regex::Regex;
use std::sync::LazyLock;

static STREAM_INF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"EXT-X-STREAM-INF:.*RESOLUTION=\d+x(\d+)").expect("stream-inf regex")
});

static JPEG_SEG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^(video\d+)\.jpe?g\s*$").expect("jpeg segment regex"));

static TS_SEG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^video\d+\.ts\s*$").expect("ts segment regex"));

static EMBED_M3U8: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"https?://[^\s"'\\<>]+\.m3u8[^\s"'\\<>]*"#).expect("embed playlist regex")
});

/// Rank the HLS variants by preference: the tallest that fits `max_h` first,
/// then the shorter fits, then anything over the cap shortest-first.
///
/// A list rather than one pick because a master routinely advertises variants
/// that are already gone — sextb's 1080 link 404s on titles whose 720 and 480
/// links serve fine — so the caller walks down until a fetch succeeds.
pub fn rank_variants(master_url: &str, master_text: &str, max_h: u32) -> Vec<String> {
    let base = dirname(master_url);
    // `lines()` handles both LF and CRLF; splitting on ['\r','\n'] would leave an
    // empty token between \r and \n and push each variant URL to i+2, skipping it.
    let lines: Vec<&str> = master_text.lines().collect();
    let mut variants: Vec<(u32, String)> = Vec::new();

    for i in 0..lines.len() {
        let Some(caps) = STREAM_INF.captures(lines[i]) else {
            continue;
        };
        let h: u32 = caps[1].parse().unwrap_or(0);
        let next = lines.get(i + 1).map(|s| s.trim()).unwrap_or("");
        if next.is_empty() || next.starts_with('#') {
            continue;
        }
        let url = if next.starts_with("http") {
            next.to_string()
        } else {
            format!("{base}{next}")
        };
        variants.push((h, url));
    }

    if variants.is_empty() {
        return vec![master_url.to_string()];
    }

    let (mut fit, mut over): (Vec<_>, Vec<_>) =
        variants.into_iter().partition(|(h, _)| *h <= max_h);
    fit.sort_by_key(|(h, _)| std::cmp::Reverse(*h));
    over.sort_by_key(|(h, _)| *h);

    fit.into_iter().chain(over).map(|(_, url)| url).collect()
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
    JPEG_SEG
        .replace_all(playlist, "$1.ts")
        .into_owned()
}

/// Rewrite a playlist whose segments are **absolute** URLs into local
/// `videoN.ts` names, returning the URL table indexed by N.
///
/// sextb's segments sit on googleusercontent rather than beside the playlist,
/// each with its own signed query string, so there is no shared directory to
/// append a name to — the resolved URLs have to be carried in the session
/// instead. Emitting the same `videoN.ts` shape missav produces keeps the
/// router's segment route and `count_ts_segments` working unchanged.
pub fn rewrite_absolute_segments(playlist: &str) -> (String, Vec<String>) {
    let mut urls: Vec<String> = Vec::new();
    let mut out = String::with_capacity(playlist.len());

    for line in playlist.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') && trimmed.starts_with("http") {
            out.push_str(&format!("video{}.ts", urls.len()));
            urls.push(trimmed.to_string());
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

/// Directory portion of a URL (everything up to and including the last `/`).
pub fn dirname(url: &str) -> String {
    match url.rfind('/') {
        Some(i) => url[..=i].to_string(),
        None => url.to_string(),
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
    fn absolute_segments_become_local_names_and_a_url_table() {
        let (body, urls) = rewrite_absolute_segments(SEXTB);
        assert!(body.contains("video0.ts"));
        assert!(body.contains("video1.ts"));
        assert!(!body.contains("googleusercontent"), "upstream URLs must not leak to the player");
        assert_eq!(urls.len(), 2);
        assert!(urls[0].ends_with("1QLg8=d"), "the signed suffix must survive");
        // The router and the meta line both count on this staying `videoN.ts`.
        assert_eq!(count_ts_segments(&body), 2);
    }

    #[test]
    fn absolute_rewrite_keeps_directives_and_ignores_comments() {
        let (body, _) = rewrite_absolute_segments(SEXTB);
        assert!(body.contains("#EXT-X-TARGETDURATION:5"));
        assert_eq!(body.matches("#EXTINF:5.000000,").count(), 2);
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
        assert!(!is_bucket_punish(b"<html>403 Forbidden</html>"));
        assert!(!is_bucket_punish(b""));
    }

    #[test]
    fn null_packet_is_valid_188_byte_ts_sync() {
        assert_eq!(TS_NULL_PACKET.len(), 188);
        assert_eq!(&TS_NULL_PACKET[..4], &[0x47, 0x1F, 0xFF, 0x10]);
        assert!(TS_NULL_PACKET[4..].iter().all(|&b| b == 0xFF));
    }
}
