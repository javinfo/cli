use crate::serve::extract;
use crate::serve::hls::{self, count_ts_segments, pick_variant, rewrite_segment_names};
use crate::serve::state::AppState;
use crate::util::http::{fetch_bytes, fetch_text};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use regex::Regex;
use std::sync::LazyLock;
use tracing::{error, info};

static SEG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^video\d+\.ts$").expect("segment name regex"));

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/{code}/index.m3u8", get(playlist))
        .route("/{code}/{file}", get(segment))
        .fallback(fallback)
        .with_state(state)
}

async fn playlist(State(state): State<AppState>, Path(code): Path<String>) -> Response {
    if !is_code(&code) {
        return (
            StatusCode::NOT_FOUND,
            "usage: /<missav-code>/index.m3u8",
        )
            .into_response();
    }

    info!("PLAYLIST {code} resolving");
    let page_url = format!("https://missav.ws/en/{code}");
    match resolve_playlist(&state, &code, &page_url).await {
        Ok((body, variant_url, segs)) => {
            info!("PLAYLIST {code} -> {variant_url} ({segs} segments)");
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(e) => {
            error!("ERR /{code}/index.m3u8 {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        }
    }
}

async fn resolve_playlist(
    state: &AppState,
    code: &str,
    page_url: &str,
) -> color_eyre::Result<(String, String, usize)> {
    let extracted = extract::extract_video(&state.client, page_url).await?;
    let master_txt = fetch_text(&state.client, &extracted.master).await?;
    let variant_url = pick_variant(&extracted.master, &master_txt, state.max_height);
    let variant_txt = fetch_text(&state.client, &variant_url).await?;
    let base = hls::dirname(&variant_url);
    state.bases.write().await.insert(code.to_string(), base);
    let body = rewrite_segment_names(&variant_txt);
    let segs = count_ts_segments(&body);
    Ok((body, variant_url, segs))
}

async fn segment(
    State(state): State<AppState>,
    Path((code, file)): Path<(String, String)>,
) -> Response {
    if !is_code(&code) || !SEG_RE.is_match(&file) {
        return (
            StatusCode::NOT_FOUND,
            "usage: /<missav-code>/index.m3u8",
        )
            .into_response();
    }

    let base = {
        let map = state.bases.read().await;
        map.get(&code).cloned()
    };

    let Some(base) = base else {
        info!("409 {code}/{file} (no playlist loaded)");
        return (
            StatusCode::CONFLICT,
            "load /<code>/index.m3u8 first",
        )
            .into_response();
    };

    let remote_name = file.replacen(".ts", ".jpeg", 1);
    let seg_url = format!("{base}{remote_name}");

    match fetch_bytes(&state.client, &seg_url).await {
        Ok((status, buf)) if status.is_success() => {
            info!(
                "SEG 200 {code}/{file} {:.0}KiB",
                buf.len() as f64 / 1024.0
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "video/mp2t")
                .body(Body::from(buf))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Ok((status, _)) => {
            info!("SEG {} {code}/{file}", status.as_u16());
            status.into_response()
        }
        Err(e) => {
            error!("ERR /{code}/{file} {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        }
    }
}

async fn fallback() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        "usage: /<missav-code>/index.m3u8",
    )
}

fn is_code(code: &str) -> bool {
    !code.is_empty()
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
