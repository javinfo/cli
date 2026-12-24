//! Which upstream a stream came from, decided by the master URL — the link is
//! the only clue a session reliably carries.
//!
//! Both sources disguise their MPEG-TS segments, but not in the same way, and
//! the difference is not cosmetic:
//!
//! * **missav** — segments are `videoN.jpeg` under one CDN directory. The bytes
//!   are already clean TS, so relabelling the name is the entire fix.
//! * **sextb** — served via F4Stream (`f4scdn.com` / `f4splay.vip` / `f4s.top`,
//!   whose relative `seg_NNNNN.png` segments carry clean MPEG-TS and require
//!   `Origin`/`Referer: https://f4splay.vip`) or legacy Turbo hosts whose
//!   segments were absolute PNG-disguised URLs. Needs a URL table *and* a
//!   byte-strip check (`fake_header_len`, O(1) no-op on clean TS).
//!
//! `Missav` is the fallback for anything unrecognised, so every link that works
//! today keeps its exact current path through the proxy.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::util::http::{self, RequestHeaders};

const DEFAULT_SWITCH_AFTER_403: u32 = 4;

pub(crate) fn host_is_or_sub(host: &str, domain: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == domain
        || lower.strip_suffix(domain).is_some_and(|prefix| {
            prefix.len() > 1
                && prefix.ends_with('.')
                && !prefix.starts_with('.')
                && !prefix.contains("..")
        })
}

fn is_f4stream_media_host(host: &str) -> bool {
    host_is_or_sub(host, "f4splay.vip") || host_is_or_sub(host, "f4s.top")
}

fn is_f4stream_host_str(host: &str) -> bool {
    is_f4stream_media_host(host) || host_is_or_sub(host, "f4scdn.com")
}

#[cfg(test)]
pub fn is_f4stream_host(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(is_f4stream_host_str))
        .unwrap_or(false)
}

