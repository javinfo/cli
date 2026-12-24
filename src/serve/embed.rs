//! Shared two-step F4Stream embed → playlist resolver with legacy `.m3u8`
//! embed fallback.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;

use crate::serve::flavor::{Flavor, host_is_or_sub};
use crate::serve::hls;
use crate::util::http::{RequestHeaders, fetch_text_with_final_url};

static F4STREAM_DATA_API: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:^|[\s<])data-api\s*=\s*["']((?:https?://[^/"'?\s#]+)?/api/play/[^"'#\s]+)["']"#,
    )
    .expect("f4stream data-api regex")
});

static F4STREAM_VIDEO_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:^|[\s<])data-video-id\s*=\s*["']([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})["']"#,
    )
    .expect("f4stream data-video-id regex")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedMaster {
    pub url: String,
    pub body: String,
    pub flavor: Flavor,
    pub is_f4stream: bool,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum MasterResolveError {
    #[error("upstream returned {status} for {url}")]
    UpstreamStatus { url: String, status: StatusCode },
    #[error("request to {url} failed: {message}")]
    Transport { url: String, message: String },
    #[error("{url}: {detail}")]
    NotAPlaylist { url: String, detail: String },
}

#[derive(Deserialize)]
struct F4StreamApiResponse {
    src: Option<String>,
    url: Option<String>,
}

/// Extract an F4Stream `data-api` `/api/play/...` path (or absolute URL) from
/// an embed page's HTML, unescaping `&amp;` entities.
pub fn extract_f4stream_data_api(html: &str) -> Option<String> {
    F4STREAM_DATA_API
        .captures(html)
        .map(|caps| caps[1].replace("&amp;", "&"))
}

/// Extract an F4Stream `data-video-id` UUID from an embed page's HTML.
pub fn extract_f4stream_video_id(html: &str) -> Option<String> {
    F4STREAM_VIDEO_ID
        .captures(html)
        .map(|caps| caps[1].to_string())
}

/// Join an F4Stream API path onto `embed_final_url` and append `ab=0`, `sb=1`,
/// and `r=https://sextb.net/` when those query keys are not already present.
pub fn build_f4stream_api_url(embed_final_url: &str, api_path: &str) -> Option<String> {
    let base = Url::parse(embed_final_url).ok()?;
    let mut api_url = base.join(api_path).ok()?;
    let existing: HashSet<String> = api_url.query_pairs().map(|(k, _)| k.into_owned()).collect();
    {
        let mut pairs = api_url.query_pairs_mut();
        for (k, v) in [("ab", "0"), ("sb", "1"), ("r", "https://sextb.net/")] {
            if !existing.contains(k) {
                pairs.append_pair(k, v);
            }
        }
    }
    Some(api_url.into())
}

fn same_or_subdomain_host(candidate_url: &str, reference_url: &str) -> bool {
    let (Ok(cand), Ok(ref_u)) = (Url::parse(candidate_url), Url::parse(reference_url)) else {
        return false;
    };
    if !matches!(cand.scheme(), "http" | "https") || cand.scheme() != ref_u.scheme() {
        return false;
    }
    if cand.port_or_known_default() != ref_u.port_or_known_default() {
        return false;
    }
    match (cand.domain(), ref_u.domain()) {
        (Some(c), Some(r)) => host_is_or_sub(c, &r.to_ascii_lowercase()),
        (None, None) => cand.host().is_some() && cand.host() == ref_u.host(),
        _ => false,
    }
}

fn f4stream_hop_headers<'a>(
    hop: &str,
    embed_final_url: &str,
    embed_referer: &'a str,
    embed_origin: &'a str,
) -> RequestHeaders<'a> {
    let flavor_headers = Flavor::headers_for(hop);
    if !flavor_headers.is_empty() {
        flavor_headers
    } else if !Flavor::is_f4scdn_host(hop) && same_or_subdomain_host(hop, embed_final_url) {
        RequestHeaders::with_origin(embed_referer, embed_origin)
    } else {
        RequestHeaders::none()
    }
}

