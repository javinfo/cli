//! Which upstream a stream came from, decided by the master URL — the link is
//! the only clue a session reliably carries.
//!
//! Both sources disguise their MPEG-TS segments, but not in the same way, and
//! the difference is not cosmetic:
//!
//! * **missav** — segments are `videoN.jpeg` under one CDN directory. The bytes
//!   are already clean TS, so relabelling the name is the entire fix.
//! * **sextb** — the master and its variants live on the turboviplay /
//!   turbosplayer hosts, but the segments are absolute, signed
//!   `lh3.googleusercontent.com/d/<id>=d` URLs, so there is no directory to
//!   append a name to. Every body is a real PNG with the TS payload behind it
//!   (the sync starts at 941 bytes). Needs a URL table *and* a byte strip.
//!
//! `Missav` is the fallback for anything unrecognised, so every link that works
//! today keeps its exact current path through the proxy.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Flavor {
    #[default]
    Missav,
    Sextb,
}

impl Flavor {
    /// Detection keys on the hosts that serve a playlist. `turboplays.click` is
    /// deliberately not one of them: that URL is the embed *page*, and a master
    /// pointing at it carries HTML rather than an m3u8.
    pub fn detect(master_url: &str) -> Self {
        if master_url.contains("turboviplay.com") || master_url.contains("turbosplayer.com") {
            Self::Sextb
        } else {
            Self::Missav
        }
    }

    /// Upstream CDNs reject a fetch that carries the wrong origin, and the
    /// disguise does not say which host a URL lives on — one session reaches the
    /// master, the variants and the segments on three different hosts. So the
    /// referer follows the URL: missav's CDN wants its own origin, and everything
    /// else is fetched with none, which is the request that returns the body
    /// rather than a `429`.
    pub fn referer_for(url: &str) -> Option<&'static str> {
        if url.contains("surrit.com") {
            Some(crate::util::http::REFERER)
        } else {
            None
        }
    }

    /// Master URLs to try, in preference order.
    ///
    /// Bare `surrit.com` is backed by an Alibaba Cloud OSS bucket answering
    /// uncached fetches with `403 BucketPunish`, while MissAV has been moving
    /// titles onto `c.surrit.com` (healthy origin). Because bare `surrit.com`
    /// still returns `200` from Cloudflare edge cache on many master playlists,
    /// trying `c.surrit.com` first moves migrated titles off the broken origin
    /// and falls back to the original URL when `c.surrit.com` 404s.
    pub fn master_candidates(master_url: &str) -> Vec<String> {
        if let Some(rest) = master_url
            .strip_prefix("https://surrit.com/")
            .or_else(|| master_url.strip_prefix("http://surrit.com/"))
        {
            vec![
                format!("https://c.surrit.com/{rest}"),
                master_url.to_string(),
            ]
        } else {
            vec![master_url.to_string()]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_sextb_from_either_turbo_host() {
        assert_eq!(
            Flavor::detect("https://cdn3.turboviplay.com/data/1ylxxx4yrz1k/1ylxxx4yrz1k.m3u8"),
            Flavor::Sextb
        );
        assert_eq!(
            Flavor::detect("https://g278.turbosplayer.com/file/d5a3c45a/master.m3u8"),
            Flavor::Sextb
        );
    }

    #[test]
    fn the_embed_page_is_not_a_playlist() {
        // The turboplays host serves HTML; only the derived CDN link is HLS.
        assert_eq!(
            Flavor::detect("https://turboplays.click/t/69b5bfeddf99e"),
            Flavor::Missav
        );
    }

    #[test]
    fn anything_else_stays_on_the_missav_path() {
        assert_eq!(
            Flavor::detect("https://surrit.com/abc-123/playlist.m3u8"),
            Flavor::Missav
        );
        assert_eq!(Flavor::detect(""), Flavor::Missav);
    }

    #[test]
    fn referer_follows_the_host_not_the_flavor() {
        assert_eq!(
            Flavor::referer_for("https://surrit.com/abc/1280x720/video.m3u8"),
            Some("https://missav.ws/")
        );
        assert_eq!(
            Flavor::referer_for("https://c.surrit.com/abc/1280x720/video.m3u8"),
            Some("https://missav.ws/")
        );
        // The turboviplay family, where a foreign Referer comes back `429`.
        assert_eq!(
            Flavor::referer_for("https://cdn.turboviplay.com/data3/a/a.m3u8"),
            None
        );
        assert_eq!(
            Flavor::referer_for("https://g278.turbosplayer.com/file/x/master.m3u8"),
            None
        );
        assert_eq!(
            Flavor::referer_for("https://lh3.googleusercontent.com/d/abc=d"),
            None
        );
    }

    #[test]
    fn prefers_c_surrit_before_bare_surrit() {
        assert_eq!(
            Flavor::master_candidates("https://surrit.com/abc-123/playlist.m3u8"),
            vec![
                "https://c.surrit.com/abc-123/playlist.m3u8",
                "https://surrit.com/abc-123/playlist.m3u8",
            ]
        );
        // Already on c.surrit.com or another host — untouched.
        assert_eq!(
            Flavor::master_candidates("https://c.surrit.com/abc-123/playlist.m3u8"),
            vec!["https://c.surrit.com/abc-123/playlist.m3u8"]
        );
        assert_eq!(
            Flavor::master_candidates("https://cdn.turboviplay.com/data3/a/a.m3u8"),
            vec!["https://cdn.turboviplay.com/data3/a/a.m3u8"]
        );
    }
}
