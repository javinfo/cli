use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use regex::Regex;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

use crate::download::resolve::canary_probe;
use crate::serve::embed;
use crate::serve::flavor::{is_bare_surrit, is_c_surrit, sibling_surrit_url, Flavor, SurritHostState};
use crate::serve::hls::{
    self, count_ts_segments, rewrite_segment_names, rewrite_segments_to_table,
};
use crate::serve::state::AppState;
use crate::util::http::{fetch_bytes, fetch_text};

static SEG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^video\d+\.ts$").expect("segment name regex"));

static TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{32}$").expect("token regex"));

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/s/{token}/meta.json", get(meta))
        // Playlist (`*.m3u8`) or rewritten segment (`videoN.ts`). Play URLs use
        // `{code}.m3u8` so players (VLC) show the DVD code instead of `index.m3u8`.
        .route("/s/{token}/{file}", get(media))
        .route("/", get(root))
        .fallback(fallback)
        .with_state(state)
}

async fn root() -> impl IntoResponse {
    (
        StatusCode::OK,
        "javinfo serve — use `javinfo open <code>` for a play URL\n",
    )
}

async fn meta(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    if !is_token(&token) {
        return not_found();
    }

    let session = {
        let store = state.sessions.read().await;
        store.get(&token).map(|s| s.meta())
    };

    match session {
        Some(meta) => match serde_json::to_string_pretty(&meta) {
            Ok(body) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        },
        None => (
            StatusCode::NOT_FOUND,
            "unknown or expired session",
        )
            .into_response(),
    }
}

async fn media(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
) -> Response {
    if !is_token(&token) {
        return not_found();
    }
    if file.ends_with(".m3u8") {
        return playlist(state, token).await;
    }
    if SEG_RE.is_match(&file) {
        return segment(state, token, file).await;
    }
    not_found()
}