async fn resolve_f4stream(
    client: &Client,
    final_url: &str,
    api_path: &str,
) -> Result<ResolvedMaster, MasterResolveError> {
    let Some(api_url) = build_f4stream_api_url(final_url, api_path) else {
        return Err(MasterResolveError::NotAPlaylist {
            url: final_url.to_string(),
            detail: format!("invalid F4Stream API path: {api_path}"),
        });
    };
    if !same_or_subdomain_host(&api_url, final_url) && !Flavor::is_f4stream_media_url(&api_url) {
        return Err(MasterResolveError::NotAPlaylist {
            url: final_url.to_string(),
            detail: format!("rejected cross-origin F4Stream API target: {api_url}"),
        });
    }

    let base = Url::parse(final_url).map_err(|e| MasterResolveError::NotAPlaylist {
        url: final_url.to_string(),
        detail: format!("invalid embed final URL: {e}"),
    })?;
    if !base.origin().is_tuple() {
        return Err(MasterResolveError::NotAPlaylist {
            url: final_url.to_string(),
            detail: "could not determine embed origin".to_string(),
        });
    }
    let embed_origin = base.origin().ascii_serialization();
    let embed_referer = format!("{embed_origin}/");
    let headers_for =
        |hop: &str| f4stream_hop_headers(hop, final_url, &embed_referer, &embed_origin);

    let (api_status, api_final_url, api_body) =
        fetch_text_with_final_url(client, &api_url, &headers_for)
            .await
            .map_err(|e| MasterResolveError::Transport {
                url: api_url.clone(),
                message: e.to_string(),
            })?;
    if !api_status.is_success() {
        return Err(MasterResolveError::UpstreamStatus {
            url: api_final_url,
            status: api_status,
        });
    }

    let api_resp: F4StreamApiResponse =
        serde_json::from_str(&api_body).map_err(|e| MasterResolveError::NotAPlaylist {
            url: api_final_url.clone(),
            detail: format!("invalid F4Stream API JSON: {e}"),
        })?;

    let mut pl_candidates = Vec::new();
    let mut last_err: Option<MasterResolveError> = None;
    for raw in [api_resp.src, api_resp.url].into_iter().flatten() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match base.join(trimmed) {
            Ok(joined) => {
                let s = joined.to_string();
                if !pl_candidates.contains(&s) {
                    pl_candidates.push(s);
                }
            }
            Err(e) => {
                last_err = Some(MasterResolveError::NotAPlaylist {
                    url: trimmed.to_string(),
                    detail: format!("invalid F4Stream playlist URL: {e}"),
                });
            }
        }
    }

    if pl_candidates.is_empty() {
        return Err(
            last_err.unwrap_or_else(|| MasterResolveError::NotAPlaylist {
                url: api_final_url,
                detail: "F4Stream API response contained no playlist URL".to_string(),
            }),
        );
    }

    for pl_url in pl_candidates {
        match fetch_text_with_final_url(client, &pl_url, &headers_for).await {
            Ok((pl_status, pl_final_url, pl_body)) => {
                if pl_status.is_success() && hls::is_playlist(&pl_body) {
                    return Ok(ResolvedMaster {
                        url: pl_final_url,
                        body: pl_body,
                        flavor: Flavor::Sextb,
                        is_f4stream: true,
                    });
                }
                last_err = Some(if !pl_status.is_success() {
                    MasterResolveError::UpstreamStatus {
                        url: pl_final_url,
                        status: pl_status,
                    }
                } else {
                    MasterResolveError::NotAPlaylist {
                        url: pl_final_url,
                        detail: "F4Stream playlist response is not an HLS playlist".to_string(),
                    }
                });
            }
            Err(e) => {
                last_err = Some(MasterResolveError::Transport {
                    url: pl_url,
                    message: e.to_string(),
                });
            }
        }
    }

    Err(
        last_err.unwrap_or_else(|| MasterResolveError::NotAPlaylist {
            url: final_url.to_string(),
            detail: "no F4Stream playlist candidate succeeded".to_string(),
        }),
    )
}