fn is_legacy_turbo_host(host: &str) -> bool {
    host_is_or_sub(host, "turboviplay.com") || host_is_or_sub(host, "turbosplayer.com")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Flavor {
    #[default]
    Missav,
    Sextb,
}

impl Flavor {
    /// Detection keys on the hosts that serve a playlist or F4Stream embed/CDN.
    /// `turboplays.click` is deliberately not one of them: that URL is the
    /// legacy embed *page*, and a master pointing at it carries HTML rather
    /// than an m3u8.
    pub fn detect(master_url: &str) -> Self {
        let Some(host) = reqwest::Url::parse(master_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
        else {
            return Self::Missav;
        };
        if is_f4stream_host_str(&host) || is_legacy_turbo_host(&host) {
            Self::Sextb
        } else {
            Self::Missav
        }
    }

    pub fn is_f4scdn_host(url: &str) -> bool {
        reqwest::Url::parse(url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .and_then(|u| u.host_str().map(|h| host_is_or_sub(h, "f4scdn.com")))
            .unwrap_or(false)
    }

    pub fn is_f4stream_media_url(url: &str) -> bool {
        reqwest::Url::parse(url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .and_then(|u| u.host_str().map(is_f4stream_media_host))
            .unwrap_or(false)
    }

    /// Upstream CDNs reject a fetch that carries the wrong origin, and one
    /// session reaches the master, the variants and the segments on different
    /// hosts. So `Referer`/`Origin` follow the URL host: MissAV and F4Stream
    /// media hosts get their own origins, and everything else is fetched with
    /// neither header.
    pub fn headers_for(url: &str) -> RequestHeaders<'static> {
        let Some(host) = reqwest::Url::parse(url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .and_then(|u| u.host_str().map(str::to_string))
        else {
            return RequestHeaders::none();
        };
        if host.eq_ignore_ascii_case("surrit.com") || host.eq_ignore_ascii_case("c.surrit.com") {
            RequestHeaders::with_origin(http::REFERER, http::ORIGIN)
        } else if is_f4stream_media_host(&host) {
            RequestHeaders::with_origin(http::F4STREAM_REFERER, http::F4STREAM_ORIGIN)
        } else {
            RequestHeaders::none()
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

pub fn is_bare_surrit(url: &str) -> bool {
    url.starts_with("https://surrit.com/") || url.starts_with("http://surrit.com/")
}

pub fn is_c_surrit(url: &str) -> bool {
    url.starts_with("https://c.surrit.com/") || url.starts_with("http://c.surrit.com/")
}

/// Canonical variant identity key ignoring `surrit.com` vs `c.surrit.com` host prefix.
pub fn canonical_variant_key(url: &str) -> String {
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

/// Thread-safe per-title / per-session host preference between bare `surrit.com`
/// and `c.surrit.com`.
///
/// Switches onto `c.surrit.com` after `switch_after_403` hard origin-missing 403s
/// (`BucketPunish` / `AccessDenied`) on bare `surrit.com`. A single `429` from
/// `c.surrit.com` immediately reverts to bare `surrit.com` and permanently locks
/// `c.surrit.com` off for the rest of the title/session.
#[derive(Debug)]
pub struct SurritHostState {
    c_surrit_blocked: AtomicBool,
    prefer_c_surrit: AtomicBool,
    bare_hard_403s: AtomicU32,
    switch_after_403: u32,
}

impl SurritHostState {
    pub fn new(initial_prefer_c: bool) -> Self {
        Self {
            c_surrit_blocked: AtomicBool::new(false),
            prefer_c_surrit: AtomicBool::new(initial_prefer_c),
            bare_hard_403s: AtomicU32::new(0),
            switch_after_403: DEFAULT_SWITCH_AFTER_403,
        }
    }

    pub fn rewrite_url(&self, url: &str) -> String {
        if !is_bare_surrit(url) && !is_c_surrit(url) {
            return url.to_string();
        }
        let want_c = !self.c_surrit_blocked.load(Ordering::Acquire)
            && self.prefer_c_surrit.load(Ordering::Acquire);
        if want_c {
            if is_bare_surrit(url) {
                sibling_surrit_url(url).unwrap_or_else(|| url.to_string())
            } else {
                url.to_string()
            }
        } else if is_c_surrit(url) {
            sibling_surrit_url(url).unwrap_or_else(|| url.to_string())
        } else {
            url.to_string()
        }
    }

    /// Increment the bare hard-403 counter and return `true` when preference
    /// flips to `c.surrit.com`.
    pub fn record_bare_hard_403(&self) -> bool {
        let count = self.bare_hard_403s.fetch_add(1, Ordering::AcqRel) + 1;
        if self.c_surrit_blocked.load(Ordering::Acquire) {
            return false;
        }
        if count >= self.switch_after_403 {
            let was_preferring = self.prefer_c_surrit.swap(true, Ordering::AcqRel);
            if self.c_surrit_blocked.load(Ordering::Acquire) {
                self.prefer_c_surrit.store(false, Ordering::Release);
                return false;
            }
            return !was_preferring;
        }
        false
    }

    /// Revert to bare `surrit.com` and permanently lock off `c.surrit.com`.
    pub fn record_c_surrit_429(&self) {
        self.c_surrit_blocked.store(true, Ordering::Release);
        self.prefer_c_surrit.store(false, Ordering::Release);
    }

    pub fn is_c_surrit_blocked(&self) -> bool {
        self.c_surrit_blocked.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn prefers_c_surrit(&self) -> bool {
        !self.c_surrit_blocked.load(Ordering::Acquire)
            && self.prefer_c_surrit.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_sextb_from_turbo_and_f4stream_hosts() {
        assert_eq!(
            Flavor::detect("https://cdn3.turboviplay.com/data/1ylxxx4yrz1k/1ylxxx4yrz1k.m3u8"),
            Flavor::Sextb
        );
        assert_eq!(
            Flavor::detect("https://g278.turbosplayer.com/file/d5a3c45a/master.m3u8"),
            Flavor::Sextb
        );
        assert_eq!(
            Flavor::detect("https://f4splay.vip/e/abc-123"),
            Flavor::Sextb
        );
        assert_eq!(
            Flavor::detect("https://SUB.F4SPLAY.VIP/e/abc-123"),
            Flavor::Sextb
        );
        assert_eq!(
            Flavor::detect("https://edge1.f4s.top/hls/abc/playlist.txt"),
            Flavor::Sextb
        );
        assert_eq!(
            Flavor::detect("https://cdn1.f4scdn.com/hls/abc/playlist.txt"),
            Flavor::Sextb
        );
        assert!(is_f4stream_host("https://f4splay.vip/e/abc"));
        assert!(is_f4stream_host("https://edge.f4s.top/p.txt"));
        assert!(is_f4stream_host("https://cdn.f4scdn.com/p.txt"));
        assert!(!is_f4stream_host("https://evil-f4splay.vip/e/abc"));
        assert!(!is_f4stream_host("https://example.com/f4splay.vip"));
        assert!(!is_f4stream_host("https://f4splay.vip.evil.com/e/abc"));
        assert!(!is_f4stream_host("https://cdn3.turboviplay.com/x.m3u8"));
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
        assert_eq!(
            Flavor::detect("https://evil-f4splay.vip/e/abc"),
            Flavor::Missav
        );
        assert_eq!(
            Flavor::detect("https://example.com/f4splay.vip"),
            Flavor::Missav
        );
        assert_eq!(
            Flavor::detect("https://evil-turboviplay.com/x.m3u8"),
            Flavor::Missav
        );
        assert_eq!(
            Flavor::detect("https://example.com/?q=turbosplayer.com"),
            Flavor::Missav
        );
        assert_eq!(Flavor::detect(""), Flavor::Missav);
    }

    #[test]
    fn headers_follow_the_host_not_the_flavor() {
        let missav = RequestHeaders::with_origin(http::REFERER, http::ORIGIN);
        let f4stream = RequestHeaders::with_origin(http::F4STREAM_REFERER, http::F4STREAM_ORIGIN);
        let none = RequestHeaders::none();

        assert_eq!(
            Flavor::headers_for("https://surrit.com/abc/1280x720/video.m3u8"),
            missav
        );
        assert_eq!(
            Flavor::headers_for("https://c.surrit.com/abc/1280x720/video.m3u8"),
            missav
        );
        assert_eq!(
            Flavor::headers_for("https://SURRIT.COM/abc/video.m3u8"),
            missav
        );
        assert_eq!(
            Flavor::headers_for("https://C.SURRIT.COM/abc/video.m3u8"),
            missav
        );

        assert_eq!(Flavor::headers_for("https://f4splay.vip/v/token"), f4stream);
        assert_eq!(
            Flavor::headers_for("https://SUB.F4SPLAY.VIP/v/token"),
            f4stream
        );
        assert_eq!(
            Flavor::headers_for("https://f4s.top/hls/playlist.txt"),
            f4stream
        );
        assert_eq!(
            Flavor::headers_for("https://edge1.f4s.top/hls/seg_00000.png"),
            f4stream
        );

        // Hosts that must receive neither Referer nor Origin.
        assert_eq!(
            Flavor::headers_for("https://cdn.f4scdn.com/hls/playlist.txt"),
            none
        );
        assert_eq!(
            Flavor::headers_for("https://f4scdn.com/hls/seg_00000.png"),
            none
        );
        assert_eq!(
            Flavor::headers_for("https://cdn.turboviplay.com/data3/a/a.m3u8"),
            none
        );
        assert_eq!(
            Flavor::headers_for("https://g278.turbosplayer.com/file/x/master.m3u8"),
            none
        );
        assert_eq!(
            Flavor::headers_for("https://lh3.googleusercontent.com/d/abc=d"),
            none
        );

        // Spoofed hosts, paths, and queries must not receive Referer or Origin.
        assert_eq!(Flavor::headers_for("https://not-surrit.com/x"), none);
        assert_eq!(Flavor::headers_for("https://notsurrit.com/x"), none);
        assert_eq!(
            Flavor::headers_for("https://evil.example/surrit.com/x"),
            none
        );
        assert_eq!(
            Flavor::headers_for("https://evil.example/?q=surrit.com"),
            none
        );
        assert_eq!(Flavor::headers_for("https://notf4splay.vip/x"), none);
        assert_eq!(Flavor::headers_for("https://evil-f4splay.vip/x"), none);
        assert_eq!(Flavor::headers_for("https://f4splay.vip.evil.com/x"), none);
        assert_eq!(
            Flavor::headers_for("https://evil.example/f4splay.vip"),
            none
        );
        assert_eq!(Flavor::headers_for("https://notf4s.top/x"), none);
        assert_eq!(Flavor::headers_for("https://f4s.top.evil.com/x"), none);
        assert_eq!(Flavor::headers_for("https://.f4splay.vip/x"), none);
        assert_eq!(Flavor::headers_for("https://..f4splay.vip/x"), none);
        assert_eq!(Flavor::headers_for("https://a..f4splay.vip/x"), none);
        assert_eq!(Flavor::headers_for("https://other.surrit.com/x"), none);
        assert_eq!(Flavor::headers_for("https://a.c.surrit.com/x"), none);
        assert_eq!(Flavor::headers_for("ftp://surrit.com/x"), none);
        assert_eq!(Flavor::headers_for("ftp://f4splay.vip/x"), none);
        assert_eq!(Flavor::headers_for("not-a-url"), none);

        assert!(Flavor::is_f4scdn_host(
            "https://f4scdn.com/hls/playlist.txt"
        ));
        assert!(Flavor::is_f4scdn_host("https://cdn.f4scdn.com/hls/seg.png"));
        assert!(!Flavor::is_f4scdn_host("https://..f4scdn.com/hls/seg.png"));
        assert!(!Flavor::is_f4scdn_host(
            "https://evil-f4scdn.com/hls/seg.png"
        ));
        assert!(!Flavor::is_f4scdn_host("ftp://f4scdn.com/hls/seg.png"));
        assert!(!Flavor::is_f4scdn_host("https://f4splay.vip/hls/seg.png"));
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

    #[test]
    fn host_state_flips_after_four_hard_403s_and_locks_off_on_429() {
        let state = SurritHostState::new(false);
        let bare = "https://surrit.com/id/720p/video0.jpeg";
        let c = "https://c.surrit.com/id/720p/video0.jpeg";
        let other = "https://lh3.googleusercontent.com/d/abc=d";

        assert!(!state.prefers_c_surrit());
        assert!(!state.is_c_surrit_blocked());
        assert_eq!(state.rewrite_url(bare), bare);
        assert_eq!(state.rewrite_url(c), bare);
        assert_eq!(state.rewrite_url(other), other);

        // First 3 hard 403s do NOT flip.
        for _ in 0..3 {
            assert!(!state.record_bare_hard_403());
            assert!(!state.prefers_c_surrit());
            assert_eq!(state.rewrite_url(bare), bare);
        }

        // 4th flips to c.surrit.com; 5th reports no new flip.
        assert!(state.record_bare_hard_403());
        assert!(state.prefers_c_surrit());
        assert_eq!(state.rewrite_url(bare), c);
        assert_eq!(state.rewrite_url(c), c);
        assert_eq!(state.rewrite_url(other), other);
        assert!(!state.record_bare_hard_403());

        // 429 on c.surrit.com immediately reverts and permanently locks off.
        state.record_c_surrit_429();
        assert!(state.is_c_surrit_blocked());
        assert!(!state.prefers_c_surrit());
        assert_eq!(state.rewrite_url(c), bare);
        assert_eq!(state.rewrite_url(bare), bare);
        assert_eq!(state.rewrite_url(other), other);

        // Further hard 403s never re-enable c.surrit.com.
        for _ in 0..5 {
            assert!(!state.record_bare_hard_403());
            assert!(!state.prefers_c_surrit());
            assert!(state.is_c_surrit_blocked());
            assert_eq!(state.rewrite_url(c), bare);
        }
    }

    #[test]
    fn swaps_surrit_siblings_and_canonicalizes_keys() {
        assert_eq!(
            sibling_surrit_url("https://surrit.com/abc/480p/video.m3u8").as_deref(),
            Some("https://c.surrit.com/abc/480p/video.m3u8")
        );
        assert_eq!(
            sibling_surrit_url("https://c.surrit.com/abc/480p/video.m3u8").as_deref(),
            Some("https://surrit.com/abc/480p/video.m3u8")
        );
        assert_eq!(sibling_surrit_url("https://example.com/a/video.m3u8"), None);
        assert!(is_bare_surrit("https://surrit.com/a"));
        assert!(!is_bare_surrit("https://c.surrit.com/a"));
        assert!(is_c_surrit("https://c.surrit.com/a"));
        assert!(!is_c_surrit("https://surrit.com/a"));
        assert_eq!(
            canonical_variant_key("https://surrit.com/abc/480p/video.m3u8"),
            canonical_variant_key("https://c.surrit.com/abc/480p/video.m3u8")
        );
    }
}
