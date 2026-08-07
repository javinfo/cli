use regex::Regex;
use std::sync::LazyLock;

static STREAM_INF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"EXT-X-STREAM-INF:.*RESOLUTION=\d+x(\d+)").expect("stream-inf regex")
});

static JPEG_SEG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^(video\d+)\.jpe?g\s*$").expect("jpeg segment regex"));

static TS_SEG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^video\d+\.ts\s*$").expect("ts segment regex"));

/// Pick the best HLS variant with height ≤ `max_h`.
/// Falls back to the lowest height when nothing fits.
pub fn pick_variant(master_url: &str, master_text: &str, max_h: u32) -> String {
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
        return master_url.to_string();
    }

    let mut fit: Vec<_> = variants.iter().filter(|(h, _)| *h <= max_h).collect();
    if !fit.is_empty() {
        fit.sort_by_key(|b| std::cmp::Reverse(b.0));
        return fit[0].1.clone();
    }

    variants.sort_by_key(|a| a.0);
    variants[0].1.clone()
}

/// Relabel disguised MPEG-TS segments (`.jpeg` / `.jpg` → `.ts`).
pub fn rewrite_segment_names(playlist: &str) -> String {
    JPEG_SEG
        .replace_all(playlist, "$1.ts")
        .into_owned()
}

pub fn count_ts_segments(playlist: &str) -> usize {
    TS_SEG.find_iter(playlist).count()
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
        let url = pick_variant(
            "https://cdn.example/playlist.m3u8",
            MASTER,
            720,
        );
        assert_eq!(url, "https://cdn.example/720/video.m3u8");
    }

    #[test]
    fn handles_crlf_master() {
        let crlf = MASTER.replace('\n', "\r\n");
        let url = pick_variant("https://cdn.example/playlist.m3u8", &crlf, 1080);
        assert_eq!(url, "https://cdn.example/1080/video.m3u8");
    }

    #[test]
    fn falls_back_to_lowest_when_none_fit() {
        let url = pick_variant(
            "https://cdn.example/playlist.m3u8",
            MASTER,
            240,
        );
        assert_eq!(url, "https://cdn.example/360/video.m3u8");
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
}
