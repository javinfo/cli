use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use regex::Regex;
use std::sync::LazyLock;
use tracing::{error, info};

use crate::serve::flavor::Flavor;
use crate::serve::hls::{
    self, count_ts_segments, rewrite_absolute_segments, rewrite_segment_names,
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

async fn resolve_playlist(
    state: &AppState,
    token: &str,
) -> Result<(String, String, usize, String), PlaylistError> {
    let (master, max_height, filename, flavor) = {
        let store = state.sessions.read().await;
        let Some(s) = store.get(token) else {
            return Err(PlaylistError::NotFound);
        };
        (
            s.master.clone(),
            s.max_height,
            crate::serve::session::playlist_filename(&s.code),
            s.flavor,
        )
    };

    let referer = Flavor::referer_for(&master);
    let mut master_txt = fetch_text(&state.client, &master, referer)
        .await
        .map_err(PlaylistError::Other)?;

    // sextb hands out embed-page links as often as CDN links; the playlist is
    // inside the HTML, and the flavor has to be re-read from the resolved URL
    // because the embed host says nothing about the segments behind it.
    let mut master = master;
    let mut flavor = flavor;
    if !hls::is_playlist(&master_txt) {
        let found = hls::embedded_playlist(&master_txt)
            .ok_or_else(|| {
                PlaylistError::Other(color_eyre::eyre::eyre!(
                    "{master} is not a playlist and carries no stream link — the stream may have expired"
                ))
            })?
            .to_string();
        flavor = Flavor::detect(&found);
        master_txt = fetch_text(&state.client, &found, Flavor::referer_for(&found))
            .await
            .map_err(PlaylistError::Other)?;
        master = found;
    }

    // Walk the ranked variants: masters advertise heights whose CDN link is
    // already dead, and the next one down usually plays.
    let ranked = hls::rank_variants(&master, &master_txt, max_height);
    let mut attempt = None;
    for url in &ranked {
        match fetch_text(&state.client, url, Flavor::referer_for(url)).await {
            Ok(txt) => {
                attempt = Some((url.clone(), txt));
                break;
            }
            Err(e) => info!(variant = %url, "variant unavailable, trying the next: {e}"),
        }
    }
    let Some((variant_url, variant_txt)) = attempt else {
        return Err(PlaylistError::Other(color_eyre::eyre::eyre!(
            "no variant of {master} could be fetched ({} tried) — the stream may have expired",
            ranked.len()
        )));
    };

    // missav: segments are names under one directory, bytes already clean TS.
    // sextb: segments are absolute signed URLs on a foreign host, so the table
    // of resolved URLs rides in the session instead of a base directory.
    let (body, base, segments) = match flavor {
        Flavor::Missav => (
            rewrite_segment_names(&variant_txt),
            Some(hls::dirname(&variant_url)),
            Vec::new(),
        ),
        Flavor::Sextb => {
            let (body, urls) = rewrite_absolute_segments(&variant_txt);
            (body, None, urls)
        }
    };

    {
        let mut store = state.sessions.write().await;
        let Some(s) = store.get_mut(token) else {
            return Err(PlaylistError::NotFound);
        };
        s.base = base;
        s.segments = segments;
        // `segment()` reads the flavor back out, so an embed-resolved one has to
        // land here or the bodies get handled as missav's.
        s.flavor = flavor;
    }

    let segs = count_ts_segments(&body);
    Ok((body, variant_url, segs, filename))
}

async fn segment(state: AppState, token: String, file: String) -> Response {
    let located = {
        let store = state.sessions.read().await;
        store.get(&token).map(|s| match s.flavor {
            // Disguise is name-only: swap the extension back and append to base.
            Flavor::Missav => (
                s.base
                    .as_ref()
                    .map(|base| format!("{base}{}", file.replacen(".ts", ".jpeg", 1))),
                s.flavor,
            ),
            // Disguise is a signed absolute URL: look it up by the name's index.
            Flavor::Sextb => (
                hls::segment_index(&file).and_then(|i| s.segments.get(i).cloned()),
                s.flavor,
            ),
        })
    };

    let Some((Some(seg_url), flavor)) = located else {
        info!(token = %short(&token), file = %file, "409 no playlist loaded");
        return (
            StatusCode::CONFLICT,
            "load the playlist URL first",
        )
            .into_response();
    };

    // The referer is decided per fetched URL, not per flavor: the segment host is
    // usually a third one, and a foreign Referer there is answered with `429`.
    match fetch_bytes(&state.client, &seg_url, Flavor::referer_for(&seg_url)).await {
        Ok((status, buf)) if status.is_success() => {
            // sextb wraps each segment in a real PNG; ffmpeg-based players
            // reject the whole stream unless the header comes off first.
            let skipped = match flavor {
                Flavor::Missav => 0,
                Flavor::Sextb => hls::fake_header_len(&buf),
            };
            let buf = buf.slice(skipped..);
            info!(
                token = %short(&token),
                file = %file,
                kib = format!("{:.0}", buf.len() as f64 / 1024.0),
                skipped,
                "SEG 200"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "video/mp2t")
                .body(Body::from(buf))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Ok((status, _)) => {
            info!(token = %short(&token), file = %file, status = status.as_u16(), "SEG");
            status.into_response()
        }
        Err(e) => {
            error!(token = %short(&token), file = %file, "ERR segment {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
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