/// Resolve a direct playlist URL, an F4Stream embed page, or a legacy `.m3u8`
/// embed page into a master playlist body and its final URL.
pub async fn resolve_master_playlist(
    client: &Client,
    candidate_url: &str,
) -> Result<ResolvedMaster, MasterResolveError> {
    let (status, final_url, body) =
        fetch_text_with_final_url(client, candidate_url, Flavor::headers_for)
            .await
            .map_err(|e| MasterResolveError::Transport {
                url: candidate_url.to_string(),
                message: e.to_string(),
            })?;

    if !status.is_success() {
        return Err(MasterResolveError::UpstreamStatus {
            url: final_url,
            status,
        });
    }

    if hls::is_playlist(&body) {
        let flavor = Flavor::detect(&final_url);
        return Ok(ResolvedMaster {
            url: final_url,
            body,
            flavor,
            is_f4stream: false,
        });
    }

    if let Some(api_path) = extract_f4stream_data_api(&body) {
        return resolve_f4stream(client, &final_url, &api_path).await;
    }

    if let Some(found) = hls::embedded_playlist(&body) {
        let (pl_status, pl_final_url, pl_body) =
            fetch_text_with_final_url(client, found, Flavor::headers_for)
                .await
                .map_err(|e| MasterResolveError::Transport {
                    url: found.to_string(),
                    message: e.to_string(),
                })?;

        if !pl_status.is_success() {
            return Err(MasterResolveError::UpstreamStatus {
                url: pl_final_url,
                status: pl_status,
            });
        }
        if hls::is_playlist(&pl_body) {
            let flavor = Flavor::detect(&pl_final_url);
            return Ok(ResolvedMaster {
                url: pl_final_url,
                body: pl_body,
                flavor,
                is_f4stream: false,
            });
        }
        return Err(MasterResolveError::NotAPlaylist {
            url: pl_final_url,
            detail: "embedded stream link did not return an HLS playlist".to_string(),
        });
    }

    if let Some(video_id) = extract_f4stream_video_id(&body) {
        return resolve_f4stream(client, &final_url, &format!("/api/play/{video_id}")).await;
    }

    Err(MasterResolveError::NotAPlaylist {
        url: final_url,
        detail: "response is neither an HLS playlist nor a supported embed page".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::extract::RawQuery;
    use axum::http::HeaderMap;
    use axum::response::Redirect;
    use axum::routing::get;

    use super::*;

    use crate::util::http::build_client;

    async fn spawn_server(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    #[test]
    fn extracts_f4stream_data_api_and_video_id_from_html() {
        let with_data_api = r#"<div id="player" data-api = '/api/play/550e8400-e29b-41d4-a716-446655440000'></div>"#;
        assert_eq!(
            extract_f4stream_data_api(with_data_api).as_deref(),
            Some("/api/play/550e8400-e29b-41d4-a716-446655440000")
        );

        let with_query_amp =
            r#"<div DATA-API="https://f4splay.vip/api/play/abc123?sig=1&amp;exp=2"></div>"#;
        assert_eq!(
            extract_f4stream_data_api(with_query_amp).as_deref(),
            Some("https://f4splay.vip/api/play/abc123?sig=1&exp=2")
        );

        let with_abs_clean = r#"<div DATA-API="https://f4splay.vip/api/play/abc123"></div>"#;
        assert_eq!(
            extract_f4stream_data_api(with_abs_clean).as_deref(),
            Some("https://f4splay.vip/api/play/abc123")
        );

        let bounce = r#"<div data-api="https://evil.example/bounce?next=/api/play/abc"></div>"#;
        assert_eq!(extract_f4stream_data_api(bounce), None);

        let prefixed_attr = r#"<div my-data-api="/api/play/abc" x-data-video-id="550e8400-e29b-41d4-a716-446655440000"></div>"#;
        assert_eq!(extract_f4stream_data_api(prefixed_attr), None);
        assert_eq!(extract_f4stream_video_id(prefixed_attr), None);

        let with_video_id = r#"<div data-video-id="550E8400-e29b-41d4-a716-446655440000"></div>"#;
        assert_eq!(
            extract_f4stream_video_id(with_video_id).as_deref(),
            Some("550E8400-e29b-41d4-a716-446655440000")
        );

        assert_eq!(
            extract_f4stream_data_api("<html><body>unrelated</body></html>"),
            None
        );
        assert_eq!(
            extract_f4stream_video_id("<html><body>unrelated</body></html>"),
            None
        );
    }

    #[test]
    fn validates_same_or_subdomain_host_and_f4scdn_header_policy() {
        assert!(same_or_subdomain_host(
            "https://sub.f4splay.vip/api/play/1",
            "https://f4splay.vip/e/1"
        ));
        assert!(same_or_subdomain_host(
            "https://f4splay.vip:443/api/play/1",
            "https://f4splay.vip/e/1"
        ));
        assert!(!same_or_subdomain_host(
            "http://f4splay.vip/api/play/1",
            "https://f4splay.vip/e/1"
        ));
        assert!(!same_or_subdomain_host(
            "https://f4splay.vip:8443/api/play/1",
            "https://f4splay.vip/e/1"
        ));
        assert!(!same_or_subdomain_host(
            "https://evil.1.2.3.4/api/play/1",
            "https://1.2.3.4/e/1"
        ));
        assert!(same_or_subdomain_host(
            "http://1.2.3.4:8080/api/play/1",
            "http://1.2.3.4:8080/e/1"
        ));
        assert!(!same_or_subdomain_host(
            "https://..f4splay.vip/api/play/1",
            "https://f4splay.vip/e/1"
        ));
        assert_eq!(
            f4stream_hop_headers(
                "https://cdn.f4scdn.com/hls/playlist.txt",
                "https://f4scdn.com/e/1",
                "https://f4scdn.com/",
                "https://f4scdn.com"
            ),
            RequestHeaders::none()
        );
        assert_eq!(
            f4stream_hop_headers(
                "https://f4scdn.com/hls/seg_00000.png",
                "https://f4scdn.com/e/1",
                "https://f4scdn.com/",
                "https://f4scdn.com"
            ),
            RequestHeaders::none()
        );
    }

    #[test]
    fn builds_f4stream_api_url_with_expected_query_params() {
        let built = build_f4stream_api_url(
            "https://f4splay.vip/e/550e8400-e29b-41d4-a716-446655440000",
            "/api/play/550e8400-e29b-41d4-a716-446655440000",
        )
        .unwrap();
        assert_eq!(
            built,
            "https://f4splay.vip/api/play/550e8400-e29b-41d4-a716-446655440000?ab=0&sb=1&r=https%3A%2F%2Fsextb.net%2F"
        );

        let deduped =
            build_f4stream_api_url("https://f4splay.vip/e/x", "/api/play/x?ab=1&sb=0").unwrap();
        assert_eq!(
            deduped,
            "https://f4splay.vip/api/play/x?ab=1&sb=0&r=https%3A%2F%2Fsextb.net%2F"
        );
    }

    #[tokio::test]
    async fn resolves_f4stream_redirect_api_and_src_playlist() {
        let seen_api = Arc::new(Mutex::new(
            None::<(Option<String>, Option<String>, Option<String>)>,
        ));
        let seen_api_c = Arc::clone(&seen_api);

        let app = Router::new()
            .route(
                "/old-embed",
                get(|| async { Redirect::permanent("/e/vid-1") }),
            )
            .route(
                "/e/vid-1",
                get(|| async { r#"<div data-api="/api/play/vid-1"></div>"# }),
            )
            .route(
                "/api/play/vid-1",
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
                        r#"{"src":"/hls/vid-1/playlist.txt","url":"/v/tok-1"}"#
                    }
                }),
            )
            .route(
                "/hls/vid-1/playlist.txt",
                get(|| async { "#EXTM3U\n#EXTINF:4.0,\nseg_00000.png\n" }),
            );

        let base = spawn_server(app).await;
        let client = build_client().unwrap();
        let resolved = resolve_master_playlist(&client, &format!("{base}/old-embed"))
            .await
            .unwrap();

        assert_eq!(resolved.url, format!("{base}/hls/vid-1/playlist.txt"));
        assert!(resolved.body.contains("seg_00000.png"));
        assert_eq!(resolved.flavor, Flavor::Sextb);
        assert!(resolved.is_f4stream);

        let (origin, referer, query) = seen_api.lock().unwrap().clone().unwrap();
        assert_eq!(origin.as_deref(), Some(base.as_str()));
        assert_eq!(referer.as_deref(), Some(format!("{base}/").as_str()));
        assert_eq!(
            query.as_deref(),
            Some("ab=0&sb=1&r=https%3A%2F%2Fsextb.net%2F")
        );
    }

    #[tokio::test]
    async fn falls_back_from_failing_src_to_redirected_url() {
        let app = Router::new()
            .route(
                "/e/vid-2",
                get(|| async {
                    r#"<div data-video-id="550e8400-e29b-41d4-a716-446655440000"></div>"#
                }),
            )
            .route(
                "/api/play/550e8400-e29b-41d4-a716-446655440000",
                get(|| async { r#"{"src":"/hls/dead/playlist.txt","url":"/v/tok-2"}"# }),
            )
            .route(
                "/hls/dead/playlist.txt",
                get(|| async { (StatusCode::FORBIDDEN, "denied") }),
            )
            .route(
                "/v/tok-2",
                get(|| async { Redirect::temporary("/edge/final/playlist.txt") }),
            )
            .route(
                "/edge/final/playlist.txt",
                get(|| async { "#EXTM3U\n#EXTINF:4.0,\nseg_00000.png\n" }),
            );

        let base = spawn_server(app).await;
        let client = build_client().unwrap();
        let resolved = resolve_master_playlist(&client, &format!("{base}/e/vid-2"))
            .await
            .unwrap();

        assert_eq!(resolved.url, format!("{base}/edge/final/playlist.txt"));
        assert_eq!(resolved.flavor, Flavor::Sextb);
        assert!(resolved.is_f4stream);
    }

    #[tokio::test]
    async fn resolves_legacy_embedded_m3u8_and_direct_playlist() {
        let app_holder = Arc::new(Mutex::new(String::new()));
        let app_holder_c = Arc::clone(&app_holder);

        let app = Router::new()
            .route(
                "/legacy-embed",
                get(move || {
                    let base = app_holder_c.lock().unwrap().clone();
                    async move {
                        format!(
                            r#"<html><script>jwplayer("v").setup({{sources:[{{file:"{base}/legacy/master.m3u8"}}]}})</script></html>"#
                        )
                    }
                }),
            )
            .route(
                "/legacy/master.m3u8",
                get(|| async { "#EXTM3U\n#EXT-X-VERSION:3\n" }),
            )
            .route(
                "/direct/playlist.m3u8",
                get(|| async { "#EXTM3U\n#EXTINF:4.0,\nvideo0.jpeg\n" }),
            );

        let base = spawn_server(app).await;
        *app_holder.lock().unwrap() = base.clone();
        let client = build_client().unwrap();

        let legacy = resolve_master_playlist(&client, &format!("{base}/legacy-embed"))
            .await
            .unwrap();
        assert_eq!(legacy.url, format!("{base}/legacy/master.m3u8"));
        assert_eq!(legacy.flavor, Flavor::Missav);
        assert!(!legacy.is_f4stream);

        let direct = resolve_master_playlist(&client, &format!("{base}/direct/playlist.m3u8"))
            .await
            .unwrap();
        assert_eq!(direct.url, format!("{base}/direct/playlist.m3u8"));
        assert_eq!(direct.flavor, Flavor::Missav);
        assert!(!direct.is_f4stream);
    }

    #[tokio::test]
    async fn unescapes_data_api_query_params_and_rejects_cross_origin_targets() {
        let seen_query = Arc::new(Mutex::new(None::<String>));
        let seen_query_c = Arc::clone(&seen_query);
        let evil_holder = Arc::new(Mutex::new(String::new()));
        let evil_holder_c = Arc::clone(&evil_holder);

        let evil_hit = Arc::new(Mutex::new(false));
        let evil_hit_c = Arc::clone(&evil_hit);
        let evil_app = Router::new().route(
            "/api/play/evil",
            get(move || {
                let evil_hit_c = Arc::clone(&evil_hit_c);
                async move {
                    *evil_hit_c.lock().unwrap() = true;
                    r#"{"src":"/hls/evil.txt"}"#
                }
            }),
        );
        let evil_base = spawn_server(evil_app).await;
        *evil_holder.lock().unwrap() = evil_base.clone();

        let app = Router::new()
            .route(
                "/e/query",
                get(|| async { r#"<div data-api="/api/play/q1?sig=1&amp;exp=2"></div>"# }),
            )
            .route(
                "/api/play/q1",
                get(move |RawQuery(query): RawQuery| {
                    let seen_query_c = Arc::clone(&seen_query_c);
                    async move {
                        *seen_query_c.lock().unwrap() = query;
                        r#"{"src":"/hls/q1.txt"}"#
                    }
                }),
            )
            .route(
                "/hls/q1.txt",
                get(|| async { "#EXTM3U\n#EXTINF:4.0,\nseg_00000.png\n" }),
            )
            .route(
                "/e/cross-origin",
                get(move || {
                    let evil_base = evil_holder_c.lock().unwrap().clone();
                    async move { format!(r#"<div data-api="{evil_base}/api/play/evil"></div>"#) }
                }),
            )
            .route(
                "/e/bounce",
                get(|| async {
                    r#"<div data-api="https://evil.example/bounce?next=/api/play/abc"></div>"#
                }),
            );

        let base = spawn_server(app).await;
        let client = build_client().unwrap();

        let resolved = resolve_master_playlist(&client, &format!("{base}/e/query"))
            .await
            .unwrap();
        assert_eq!(resolved.url, format!("{base}/hls/q1.txt"));
        assert_eq!(
            seen_query.lock().unwrap().as_deref(),
            Some("sig=1&exp=2&ab=0&sb=1&r=https%3A%2F%2Fsextb.net%2F")
        );

        let err = resolve_master_playlist(&client, &format!("{base}/e/cross-origin"))
            .await
            .unwrap_err();
        assert!(matches!(err, MasterResolveError::NotAPlaylist { .. }));
        assert!(!*evil_hit.lock().unwrap());

        let bounce_err = resolve_master_playlist(&client, &format!("{base}/e/bounce"))
            .await
            .unwrap_err();
        assert!(matches!(
            bounce_err,
            MasterResolveError::NotAPlaylist { .. }
        ));
    }

    #[tokio::test]
    async fn legacy_m3u8_takes_precedence_over_data_video_id() {
        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_holder_c = Arc::clone(&base_holder);
        let api_hit = Arc::new(Mutex::new(false));
        let api_hit_c = Arc::clone(&api_hit);

        let app = Router::new()
            .route(
                "/legacy-with-uuid",
                get(move || {
                    let base = base_holder_c.lock().unwrap().clone();
                    async move {
                        format!(
                            r#"<div data-video-id="550e8400-e29b-41d4-a716-446655440000"></div>
                               <script>jwplayer("v").setup({{sources:[{{file:"{base}/legacy/master.m3u8"}}]}})</script>"#
                        )
                    }
                }),
            )
            .route(
                "/api/play/550e8400-e29b-41d4-a716-446655440000",
                get(move || {
                    let api_hit_c = Arc::clone(&api_hit_c);
                    async move {
                        *api_hit_c.lock().unwrap() = true;
                        (StatusCode::INTERNAL_SERVER_ERROR, "should not be called")
                    }
                }),
            )
            .route(
                "/legacy/master.m3u8",
                get(|| async { "#EXTM3U\n#EXT-X-VERSION:3\n" }),
            );

        let base = spawn_server(app).await;
        *base_holder.lock().unwrap() = base.clone();
        let client = build_client().unwrap();

        let resolved = resolve_master_playlist(&client, &format!("{base}/legacy-with-uuid"))
            .await
            .unwrap();
        assert_eq!(resolved.url, format!("{base}/legacy/master.m3u8"));
        assert!(!resolved.is_f4stream);
        assert!(!*api_hit.lock().unwrap());
    }

    #[tokio::test]
    async fn f4stream_error_paths_url_fallback_and_redirect_header_scoping() {
        let edge_seen = Arc::new(Mutex::new(None::<(Option<String>, Option<String>)>));
        let edge_seen_c = Arc::clone(&edge_seen);
        let edge_app = Router::new().route(
            "/edge/playlist.txt",
            get(move |headers: HeaderMap| {
                let edge_seen_c = Arc::clone(&edge_seen_c);
                async move {
                    let origin = headers
                        .get(reqwest::header::ORIGIN)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    let referer = headers
                        .get(reqwest::header::REFERER)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    *edge_seen_c.lock().unwrap() = Some((origin, referer));
                    "#EXTM3U\n#EXTINF:4.0,\nseg_00000.png\n"
                }
            }),
        );
        let edge_base = spawn_server(edge_app).await;
        let edge_pl = format!("{edge_base}/edge/playlist.txt");

        let v_seen = Arc::new(Mutex::new(None::<(Option<String>, Option<String>)>));
        let v_seen_c = Arc::clone(&v_seen);

        let app = Router::new()
            .route(
                "/e/api-500",
                get(|| async { r#"<div data-api="/api/play/500"></div>"# }),
            )
            .route(
                "/api/play/500",
                get(|| async { (StatusCode::BAD_GATEWAY, "boom") }),
            )
            .route(
                "/e/bad-json",
                get(|| async { r#"<div data-api="/api/play/bad-json"></div>"# }),
            )
            .route("/api/play/bad-json", get(|| async { "{not-json" }))
            .route(
                "/e/empty",
                get(|| async { r#"<div data-api="/api/play/empty"></div>"# }),
            )
            .route(
                "/api/play/empty",
                get(|| async { r#"{"src":"  ","url":""}"# }),
            )
            .route(
                "/e/src-html",
                get(|| async { r#"<div data-api="/api/play/src-html"></div>"# }),
            )
            .route(
                "/api/play/src-html",
                get(|| async { r#"{"src":"/not-a-playlist","url":"/v/cross"}"# }),
            )
            .route(
                "/not-a-playlist",
                get(|| async { "<html>challenge</html>" }),
            )
            .route(
                "/v/cross",
                get(move |headers: HeaderMap| {
                    let v_seen_c = Arc::clone(&v_seen_c);
                    let edge_pl = edge_pl.clone();
                    async move {
                        let origin = headers
                            .get(reqwest::header::ORIGIN)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let referer = headers
                            .get(reqwest::header::REFERER)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        *v_seen_c.lock().unwrap() = Some((origin, referer));
                        (StatusCode::FOUND, [(axum::http::header::LOCATION, edge_pl)])
                    }
                }),
            );

        let base = spawn_server(app).await;
        let client = build_client().unwrap();

        let status_err = resolve_master_playlist(&client, &format!("{base}/e/api-500"))
            .await
            .unwrap_err();
        assert!(matches!(
            status_err,
            MasterResolveError::UpstreamStatus {
                status: StatusCode::BAD_GATEWAY,
                ..
            }
        ));

        let json_err = resolve_master_playlist(&client, &format!("{base}/e/bad-json"))
            .await
            .unwrap_err();
        assert!(matches!(json_err, MasterResolveError::NotAPlaylist { .. }));

        let empty_err = resolve_master_playlist(&client, &format!("{base}/e/empty"))
            .await
            .unwrap_err();
        assert!(matches!(empty_err, MasterResolveError::NotAPlaylist { .. }));

        let resolved = resolve_master_playlist(&client, &format!("{base}/e/src-html"))
            .await
            .unwrap();
        assert_eq!(resolved.url, format!("{edge_base}/edge/playlist.txt"));
        assert!(resolved.is_f4stream);
        assert_eq!(
            *v_seen.lock().unwrap(),
            Some((Some(base.clone()), Some(format!("{base}/"))))
        );
        assert_eq!(*edge_seen.lock().unwrap(), Some((None, None)));
    }
}
