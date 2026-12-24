//! Opaque play sessions held by the serve daemon.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::flavor::{Flavor, SurritHostState};

#[derive(Debug, Clone)]
pub struct Session {
    pub token: String,
    pub code: String,
    pub dvd_id: Option<String>,
    pub title: Option<String>,
    pub jacket_url: Option<String>,
    pub provider: Option<String>,
    pub master: String,
    pub variants: Vec<String>,
    pub max_height: u32,
    /// Which upstream's segment disguise applies (picked from `master`).
    pub flavor: Flavor,
    /// CDN directory for segments (set after first successful playlist resolve).
    /// missav only — sextb segments live off-directory, see `segments`.
    pub base: Option<String>,
    /// Alternate variant directories (same title, other heights) tried per
    /// segment when `base` returns 403/404 on an evicted CDN entry.
    pub alt_bases: Vec<String>,
    /// Consecutive hard origin-missing (`BucketPunish` / `AccessDenied`) segments
    /// skipped with a TS null packet; reset to 0 on every real segment so a
    /// completely dead stream still fails.
    pub consecutive_gaps: u8,
    /// Per-session adaptive `surrit.com` ↔ `c.surrit.com` host state.
    pub host_state: Arc<SurritHostState>,
    /// Original segment extension for MissAV playlists (`".jpeg"` or `".jpg"`).
    pub seg_ext: String,
    /// Resolved absolute segment URLs, indexed by the N in `videoN.ts`. Empty on
    /// the missav path, which derives each URL from `base` + name instead.
    pub segments: Vec<String>,
    /// Durable embed URL stored when resolving an F4Stream embed (never
    /// overwritten with an expiring signed playlist URL).
    pub embed_url: Option<String>,
    /// Monotonically incremented whenever `segments` is populated or refreshed.
    pub segment_gen: u64,
    /// Deadline before the next F4Stream refresh attempt is allowed.
    pub refresh_cooldown_until: Option<Instant>,
    /// Singleflight lock serializing concurrent mid-session `403` refreshes.
    pub refresh_lock: Arc<tokio::sync::Mutex<()>>,
    #[allow(dead_code)]
    pub created_at: Instant,
    pub expires_at: Option<Instant>,
}

impl Session {
    pub fn is_expired(&self) -> bool {
        self.expires_at
            .map(|t| Instant::now() >= t)
            .unwrap_or(false)
    }

    pub fn meta(&self) -> SessionMeta {
        SessionMeta {
            code: self.code.clone(),
            dvd_id: self.dvd_id.clone(),
            title: self.title.clone(),
            jacket_url: self.jacket_url.clone(),
            provider: self.provider.clone(),
            master: self.master.clone(),
            variants: self.variants.clone(),
            max_height: self.max_height,
            expires_at_unix: self.expires_at.map(|_| {
                // Approximate wall-clock expiry for clients.
                let left = self
                    .expires_at
                    .unwrap()
                    .saturating_duration_since(Instant::now());
                super::runtime::unix_now() + left.as_secs()
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dvd_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jacket_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub master: String,
    pub variants: Vec<String>,
    pub max_height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_unix: Option<u64>,
}

#[derive(Debug, Default)]
pub struct SessionStore {
    map: HashMap<String, Session>,
}

impl SessionStore {
    pub fn insert(&mut self, session: Session) {
        self.map.insert(session.token.clone(), session);
    }

    pub fn get(&self, token: &str) -> Option<&Session> {
        self.map.get(token).filter(|s| !s.is_expired())
    }

    pub fn get_mut(&mut self, token: &str) -> Option<&mut Session> {
        let expired = self
            .map
            .get(token)
            .map(|s| s.is_expired())
            .unwrap_or(true);
        if expired {
            self.map.remove(token);
            None
        } else {
            self.map.get_mut(token)
        }
    }

    #[allow(dead_code)]
    pub fn remove(&mut self, token: &str) -> Option<Session> {
        self.map.remove(token)
    }

    pub fn len(&self) -> usize {
        self.map.values().filter(|s| !s.is_expired()).count()
    }

    #[allow(dead_code)]
    pub fn gc(&mut self) {
        self.map.retain(|_, s| !s.is_expired());
    }
}

/// 128-bit opaque token as 32 hex chars.
pub fn new_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom_fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Safe playlist basename for play URLs / Content-Disposition (`{code}.m3u8`).
/// Players such as VLC use the last path segment as the media title.
pub fn playlist_filename(code: &str) -> String {
    let slug: String = code
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let slug = slug.trim_matches(['.', '_', '-']);
    if slug.is_empty() {
        "stream.m3u8".into()
    } else {
        format!("{slug}.m3u8")
    }
}

fn getrandom_fill(buf: &mut [u8]) {
    #[cfg(unix)]
    {
        use std::fs::File;
        use std::io::Read;
        if let Ok(mut f) = File::open("/dev/urandom")
            && f.read_exact(buf).is_ok()
        {
            return;
        }
    }
    // Fallback: mix time + address (should be rare).
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, b) in buf.iter_mut().enumerate() {
        *b = ((t >> ((i % 16) * 8)) as u8).wrapping_add(i as u8);
    }
}

pub fn ttl_from_hours(hours: Option<u64>) -> Option<Instant> {
    hours.map(|h| Instant::now() + Duration::from_secs(h.saturating_mul(3600)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_32_hex() {
        let t = new_token();
        assert_eq!(t.len(), 32);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn playlist_filename_from_code() {
        assert_eq!(playlist_filename("EBOD-391"), "EBOD-391.m3u8");
        assert_eq!(playlist_filename("ssis 001"), "ssis_001.m3u8");
        assert_eq!(playlist_filename("???"), "stream.m3u8");
    }

    #[test]
    fn expired_sessions_dropped() {
        let mut store = SessionStore::default();
        let mut s = Session {
            token: "abc".into(),
            code: "X".into(),
            dvd_id: None,
            title: None,
            jacket_url: None,
            provider: None,
            master: "https://x/m.m3u8".into(),
            variants: vec![],
            max_height: 480,
            flavor: Flavor::Missav,
            base: None,
            alt_bases: vec![],
            consecutive_gaps: 0,
            host_state: Arc::new(SurritHostState::new(false)),
            seg_ext: ".jpeg".to_string(),
            segments: vec![],
            embed_url: None,
            segment_gen: 0,
            refresh_cooldown_until: None,
            refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
            created_at: Instant::now(),
            expires_at: Some(Instant::now() - Duration::from_secs(1)),
        };
        store.insert(s.clone());
        assert!(store.get("abc").is_none());
        s.expires_at = Some(Instant::now() + Duration::from_secs(60));
        s.token = "def".into();
        store.insert(s);
        assert!(store.get("def").is_some());
    }
}