async fn playlist(state: AppState, token: String) -> Response {
    info!(token = %short(&token), "PLAYLIST resolving");
    match resolve_playlist(&state, &token).await {
        Ok((body, variant_url, segs, filename)) => {
            info!(
                token = %short(&token),
                %variant_url,
                segs,
                "PLAYLIST ready"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
                // Helps clients that prefer Content-Disposition over the URL path.
                .header(
                    header::CONTENT_DISPOSITION,
                    format!("inline; filename=\"{filename}\""),
                )
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(PlaylistError::NotFound) => (
            StatusCode::NOT_FOUND,
            "unknown or expired session",
        )
            .into_response(),
        Err(PlaylistError::Other(e)) => {
            error!(token = %short(&token), "ERR playlist {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        }
    }
}

enum PlaylistError {
    NotFound,
    Other(color_eyre::eyre::Report),
}

/// Maximum consecutive `BucketPunish` segments bridged with a 188-byte TS null
/// packet before surfacing the 403. Lets VLC/mpv glide over isolated evicted
/// segments on bare `surrit.com` while still failing fast on a dead stream.
const MAX_CONSECUTIVE_GAPS: u8 = 3;

struct ResolvedStream {
    variant_url: String,
    variant_txt: String,
    ranked: Vec<String>,
    flavor: Flavor,
    embed_url: Option<String>,
}

async fn resolve_stream_from_master(
    client: &reqwest::Client,
    master: &str,
    max_height: u32,
) -> color_eyre::eyre::Result<ResolvedStream> {
    let candidates = Flavor::master_candidates(master);
    let mut resolved: Option<ResolvedStream> = None;
    let mut canary_fallback: Option<ResolvedStream> = None;
    let mut last_err: Option<color_eyre::eyre::Report> = None;

    'candidates: for cand in candidates {
        let master_res = match embed::resolve_master_playlist(client, &cand).await {
            Ok(res) => res,
            Err(e) => {
                info!(candidate = %cand, "master unavailable, trying next: {e}");
                last_err = Some(e.into());
                continue;
            }
        };

        let embed_url = master_res.is_f4stream.then(|| cand.clone());
        let cand_flavor = master_res.flavor;

        // Walk the ranked variants: masters advertise heights whose CDN link is
        // already dead, and the next one down usually plays.
        let ranked = hls::rank_variants(&master_res.url, &master_res.body, max_height);
        for url in &ranked {
            let fetched =
                if *url == master_res.url && !master_res.body.contains("#EXT-X-STREAM-INF:") {
                    Ok(master_res.body.clone())
                } else {
                    fetch_text(client, url, Flavor::headers_for).await
                };
            match fetched {
                Ok(txt) if hls::is_playlist(&txt) => {
                    if let Some(reason) = hls::unsupported_playlist_reason(&txt) {
                        info!(variant = %url, "skipping unsupported variant: {reason}");
                        last_err = Some(color_eyre::eyre::eyre!("{reason}"));
                        continue;
                    }
                    let base_dir = hls::dirname(url);
                    let seg_urls: Vec<String> = txt
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty() && !line.starts_with('#'))
                        .map(|line| hls::resolve_url(url, &base_dir, line))
                        .collect();
                    if seg_urls.is_empty() {
                        info!(variant = %url, "variant playlist has no segments, trying the next");
                        continue;
                    }
                    if canary_probe(client, &seg_urls).await {
                        resolved = Some(ResolvedStream {
                            variant_url: url.clone(),
                            variant_txt: txt,
                            ranked,
                            flavor: cand_flavor,
                            embed_url,
                        });
                        break 'candidates;
                    }
                    info!(variant = %url, segs = seg_urls.len(), "variant failed canary probe, trying next");
                    if canary_fallback.is_none() {
                        canary_fallback = Some(ResolvedStream {
                            variant_url: url.clone(),
                            variant_txt: txt,
                            ranked: ranked.clone(),
                            flavor: cand_flavor,
                            embed_url: embed_url.clone(),
                        });
                    }
                }
                Ok(_) => {
                    info!(variant = %url, "variant response was not an HLS playlist, trying the next");
                }
                Err(e) => info!(variant = %url, "variant unavailable, trying the next: {e}"),
            }
        }
        last_err = Some(color_eyre::eyre::eyre!(
            "no variant of {} could be fetched ({} tried) — the stream may have expired",
            master_res.url,
            ranked.len()
        ));
    }

    resolved.or(canary_fallback).ok_or_else(|| {
        last_err.unwrap_or_else(|| color_eyre::eyre::eyre!("could not resolve playlist {master}"))
    })
}

async fn resolve_playlist(
    state: &AppState,
    token: &str,
) -> Result<(String, String, usize, String), PlaylistError> {
    let (master, max_height, filename, refresh_lock) = {
        let store = state.sessions.read().await;
        let Some(s) = store.get(token) else {
            return Err(PlaylistError::NotFound);
        };
        (
            s.master.clone(),
            s.max_height,
            crate::serve::session::playlist_filename(&s.code),
            Arc::clone(&s.refresh_lock),
        )
    };

    // Same lock ordering as `refresh_f4stream_session`: `refresh_lock` -> transient `sessions`.
    let _refresh_guard = refresh_lock.lock().await;

    let ResolvedStream {
        variant_url,
        variant_txt,
        ranked,
        flavor,
        embed_url,
    } = resolve_stream_from_master(&state.client, &master, max_height)
        .await
        .map_err(PlaylistError::Other)?;

    // missav: segments are names under one directory, bytes already clean TS.
    // Keep the other variant directories from the master so a single evicted
    // segment on bare `surrit.com` can fall back to another height.
    // sextb: segments are absolute signed URLs on a foreign host, so the table
    // of resolved URLs rides in the session instead of a base directory.
    let (body, base, alt_bases, segments, seg_ext) = match flavor {
        Flavor::Missav => {
            let primary = hls::dirname(&variant_url);
            let alts = hls::alt_bases(&ranked, &primary);
            let ext = hls::detect_missav_seg_ext(&variant_txt);
            (
                rewrite_segment_names(&variant_txt),
                Some(primary),
                alts,
                Vec::new(),
                ext,
            )
        }
        Flavor::Sextb => {
            let (body, urls) = rewrite_segments_to_table(&variant_txt, &variant_url);
            (body, None, Vec::new(), urls, ".jpeg".to_string())
        }
    };

    {
        let mut store = state.sessions.write().await;
        let Some(s) = store.get_mut(token) else {
            return Err(PlaylistError::NotFound);
        };
        s.base = base;
        s.alt_bases = alt_bases;
        s.consecutive_gaps = 0;
        s.host_state = Arc::new(SurritHostState::new(is_c_surrit(&variant_url)));
        s.seg_ext = seg_ext;
        s.segments = segments;
        s.segment_gen = s.segment_gen.wrapping_add(1);
        s.embed_url = embed_url;
        s.refresh_cooldown_until = None;
        // `segment()` reads the flavor back out, so an embed-resolved one has to
        // land here or the bodies get handled as missav's.
        s.flavor = flavor;
    }

    let segs = count_ts_segments(&body);
    Ok((body, variant_url, segs, filename))
}

struct MissavPlan {
    primary: String,
    alts: Vec<String>,
    had_gaps: bool,
    host_state: Arc<SurritHostState>,
}

enum SegmentPlan {
    Missav(MissavPlan),
    Sextb {
        idx: usize,
        url: String,
        segment_gen: u64,
        can_refresh: bool,
        refresh_lock: Arc<tokio::sync::Mutex<()>>,
    },
}

fn ts_response(body: Body) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp2t")
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn reset_gaps(state: &AppState, token: &str) {
    let mut store = state.sessions.write().await;
    if let Some(s) = store.get_mut(token) {
        s.consecutive_gaps = 0;
    }
}

fn is_transient_status(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn push_missav_candidates(
    out: &mut Vec<String>,
    url: &str,
    host_state: &SurritHostState,
    tried: &HashSet<String>,
) {
    let rewritten = host_state.rewrite_url(url);
    if !tried.contains(&rewritten) && !out.contains(&rewritten) {
        out.push(rewritten.clone());
    }
    if let Some(sib) = sibling_surrit_url(&rewritten)
        && !(is_c_surrit(&sib) && host_state.is_c_surrit_blocked())
        && !tried.contains(&sib)
        && !out.contains(&sib)
    {
        out.push(sib);
    }
}

async fn fetch_missav_segment<F, Fut>(
    state: &AppState,
    token: &str,
    file: &str,
    plan: MissavPlan,
    mut fetch: F,
) -> Response
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = color_eyre::eyre::Result<(StatusCode, bytes::Bytes)>>,
{
    let MissavPlan {
        primary,
        alts,
        had_gaps,
        host_state,
    } = plan;
    let effective_primary = host_state.rewrite_url(&primary);
    let mut tried = HashSet::new();
    tried.insert(effective_primary.clone());

    let (mut hard_missing, mut last_status, seed_fallback) =
        match fetch(effective_primary.clone()).await {
            Ok((status, buf)) if status.is_success() => {
                if had_gaps {
                    reset_gaps(state, token).await;
                }
                info!(
                    token = %short(token),
                    file = %file,
                    kib = format!("{:.0}", buf.len() as f64 / 1024.0),
                    skipped = 0,
                    "SEG 200"
                );
                return ts_response(Body::from(buf));
            }
            Ok((StatusCode::TOO_MANY_REQUESTS, _)) if is_c_surrit(&effective_primary) => {
                host_state.record_c_surrit_429();
                info!(
                    token = %short(token),
                    file = %file,
                    url = %effective_primary,
                    "c.surrit.com returned 429; locking off and retrying bare surrit.com"
                );
                (false, StatusCode::TOO_MANY_REQUESTS, true)
            }
            Ok((status, body))
                if matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) =>
            {
                let hm = status == StatusCode::FORBIDDEN && hls::is_hard_origin_missing(&body);
                if hm && is_bare_surrit(&effective_primary) {
                    host_state.record_bare_hard_403();
                }
                (hm, status, true)
            }
            Ok((status, _)) => {
                info!(token = %short(token), file = %file, status = status.as_u16(), "SEG");
                return status.into_response();
            }
            Err(e) => {
                error!(token = %short(token), file = %file, "ERR segment {e:#}");
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        };

    if seed_fallback {
        let mut queue = Vec::new();
        push_missav_candidates(&mut queue, &effective_primary, &host_state, &tried);
        for alt in &alts {
            push_missav_candidates(&mut queue, alt, &host_state, &tried);
        }

        let mut i = 0;
        while i < queue.len() {
            let raw_url = queue[i].clone();
            i += 1;
            if is_c_surrit(&raw_url) && host_state.is_c_surrit_blocked() {
                continue;
            }
            if !tried.insert(raw_url.clone()) {
                continue;
            }
            match fetch(raw_url.clone()).await {
                Ok((st, buf)) if st.is_success() => {
                    if had_gaps {
                        reset_gaps(state, token).await;
                    }
                    info!(
                        token = %short(token),
                        file = %file,
                        kib = format!("{:.0}", buf.len() as f64 / 1024.0),
                        alt = true,
                        "SEG 200"
                    );
                    return ts_response(Body::from(buf));
                }
                Ok((StatusCode::TOO_MANY_REQUESTS, _)) if is_c_surrit(&raw_url) => {
                    host_state.record_c_surrit_429();
                    info!(
                        token = %short(token),
                        file = %file,
                        url = %raw_url,
                        "c.surrit.com fallback returned 429; locking off"
                    );
                    if let Some(bare) = sibling_surrit_url(&raw_url)
                        && !tried.contains(&bare)
                    {
                        queue.insert(i, bare);
                    }
                    last_status = StatusCode::TOO_MANY_REQUESTS;
                }
                Ok((st, b)) => {
                    if st == StatusCode::FORBIDDEN && hls::is_hard_origin_missing(&b) {
                        hard_missing = true;
                        if is_bare_surrit(&raw_url) {
                            host_state.record_bare_hard_403();
                        }
                    }
                    last_status = st;
                }
                Err(e) => {
                    info!(
                        token = %short(token),
                        file = %file,
                        alt_url = %raw_url,
                        "alt segment fetch failed: {e}"
                    );
                }
            }
        }
    }

    // If every variant is missing at origin (`BucketPunish` / `AccessDenied`),
    // bridge up to MAX_CONSECUTIVE_GAPS isolated holes with a TS null packet so
    // VLC advances to the next cached segment instead of aborting.
    if hard_missing {
        let gap = {
            let mut store = state.sessions.write().await;
            store.get_mut(token).and_then(|s| {
                if s.consecutive_gaps < MAX_CONSECUTIVE_GAPS {
                    s.consecutive_gaps += 1;
                    Some(s.consecutive_gaps)
                } else {
                    None
                }
            })
        };
        if let Some(gap) = gap {
            info!(
                token = %short(token),
                file = %file,
                gap,
                "SEG 200 gap (all variants missing at origin)"
            );
            return ts_response(Body::from(hls::TS_NULL_PACKET.as_slice()));
        }
    }

    info!(
        token = %short(token),
        file = %file,
        status = last_status.as_u16(),
        "SEG"
    );
    last_status.into_response()
}

async fn fetch_sextb_segment_once(
    client: &reqwest::Client,
    url: &str,
) -> color_eyre::eyre::Result<(StatusCode, bytes::Bytes)> {
    // The referer is decided per fetched URL, not per flavor: the segment
    // host is usually a third one, and a foreign Referer there gets `429`.
    let mut result = None;
    for attempt in 0..2u8 {
        let res = fetch_bytes(client, url, Flavor::headers_for).await;
        let should_retry = attempt == 0
            && match &res {
                Ok((status, _)) => is_transient_status(*status),
                Err(_) => true,
            };
        result = Some(res);
        if !should_retry {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    result.expect("sextb fetch loop ran at least once")
}

fn sextb_ok_response(token: &str, file: &str, buf: bytes::Bytes) -> Response {
    // sextb wraps each segment in a real PNG; ffmpeg-based players
    // reject the whole stream unless the header comes off first.
    let skipped = hls::fake_header_len(&buf);
    let buf = buf.slice(skipped..);
    info!(
        token = %short(token),
        file = %file,
        kib = format!("{:.0}", buf.len() as f64 / 1024.0),
        skipped,
        "SEG 200"
    );
    ts_response(Body::from(buf))
}

async fn refresh_f4stream_session(
    state: &AppState,
    token: &str,
    idx: usize,
    gen_before: u64,
    failed_url: &str,
    refresh_lock: Arc<tokio::sync::Mutex<()>>,
) -> Option<String> {
    // Singleflight per session; never hold `state.sessions` across network `.await`.
    let _guard = refresh_lock.lock().await;

    let (embed_url, max_height) = {
        let store = state.sessions.read().await;
        let s = store.get(token)?;
        if s.segment_gen != gen_before {
            return s
                .segments
                .get(idx)
                .filter(|u| u.as_str() != failed_url)
                .cloned();
        }
        if s.refresh_cooldown_until
            .is_some_and(|until| Instant::now() < until)
        {
            info!(token = %short(token), "F4Stream refresh skipped (cooldown active)");
            return None;
        }
        (s.embed_url.clone()?, s.max_height)
    };

    info!(token = %short(token), %embed_url, idx, "F4Stream 403 — refreshing signed URLs");
    let refreshed = resolve_stream_from_master(&state.client, &embed_url, max_height)
        .await
        .and_then(|stream| {
            if stream.flavor != Flavor::Sextb {
                return Err(color_eyre::eyre::eyre!(
                    "refreshed stream from {embed_url} changed flavor to {:?}",
                    stream.flavor
                ));
            }
            let (_, new_segments) =
                rewrite_segments_to_table(&stream.variant_txt, &stream.variant_url);
            Ok((stream.variant_url, new_segments))
        });

    let mut store = state.sessions.write().await;
    let s = store.get_mut(token)?;
    if s.segment_gen != gen_before {
        return s
            .segments
            .get(idx)
            .cloned()
            .filter(|u| u.as_str() != failed_url);
    }

    match refreshed {
        Ok((variant_url, new_segments)) => {
            if new_segments.len() != s.segments.len() {
                warn!(
                    token = %short(token),
                    old_len = s.segments.len(),
                    new_len = new_segments.len(),
                    "F4Stream refresh segment count changed"
                );
            }
            if idx >= new_segments.len() {
                s.refresh_cooldown_until = Some(Instant::now() + state.refresh_error_cooldown);
                warn!(
                    token = %short(token),
                    idx,
                    new_len = new_segments.len(),
                    "F4Stream refresh returned fewer segments than requested index"
                );
                return None;
            }
            s.refresh_cooldown_until = Some(Instant::now() + state.refresh_cooldown);
            let next_url = new_segments.get(idx).cloned();
            s.segments = new_segments;
            s.segment_gen = s.segment_gen.wrapping_add(1);
            info!(
                token = %short(token),
                %variant_url,
                gen = s.segment_gen,
                segs = s.segments.len(),
                "F4Stream signed URLs refreshed"
            );
            next_url.filter(|u| u.as_str() != failed_url)
        }
        Err(e) => {
            s.refresh_cooldown_until = Some(Instant::now() + state.refresh_error_cooldown);
            warn!(token = %short(token), "F4Stream refresh failed: {e:#}");
            None
        }
    }
}

async fn segment(state: AppState, token: String, file: String) -> Response {
    let plan = {
        let store = state.sessions.read().await;
        match store.get(&token) {
            None => Err(StatusCode::CONFLICT),
            Some(s) => match s.flavor {
                // Disguise is name-only: swap the extension back and append to base.
                Flavor::Missav => {
                    let upstream_name = file.replacen(".ts", &s.seg_ext, 1);
                    match s.base.as_ref() {
                        Some(base) => {
                            let primary = format!("{base}{upstream_name}");
                            let alts = s
                                .alt_bases
                                .iter()
                                .map(|base| format!("{base}{upstream_name}"))
                                .collect();
                            Ok(SegmentPlan::Missav(MissavPlan {
                                primary,
                                alts,
                                had_gaps: s.consecutive_gaps > 0,
                                host_state: Arc::clone(&s.host_state),
                            }))
                        }
                        None => Err(StatusCode::CONFLICT),
                    }
                }
                // Disguise is a signed absolute URL: look it up by the name's index.
                Flavor::Sextb => {
                    if s.segments.is_empty() {
                        Err(StatusCode::CONFLICT)
                    } else if let Some((idx, url)) = hls::segment_index(&file)
                        .and_then(|idx| s.segments.get(idx).cloned().map(|url| (idx, url)))
                    {
                        Ok(SegmentPlan::Sextb {
                            idx,
                            url,
                            segment_gen: s.segment_gen,
                            can_refresh: s.embed_url.is_some(),
                            refresh_lock: Arc::clone(&s.refresh_lock),
                        })
                    } else {
                        Err(StatusCode::NOT_FOUND)
                    }
                }
            },
        }
    };

    let plan = match plan {
        Ok(plan) => plan,
        Err(StatusCode::NOT_FOUND) => {
            info!(token = %short(&token), file = %file, "404 segment out of range");
            return (StatusCode::NOT_FOUND, "segment out of range").into_response();
        }
        Err(_) => {
            info!(token = %short(&token), file = %file, "409 no playlist loaded");
            return (StatusCode::CONFLICT, "load the playlist URL first").into_response();
        }
    };

    match plan {
        SegmentPlan::Sextb {
            idx,
            url,
            segment_gen,
            can_refresh,
            refresh_lock,
        } => match fetch_sextb_segment_once(&state.client, &url).await {
            Ok((status, buf)) if status.is_success() => sextb_ok_response(&token, &file, buf),
            Ok((StatusCode::FORBIDDEN, _)) if can_refresh => {
                if let Some(new_url) =
                    refresh_f4stream_session(&state, &token, idx, segment_gen, &url, refresh_lock)
                        .await
                {
                    match fetch_sextb_segment_once(&state.client, &new_url).await {
                        Ok((status, buf)) if status.is_success() => {
                            sextb_ok_response(&token, &file, buf)
                        }
                        Ok((status, _)) => {
                            info!(
                                token = %short(&token),
                                file = %file,
                                status = status.as_u16(),
                                "SEG after F4Stream refresh"
                            );
                            status.into_response()
                        }
                        Err(e) => {
                            error!(
                                token = %short(&token),
                                file = %file,
                                "ERR segment after F4Stream refresh {e:#}"
                            );
                            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
                        }
                    }
                } else {
                    info!(token = %short(&token), file = %file, status = 403, "SEG");
                    StatusCode::FORBIDDEN.into_response()
                }
            }
            Ok((status, _)) => {
                info!(token = %short(&token), file = %file, status = status.as_u16(), "SEG");
                status.into_response()
            }
            Err(e) => {
                error!(token = %short(&token), file = %file, "ERR segment {e:#}");
                (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
            }
        },
        SegmentPlan::Missav(plan) => {
            let client = state.client.clone();
            fetch_missav_segment(&state, &token, &file, plan, move |url| {
                let client = client.clone();
                async move { fetch_bytes(&client, &url, Flavor::headers_for).await }
            })
            .await
        }
    }
}

async fn fallback() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        "usage: /s/<token>/<code>.m3u8  (create a session with `javinfo open <code>`)\n",
    )
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        "usage: /s/<token>/<code>.m3u8  (create a session with `javinfo open <code>`)\n",
    )
        .into_response()
}

fn is_token(token: &str) -> bool {
    TOKEN_RE.is_match(token)
}

fn short(token: &str) -> &str {
    &token[..8.min(token.len())]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::session::Session;

    const BUCKET_PUNISH_XML: &str =
        "<?xml version=\"1.0\"?><Error><Code>BucketPunish</Code></Error>";

    async fn spawn_server(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn make_session(token: &str, master: String, max_height: u32) -> Session {
        Session {
            token: token.to_string(),
            code: "HDKA-326".to_string(),
            dvd_id: None,
            title: None,
            jacket_url: None,
            provider: Some("missav".to_string()),
            master,
            variants: vec![],
            max_height,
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
            expires_at: None,
        }
    }

    #[tokio::test]
    async fn missav_segment_falls_back_across_variants_and_bridges_bounded_bucket_punish() {
        let upstream = Router::new()
            .route(
                "/id/playlist.m3u8",
                get(|| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=854x480\n\
                     480p/video.m3u8\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1280x720\n\
                     720p/video.m3u8\n"
                }),
            )
            // 480p playlist is evicted, 720p playlist is still cached.
            .route(
                "/id/480p/video.m3u8",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/720p/video.m3u8",
                get(|| async {
                    "#EXTM3U\n#EXTINF:4.0,\nvideo0.jpeg\n#EXTINF:4.0,\nvideo1.jpeg\n\
                     #EXTINF:4.0,\nvideo2.jpeg\n#EXTINF:4.0,\nvideo3.jpeg\n\
                     #EXTINF:4.0,\nvideo4.jpeg\n#EXTINF:4.0,\nvideo5.jpeg\n\
                     #EXTINF:4.0,\nvideo6.jpeg\n"
                }),
            )
            // video0: primary 720p hits.
            .route("/id/720p/video0.jpeg", get(|| async { b"ts-720-0".as_slice() }))
            // video1: 720p BucketPunish, 480p hits -> fallback rescues it!
            .route(
                "/id/720p/video1.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route("/id/480p/video1.jpeg", get(|| async { b"ts-480-1".as_slice() }))
            // video2..=5: both variants BucketPunish -> first 3 bridged, 4th returns 403.
            .route(
                "/id/720p/video2.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/480p/video2.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/720p/video3.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/480p/video3.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/720p/video4.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/480p/video4.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/720p/video5.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            .route(
                "/id/480p/video5.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, BUCKET_PUNISH_XML) }),
            )
            // video6: plain non-BucketPunish 403 on both -> must NOT emit null packet.
            .route(
                "/id/720p/video6.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, "<html>WAF</html>") }),
            )
            .route(
                "/id/480p/video6.jpeg",
                get(|| async { (StatusCode::FORBIDDEN, "<html>WAF</html>") }),
            );

        let up_base = spawn_server(upstream).await;
        let client = reqwest::Client::new();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "0123456789abcdef0123456789abcdef";
        state
            .sessions
            .write()
            .await
            .insert(make_session(token, format!("{up_base}/id/playlist.m3u8"), 480));

        let proxy_base = spawn_server(router(state)).await;

        // 1. Playlist falls through 480p 403 -> 720p 200.
        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        assert!(pl.text().await.unwrap().contains("video0.ts"));

        // 2. Primary segment hits.
        let r0 = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r0.status(), StatusCode::OK);
        assert_eq!(r0.bytes().await.unwrap().as_ref(), b"ts-720-0");

        // 3. Evicted primary falls back to 480p alt_base.
        let r1 = client
            .get(format!("{proxy_base}/s/{token}/video1.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.bytes().await.unwrap().as_ref(), b"ts-480-1");

        // 4. Plain WAF 403 (not BucketPunish) is surfaced directly.
        let r6 = client
            .get(format!("{proxy_base}/s/{token}/video6.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r6.status(), StatusCode::FORBIDDEN);

        // 5. Three consecutive all-variant BucketPunish segments are bridged with TS_NULL_PACKET.
        for seg in ["video2.ts", "video3.ts", "video4.ts"] {
            let r = client
                .get(format!("{proxy_base}/s/{token}/{seg}"))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{seg} should be bridged");
            assert_eq!(r.bytes().await.unwrap().as_ref(), &hls::TS_NULL_PACKET);
        }

        // 6. 4th consecutive BucketPunish trips the cap and returns 403.
        let r5 = client
            .get(format!("{proxy_base}/s/{token}/video5.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r5.status(), StatusCode::FORBIDDEN);

        // 7. A real segment resets the consecutive gap counter.
        let r0_again = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r0_again.status(), StatusCode::OK);

        let r2_again = client
            .get(format!("{proxy_base}/s/{token}/video2.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r2_again.status(), StatusCode::OK);
        assert_eq!(r2_again.bytes().await.unwrap().as_ref(), &hls::TS_NULL_PACKET);
    }

    #[tokio::test]
    async fn bridges_access_denied_and_preserves_jpg_extension() {
        const ACCESS_DENIED_XML: &str =
            "<?xml version=\"1.0\"?><Error><Code>AccessDenied</Code></Error>";
        let upstream = Router::new()
            .route(
                "/id/playlist.m3u8",
                get(|| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1280x720\n\
                     720p/video.m3u8\n"
                }),
            )
            .route(
                "/id/720p/video.m3u8",
                get(|| async { "#EXTM3U\n#EXTINF:4.0,\nvideo0.jpg\n#EXTINF:4.0,\nvideo1.jpg\n" }),
            )
            .route("/id/720p/video0.jpg", get(|| async { b"ts-jpg-0".as_slice() }))
            .route(
                "/id/720p/video1.jpg",
                get(|| async { (StatusCode::FORBIDDEN, ACCESS_DENIED_XML) }),
            );

        let up_base = spawn_server(upstream).await;
        let client = reqwest::Client::new();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "abcdef0123456789abcdef0123456789";
        state
            .sessions
            .write()
            .await
            .insert(make_session(token, format!("{up_base}/id/playlist.m3u8"), 720));

        let proxy_base = spawn_server(router(state)).await;
        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        assert!(pl.text().await.unwrap().contains("video0.ts"));

        // Preserves `.jpg` upstream extension.
        let r0 = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r0.status(), StatusCode::OK);
        assert_eq!(r0.bytes().await.unwrap().as_ref(), b"ts-jpg-0");

        // Bridges OSS AccessDenied.
        let r1 = client
            .get(format!("{proxy_base}/s/{token}/video1.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.bytes().await.unwrap().as_ref(), &hls::TS_NULL_PACKET);
    }

    #[tokio::test]
    async fn c_surrit_429_immediately_retries_bare_and_locks_off() {
        let client = reqwest::Client::new();
        let state = AppState::new(client, 1080, 0, "127.0.0.1".into());
        let token = "fedcba9876543210fedcba9876543210";
        state
            .sessions
            .write()
            .await
            .insert(make_session(token, "https://c.surrit.com/id/playlist.m3u8".into(), 720));

        let host_state = Arc::new(SurritHostState::new(true));
        let seen = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));

        let seen_c = Arc::clone(&seen);
        let resp = fetch_missav_segment(
            &state,
            token,
            "video0.ts",
            MissavPlan {
                primary: "https://c.surrit.com/id/720p/video0.jpeg".into(),
                alts: vec![],
                had_gaps: false,
                host_state: Arc::clone(&host_state),
            },
            move |url| {
                let seen_c = Arc::clone(&seen_c);
                async move {
                    seen_c.lock().await.push(url.clone());
                    if url.starts_with("https://c.surrit.com/") {
                        Ok((StatusCode::TOO_MANY_REQUESTS, bytes::Bytes::new()))
                    } else {
                        Ok((StatusCode::OK, bytes::Bytes::from_static(b"bare-ok")))
                    }
                }
            },
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(host_state.is_c_surrit_blocked());
        assert_eq!(
            *seen.lock().await,
            vec![
                "https://c.surrit.com/id/720p/video0.jpeg",
                "https://surrit.com/id/720p/video0.jpeg",
            ]
        );

        // Next segment goes directly to bare surrit.com without touching c.surrit.com.
        seen.lock().await.clear();
        let seen_c = Arc::clone(&seen);
        let resp2 = fetch_missav_segment(
            &state,
            token,
            "video1.ts",
            MissavPlan {
                primary: "https://c.surrit.com/id/720p/video1.jpeg".into(),
                alts: vec![],
                had_gaps: false,
                host_state: Arc::clone(&host_state),
            },
            move |url| {
                let seen_c = Arc::clone(&seen_c);
                async move {
                    seen_c.lock().await.push(url);
                    Ok((StatusCode::OK, bytes::Bytes::from_static(b"bare-ok-2")))
                }
            },
        )
        .await;
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(
            *seen.lock().await,
            vec!["https://surrit.com/id/720p/video1.jpeg"]
        );
    }

    #[tokio::test]
    async fn c_surrit_primary_404_and_403_fall_back_to_bare_sibling() {
        for status in [StatusCode::NOT_FOUND, StatusCode::FORBIDDEN] {
            let client = reqwest::Client::new();
            let state = AppState::new(client, 1080, 0, "127.0.0.1".into());
            let token = "22222222222222222222222222222222";
            state.sessions.write().await.insert(make_session(
                token,
                "https://c.surrit.com/id/playlist.m3u8".into(),
                720,
            ));

            let host_state = Arc::new(SurritHostState::new(true));
            let seen = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
            let seen_c = Arc::clone(&seen);
            let resp = fetch_missav_segment(
                &state,
                token,
                "video0.ts",
                MissavPlan {
                    primary: "https://c.surrit.com/id/720p/video0.jpeg".into(),
                    alts: vec![],
                    had_gaps: false,
                    host_state: Arc::clone(&host_state),
                },
                move |url| {
                    let seen_c = Arc::clone(&seen_c);
                    async move {
                        seen_c.lock().await.push(url.clone());
                        if url.starts_with("https://c.surrit.com/") {
                            Ok((status, bytes::Bytes::from_static(b"missing")))
                        } else {
                            Ok((StatusCode::OK, bytes::Bytes::from_static(b"bare-rescue")))
                        }
                    }
                },
            )
            .await;

            assert_eq!(resp.status(), StatusCode::OK, "status={status}");
            let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
            assert_eq!(body.as_ref(), b"bare-rescue");
            assert_eq!(
                *seen.lock().await,
                vec![
                    "https://c.surrit.com/id/720p/video0.jpeg",
                    "https://surrit.com/id/720p/video0.jpeg",
                ]
            );
        }
    }

    #[tokio::test]
    async fn bare_surrit_first_hard_403_falls_back_to_c_surrit_sibling() {
        let client = reqwest::Client::new();
        let state = AppState::new(client, 1080, 0, "127.0.0.1".into());
        let token = "33333333333333333333333333333333";
        state.sessions.write().await.insert(make_session(
            token,
            "https://surrit.com/id/playlist.m3u8".into(),
            720,
        ));

        let host_state = Arc::new(SurritHostState::new(false));
        let seen = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let seen_c = Arc::clone(&seen);
        let resp = fetch_missav_segment(
            &state,
            token,
            "video0.ts",
            MissavPlan {
                primary: "https://surrit.com/id/720p/video0.jpeg".into(),
                alts: vec![],
                had_gaps: false,
                host_state: Arc::clone(&host_state),
            },
            move |url| {
                let seen_c = Arc::clone(&seen_c);
                async move {
                    seen_c.lock().await.push(url.clone());
                    if url.starts_with("https://surrit.com/") {
                        Ok((
                            StatusCode::FORBIDDEN,
                            bytes::Bytes::from_static(BUCKET_PUNISH_XML.as_bytes()),
                        ))
                    } else {
                        Ok((StatusCode::OK, bytes::Bytes::from_static(b"c-rescue")))
                    }
                }
            },
        )
        .await;

        assert_eq!(resp.status(), StatusCode::OK);
        assert!(!host_state.prefers_c_surrit());
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(body.as_ref(), b"c-rescue");
        assert_eq!(
            *seen.lock().await,
            vec![
                "https://surrit.com/id/720p/video0.jpeg",
                "https://c.surrit.com/id/720p/video0.jpeg",
            ]
        );
    }

    #[tokio::test]
    async fn resolve_playlist_skips_empty_variant_before_canary() {
        let upstream = Router::new()
            .route(
                "/id/playlist.m3u8",
                get(|| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1280x720\n\
                     720p/video.m3u8\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=854x480\n\
                     480p/video.m3u8\n"
                }),
            )
            .route("/id/720p/video.m3u8", get(|| async { "#EXTM3U\n#EXT-X-ENDLIST\n" }))
            .route(
                "/id/480p/video.m3u8",
                get(|| async { "#EXTM3U\n#EXTINF:4.0,\nvideo0.jpeg\n" }),
            );

        let up_base = spawn_server(upstream).await;
        let client = reqwest::Client::new();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "44444444444444444444444444444444";
        state
            .sessions
            .write()
            .await
            .insert(make_session(token, format!("{up_base}/id/playlist.m3u8"), 720));

        let proxy_base = spawn_server(router(state)).await;
        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        let body = pl.text().await.unwrap();
        assert!(body.contains("video0.ts"), "{body}");
    }

    #[tokio::test]
    async fn sextb_retries_once_on_transient_status() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = Arc::clone(&hits);
        let upstream = Router::new().route(
            "/seg0",
            get(move || {
                let hits_c = Arc::clone(&hits_c);
                async move {
                    if hits_c.fetch_add(1, Ordering::SeqCst) == 0 {
                        (StatusCode::TOO_MANY_REQUESTS, Vec::new())
                    } else {
                        (StatusCode::OK, b"sextb-ok".to_vec())
                    }
                }
            }),
        );

        let up_base = spawn_server(upstream).await;
        let client = reqwest::Client::new();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "11111111111111111111111111111111";
        let mut s = make_session(token, "https://cdn.turboviplay.com/m.m3u8".into(), 720);
        s.flavor = Flavor::Sextb;
        s.segments = vec![format!("{up_base}/seg0")];
        state.sessions.write().await.insert(s);

        let proxy_base = spawn_server(router(state)).await;
        let r = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"sextb-ok");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    fn fake_png_ts(tag: u8) -> Vec<u8> {
        let mut buf = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        buf.resize(64, 0x00);
        for n in 0..6 {
            buf.push(0x47);
            buf.push(tag);
            buf.push(n);
            buf.resize(buf.len() + 185, 0xAA);
        }
        buf
    }

    fn f4stream_media_playlist(count: usize) -> String {
        let mut out = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:4\n");
        for i in 0..count {
            out.push_str(&format!("#EXTINF:4.0,\nseg_{i:05}.png\n"));
        }
        out
    }

    #[tokio::test]
    async fn f4stream_full_serve_flow_rewrites_relative_segments_and_strips_png() {
        use axum::extract::RawQuery;
        use axum::http::HeaderMap;
        use std::sync::Mutex;

        let seen_api = Arc::new(Mutex::new(
            None::<(Option<String>, Option<String>, Option<String>)>,
        ));
        let seen_api_c = Arc::clone(&seen_api);

        let upstream = Router::new()
            .route(
                "/old-embed",
                get(|| async {
                    (
                        StatusCode::MOVED_PERMANENTLY,
                        [(header::LOCATION, "/e/vid-1")],
                        "",
                    )
                }),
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
                            .get(header::ORIGIN)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let referer = headers
                            .get(header::REFERER)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        *seen_api_c.lock().unwrap() = Some((origin, referer, query));
                        r#"{"src":"/hls/vid-1/playlist.txt"}"#
                    }
                }),
            )
            .route(
                "/hls/vid-1/playlist.txt",
                get(|| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n\
                     720p/index.txt\n"
                }),
            )
            .route(
                "/hls/vid-1/720p/index.txt",
                get(|| async { f4stream_media_playlist(7) }),
            )
            .route(
                "/hls/vid-1/720p/{seg}",
                get(|Path(seg): Path<String>| async move {
                    let idx = seg
                        .strip_prefix("seg_")
                        .and_then(|s| s.strip_suffix(".png"))
                        .and_then(|s| s.parse::<u8>().ok())
                        .unwrap_or(0);
                    fake_png_ts(idx)
                }),
            );

        let up_base = spawn_server(upstream).await;
        let client = crate::util::http::build_client().unwrap();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "55555555555555555555555555555555";
        let embed_url = format!("{up_base}/old-embed");
        state
            .sessions
            .write()
            .await
            .insert(make_session(token, embed_url.clone(), 720));

        let proxy_base = spawn_server(router(state.clone())).await;
        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        let pl_body = pl.text().await.unwrap();
        for i in 0..7 {
            assert!(pl_body.contains(&format!("video{i}.ts")), "{pl_body}");
        }
        assert!(!pl_body.contains("seg_00000.png"), "{pl_body}");

        let (origin, referer, query) = seen_api.lock().unwrap().clone().unwrap();
        assert_eq!(origin.as_deref(), Some(up_base.as_str()));
        assert_eq!(referer.as_deref(), Some(format!("{up_base}/").as_str()));
        assert_eq!(
            query.as_deref(),
            Some("ab=0&sb=1&r=https%3A%2F%2Fsextb.net%2F")
        );

        let seg0 = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(seg0.status(), StatusCode::OK);
        let bytes = seg0.bytes().await.unwrap();
        assert_eq!(bytes.as_ref(), &fake_png_ts(0)[64..]);
        assert_eq!(bytes[0], 0x47);

        let store = state.sessions.read().await;
        let s = store.get(token).unwrap();
        assert_eq!(s.flavor, Flavor::Sextb);
        assert_eq!(s.embed_url.as_deref(), Some(embed_url.as_str()));
        assert_eq!(s.segment_gen, 1);
    }

    #[tokio::test]
    async fn f4stream_mid_session_403_refreshes_once_with_singleflight() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let api_hits = Arc::new(AtomicUsize::new(0));
        let v1_expired = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(tokio::sync::Barrier::new(2));

        let api_hits_c = Arc::clone(&api_hits);
        let v1_expired_c = Arc::clone(&v1_expired);
        let barrier_c = Arc::clone(&barrier);

        let upstream = Router::new()
            .route(
                "/e/vid-sf",
                get(|| async { r#"<div data-api="/api/play/vid-sf"></div>"# }),
            )
            .route(
                "/api/play/vid-sf",
                get(move || {
                    let api_hits_c = Arc::clone(&api_hits_c);
                    async move {
                        let n = api_hits_c.fetch_add(1, Ordering::SeqCst) + 1;
                        if n > 1 {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                        format!(r#"{{"src":"/hls/v{n}/playlist.txt"}}"#)
                    }
                }),
            )
            .route(
                "/hls/{ver}/playlist.txt",
                get(|Path(_ver): Path<String>| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n\
                     720p/index.txt\n"
                }),
            )
            .route(
                "/hls/{ver}/720p/index.txt",
                get(|Path(_ver): Path<String>| async { f4stream_media_playlist(7) }),
            )
            .route(
                "/hls/{ver}/720p/{seg}",
                get(move |Path((ver, seg)): Path<(String, String)>| {
                    let v1_expired_c = Arc::clone(&v1_expired_c);
                    let barrier_c = Arc::clone(&barrier_c);
                    async move {
                        let idx = seg
                            .strip_prefix("seg_")
                            .and_then(|s| s.strip_suffix(".png"))
                            .and_then(|s| s.parse::<u8>().ok())
                            .unwrap_or(0);
                        if ver == "v1" && v1_expired_c.load(Ordering::SeqCst) {
                            if idx == 2 || idx == 3 {
                                tokio::time::timeout(Duration::from_secs(5), barrier_c.wait())
                                    .await
                                    .expect("barrier wait timed out");
                            }
                            return (StatusCode::FORBIDDEN, Vec::new());
                        }
                        let tag = if ver == "v2" { 0x20 + idx } else { 0x10 + idx };
                        (StatusCode::OK, fake_png_ts(tag))
                    }
                }),
            );

        let up_base = spawn_server(upstream).await;
        let client = crate::util::http::build_client().unwrap();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "66666666666666666666666666666666";
        let embed_url = format!("{up_base}/e/vid-sf");
        state
            .sessions
            .write()
            .await
            .insert(make_session(token, embed_url.clone(), 720));

        let proxy_base = spawn_server(router(state.clone())).await;

        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);

        // Signed URL v1 expires mid-session; two concurrent segment fetches must trigger one refresh.
        v1_expired.store(true, Ordering::SeqCst);
        let (r2, r3) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                client
                    .get(format!("{proxy_base}/s/{token}/video2.ts"))
                    .send(),
                client
                    .get(format!("{proxy_base}/s/{token}/video3.ts"))
                    .send()
            )
        })
        .await
        .expect("concurrent singleflight refresh timed out");
        let r2 = r2.unwrap();
        let r3 = r3.unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(r3.status(), StatusCode::OK);
        assert_eq!(r2.bytes().await.unwrap().as_ref(), &fake_png_ts(0x22)[64..]);
        assert_eq!(r3.bytes().await.unwrap().as_ref(), &fake_png_ts(0x23)[64..]);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);

        let store = state.sessions.read().await;
        let s = store.get(token).unwrap();
        assert_eq!(s.embed_url.as_deref(), Some(embed_url.as_str()));
        assert_eq!(s.segment_gen, 2);
    }

    #[tokio::test]
    async fn f4stream_refresh_cooldown_prevents_retry_loop_on_persistent_403() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let api_hits = Arc::new(AtomicUsize::new(0));
        let api_hits_c = Arc::clone(&api_hits);

        let upstream = Router::new()
            .route(
                "/e/vid-403",
                get(|| async { r#"<div data-api="/api/play/vid-403"></div>"# }),
            )
            .route(
                "/api/play/vid-403",
                get(move || {
                    let api_hits_c = Arc::clone(&api_hits_c);
                    async move {
                        let n = api_hits_c.fetch_add(1, Ordering::SeqCst) + 1;
                        format!(r#"{{"src":"/hls/v{n}/playlist.txt"}}"#)
                    }
                }),
            )
            .route(
                "/hls/{ver}/playlist.txt",
                get(|Path(_ver): Path<String>| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n\
                     720p/index.txt\n"
                }),
            )
            .route(
                "/hls/{ver}/720p/index.txt",
                get(|Path(_ver): Path<String>| async { f4stream_media_playlist(7) }),
            )
            .route(
                "/hls/{ver}/720p/{seg}",
                get(|Path((_ver, _seg)): Path<(String, String)>| async {
                    (StatusCode::FORBIDDEN, "denied")
                }),
            );

        let up_base = spawn_server(upstream).await;
        let client = crate::util::http::build_client().unwrap();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "77777777777777777777777777777777";
        state.sessions.write().await.insert(make_session(
            token,
            format!("{up_base}/e/vid-403"),
            720,
        ));

        let proxy_base = spawn_server(router(state)).await;

        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);

        // First 403 refreshes once (v1 -> v2); refreshed v2 still returns 403 and must not loop.
        let r0 = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r0.status(), StatusCode::FORBIDDEN);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);

        // Subsequent 403 within cooldown must not re-hit `/api/play/`.
        let r1 = client
            .get(format!("{proxy_base}/s/{token}/video1.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::FORBIDDEN);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn f4stream_refresh_succeeds_after_cooldown_expires() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let api_hits = Arc::new(AtomicUsize::new(0));
        let active_ver = Arc::new(AtomicUsize::new(1));
        let api_hits_c = Arc::clone(&api_hits);
        let active_ver_c = Arc::clone(&active_ver);

        let upstream = Router::new()
            .route(
                "/e/vid-cd",
                get(|| async { r#"<div data-api="/api/play/vid-cd"></div>"# }),
            )
            .route(
                "/api/play/vid-cd",
                get(move || {
                    let api_hits_c = Arc::clone(&api_hits_c);
                    async move {
                        let n = api_hits_c.fetch_add(1, Ordering::SeqCst) + 1;
                        format!(r#"{{"src":"/hls/v{n}/playlist.txt"}}"#)
                    }
                }),
            )
            .route(
                "/hls/{ver}/playlist.txt",
                get(|Path(_ver): Path<String>| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n\
                     720p/index.txt\n"
                }),
            )
            .route(
                "/hls/{ver}/720p/index.txt",
                get(|Path(_ver): Path<String>| async { f4stream_media_playlist(7) }),
            )
            .route(
                "/hls/{ver}/720p/{seg}",
                get(move |Path((ver, seg)): Path<(String, String)>| {
                    let active_ver_c = Arc::clone(&active_ver_c);
                    async move {
                        let v = ver
                            .strip_prefix('v')
                            .and_then(|s| s.parse::<usize>().ok())
                            .unwrap_or(0);
                        if v < active_ver_c.load(Ordering::SeqCst) {
                            return (StatusCode::FORBIDDEN, Vec::new());
                        }
                        let idx = seg
                            .strip_prefix("seg_")
                            .and_then(|s| s.strip_suffix(".png"))
                            .and_then(|s| s.parse::<u8>().ok())
                            .unwrap_or(0);
                        (StatusCode::OK, fake_png_ts((v as u8) * 0x10 + idx))
                    }
                }),
            );

        let up_base = spawn_server(upstream).await;
        let client = crate::util::http::build_client().unwrap();
        let mut state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        state.refresh_cooldown = Duration::from_millis(20);
        let token = "88888888888888888888888888888888";
        state.sessions.write().await.insert(make_session(
            token,
            format!("{up_base}/e/vid-cd"),
            720,
        ));

        let proxy_base = spawn_server(router(state.clone())).await;

        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);

        // Expire v1 -> first refresh to v2 succeeds.
        active_ver.store(2, Ordering::SeqCst);
        let r0 = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r0.status(), StatusCode::OK);
        assert_eq!(r0.bytes().await.unwrap().as_ref(), &fake_png_ts(0x20)[64..]);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);

        // Immediately expire v2 -> gated by refresh_cooldown.
        active_ver.store(3, Ordering::SeqCst);
        let gated = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(gated.status(), StatusCode::FORBIDDEN);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);

        // Wait past refresh_cooldown -> refresh to v3 succeeds.
        tokio::time::sleep(Duration::from_millis(40)).await;
        let recovered = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(recovered.status(), StatusCode::OK);
        assert_eq!(
            recovered.bytes().await.unwrap().as_ref(),
            &fake_png_ts(0x30)[64..]
        );
        assert_eq!(api_hits.load(Ordering::SeqCst), 3);

        let store = state.sessions.read().await;
        assert_eq!(store.get(token).unwrap().segment_gen, 3);
    }

    #[tokio::test]
    async fn direct_f4stream_playlist_403_does_not_refresh() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let expired = Arc::new(AtomicBool::new(false));
        let seg_hits = Arc::new(AtomicUsize::new(0));
        let expired_c = Arc::clone(&expired);
        let seg_hits_c = Arc::clone(&seg_hits);

        let upstream = Router::new()
            .route(
                "/hls/direct/720p/index.txt",
                get(|| async { f4stream_media_playlist(2) }),
            )
            .route(
                "/hls/direct/720p/{seg}",
                get(move |Path(_seg): Path<String>| {
                    let expired_c = Arc::clone(&expired_c);
                    let seg_hits_c = Arc::clone(&seg_hits_c);
                    async move {
                        seg_hits_c.fetch_add(1, Ordering::SeqCst);
                        if expired_c.load(Ordering::SeqCst) {
                            (StatusCode::FORBIDDEN, Vec::new())
                        } else {
                            (StatusCode::OK, fake_png_ts(0x10))
                        }
                    }
                }),
            );

        let up_base = spawn_server(upstream).await;
        let client = crate::util::http::build_client().unwrap();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "99999999999999999999999999999999";
        let mut s = make_session(token, format!("{up_base}/hls/direct/720p/index.txt"), 720);
        s.flavor = Flavor::Sextb;
        s.embed_url = None;
        s.segments = vec![
            format!("{up_base}/hls/direct/720p/seg_00000.png"),
            format!("{up_base}/hls/direct/720p/seg_00001.png"),
        ];
        state.sessions.write().await.insert(s);

        let proxy_base = spawn_server(router(state.clone())).await;

        expired.store(true, Ordering::SeqCst);
        let r0 = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r0.status(), StatusCode::FORBIDDEN);
        assert_eq!(seg_hits.load(Ordering::SeqCst), 1);

        let store = state.sessions.read().await;
        let s = store.get(token).unwrap();
        assert!(s.embed_url.is_none());
        assert_eq!(s.segment_gen, 0);
        assert!(s.refresh_cooldown_until.is_none());
    }

    #[tokio::test]
    async fn f4stream_transient_refresh_failure_uses_error_cooldown_and_recovers() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let api_hits = Arc::new(AtomicUsize::new(0));
        let v1_expired = Arc::new(AtomicBool::new(false));
        let api_hits_c = Arc::clone(&api_hits);
        let v1_expired_c = Arc::clone(&v1_expired);

        let upstream = Router::new()
            .route(
                "/e/vid-err",
                get(|| async { r#"<div data-api="/api/play/vid-err"></div>"# }),
            )
            .route(
                "/api/play/vid-err",
                get(move || {
                    let api_hits_c = Arc::clone(&api_hits_c);
                    async move {
                        let n = api_hits_c.fetch_add(1, Ordering::SeqCst) + 1;
                        if n == 2 {
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "transient upstream error".to_string(),
                            )
                        } else {
                            let ver = if n == 1 { 1 } else { 2 };
                            (
                                StatusCode::OK,
                                format!(r#"{{"src":"/hls/v{ver}/playlist.txt"}}"#),
                            )
                        }
                    }
                }),
            )
            .route(
                "/hls/{ver}/playlist.txt",
                get(|Path(_ver): Path<String>| async {
                    "#EXTM3U\n\
                     #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n\
                     720p/index.txt\n"
                }),
            )
            .route(
                "/hls/{ver}/720p/index.txt",
                get(|Path(_ver): Path<String>| async { f4stream_media_playlist(7) }),
            )
            .route(
                "/hls/{ver}/720p/{seg}",
                get(move |Path((ver, seg)): Path<(String, String)>| {
                    let v1_expired_c = Arc::clone(&v1_expired_c);
                    async move {
                        if ver == "v1" && v1_expired_c.load(Ordering::SeqCst) {
                            return (StatusCode::FORBIDDEN, Vec::new());
                        }
                        let idx = seg
                            .strip_prefix("seg_")
                            .and_then(|s| s.strip_suffix(".png"))
                            .and_then(|s| s.parse::<u8>().ok())
                            .unwrap_or(0);
                        let tag = if ver == "v2" { 0x20 + idx } else { 0x10 + idx };
                        (StatusCode::OK, fake_png_ts(tag))
                    }
                }),
            );

        let up_base = spawn_server(upstream).await;
        let client = crate::util::http::build_client().unwrap();
        let mut state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        // Keep success cooldown long so recovery proves error cooldown was used.
        state.refresh_cooldown = Duration::from_secs(30);
        state.refresh_error_cooldown = Duration::from_millis(20);
        let token = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        state.sessions.write().await.insert(make_session(
            token,
            format!("{up_base}/e/vid-err"),
            720,
        ));

        let proxy_base = spawn_server(router(state.clone())).await;

        let pl = client
            .get(format!("{proxy_base}/s/{token}/HDKA-326.m3u8"))
            .send()
            .await
            .unwrap();
        assert_eq!(pl.status(), StatusCode::OK);
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);

        // First refresh fails with 500 -> returns 403 and starts short error cooldown.
        v1_expired.store(true, Ordering::SeqCst);
        let r0 = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r0.status(), StatusCode::FORBIDDEN);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);

        // Immediate retry within error cooldown does not re-hit `/api/play/`.
        let r1 = client
            .get(format!("{proxy_base}/s/{token}/video1.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::FORBIDDEN);
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);

        // After error cooldown expires, retry refreshes to v2 and succeeds.
        tokio::time::sleep(Duration::from_millis(40)).await;
        let recovered = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(recovered.status(), StatusCode::OK);
        assert_eq!(
            recovered.bytes().await.unwrap().as_ref(),
            &fake_png_ts(0x20)[64..]
        );
        assert_eq!(api_hits.load(Ordering::SeqCst), 3);

        let store = state.sessions.read().await;
        assert_eq!(store.get(token).unwrap().segment_gen, 2);
    }

    #[tokio::test]
    async fn sextb_distinguishes_409_unloaded_and_404_out_of_range() {
        let client = crate::util::http::build_client().unwrap();
        let state = AppState::new(client.clone(), 1080, 0, "127.0.0.1".into());
        let token = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let mut s = make_session(token, "https://cdn.turboviplay.com/m.m3u8".into(), 720);
        s.flavor = Flavor::Sextb;
        state.sessions.write().await.insert(s);

        let proxy_base = spawn_server(router(state.clone())).await;

        let unloaded = client
            .get(format!("{proxy_base}/s/{token}/video0.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(unloaded.status(), StatusCode::CONFLICT);

        {
            let mut store = state.sessions.write().await;
            let s = store.get_mut(token).unwrap();
            s.segments = vec!["http://127.0.0.1:1/seg0".to_string()];
        }

        let oob = client
            .get(format!("{proxy_base}/s/{token}/video99.ts"))
            .send()
            .await
            .unwrap();
        assert_eq!(oob.status(), StatusCode::NOT_FOUND);
    }
}
