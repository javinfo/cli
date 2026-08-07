use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use regex::Regex;
use std::sync::LazyLock;
use tracing::{error, info};

use crate::serve::hls::{self, count_ts_segments, pick_variant, rewrite_segment_names};
use crate::serve::state::AppState;
use crate::util::http::{fetch_bytes, fetch_text};

static SEG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^video\d+\.ts$").expect("segment name regex"));

static TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{32}$").expect("token regex"));

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/s/{token}/index.m3u8", get(playlist))
        .route("/s/{token}/meta.json", get(meta))
        .route("/s/{token}/{file}", get(segment))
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

async fn playlist(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    if !is_token(&token) {
        return not_found();
    }

    info!(token = %short(&token), "PLAYLIST resolving");
    match resolve_playlist(&state, &token).await {
        Ok((body, variant_url, segs)) => {
            info!(
                token = %short(&token),
                %variant_url,
                segs,
                "PLAYLIST ready"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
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
) -> Result<(String, String, usize), PlaylistError> {
    let (master, max_height) = {
        let store = state.sessions.read().await;
        let Some(s) = store.get(token) else {
            return Err(PlaylistError::NotFound);
        };
        (s.master.clone(), s.max_height)
    };

    let master_txt = fetch_text(&state.client, &master)
        .await
        .map_err(PlaylistError::Other)?;
    let variant_url = pick_variant(&master, &master_txt, max_height);
    let variant_txt = fetch_text(&state.client, &variant_url)
        .await
        .map_err(PlaylistError::Other)?;
    let base = hls::dirname(&variant_url);

    {
        let mut store = state.sessions.write().await;
        let Some(s) = store.get_mut(token) else {
            return Err(PlaylistError::NotFound);
        };
        s.base = Some(base);
    }

    let body = rewrite_segment_names(&variant_txt);
    let segs = count_ts_segments(&body);
    Ok((body, variant_url, segs))
}

async fn segment(
    State(state): State<AppState>,
    Path((token, file)): Path<(String, String)>,
) -> Response {
    if !is_token(&token) || !SEG_RE.is_match(&file) {
        return not_found();
    }

    let base = {
        let store = state.sessions.read().await;
        store.get(&token).and_then(|s| s.base.clone())
    };

    let Some(base) = base else {
        info!(token = %short(&token), file = %file, "409 no playlist loaded");
        return (
            StatusCode::CONFLICT,
            "load /s/<token>/index.m3u8 first",
        )
            .into_response();
    };

    let remote_name = file.replacen(".ts", ".jpeg", 1);
    let seg_url = format!("{base}{remote_name}");

    match fetch_bytes(&state.client, &seg_url).await {
        Ok((status, buf)) if status.is_success() => {
            info!(
                token = %short(&token),
                file = %file,
                kib = format!("{:.0}", buf.len() as f64 / 1024.0),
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
        "usage: /s/<token>/index.m3u8  (create a session with `javinfo open <code>`)\n",
    )
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        "usage: /s/<token>/index.m3u8  (create a session with `javinfo open <code>`)\n",
    )
        .into_response()
}

fn is_token(token: &str) -> bool {
    TOKEN_RE.is_match(token)
}

fn short(token: &str) -> &str {
    &token[..8.min(token.len())]
}
