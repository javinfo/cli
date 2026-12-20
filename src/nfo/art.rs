//! Poster / fanart / gallery / trailer downloads.

use std::path::Path;

use color_eyre::eyre::{Result, WrapErr};
use tracing::warn;

use crate::api::MovieResult;
use crate::download::http::{cover_candidates, is_valid_cover_response};

use super::http::NfoHttp;
use super::layout::Layout;
use super::write::trailer_url;

pub struct ArtPlan {
    pub poster_candidates: Vec<String>,
    pub fanart: Option<String>,
    pub thumb: Option<String>,
    pub extrafanart: Vec<String>,
    pub trailer: Option<String>,
}

pub fn plan_art(result: &MovieResult, max_gallery: usize) -> ArtPlan {
    let extra = result.extra.clone().unwrap_or_default();
    let poster_candidates = cover_candidates(
        result.jacket_full_url.as_deref(),
        result.jacket_thumb_url.as_deref(),
    );
    let mut gallery: Vec<String> = extra
        .gallery_full
        .iter()
        .chain(extra.sample_images.iter())
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .collect();
    gallery.dedup();

    let fanart = gallery.first().cloned();
    let extrafanart: Vec<String> = gallery.into_iter().skip(1).take(max_gallery).collect();
    let thumb = nonempty(result.jacket_thumb_url.as_deref())
        .map(str::to_string)
        .or_else(|| extra.gallery_thumb.first().cloned());

    ArtPlan {
        poster_candidates,
        fanart,
        thumb,
        extrafanart,
        trailer: trailer_url(result).map(str::to_string),
    }
}

pub async fn fetch_all(
    http: &NfoHttp,
    layout: &Layout,
    art: &ArtPlan,
    force: bool,
    no_images: bool,
    no_trailer: bool,
) -> Vec<String> {
    let mut wrote = Vec::new();
    if !no_images {
        if !art.poster_candidates.is_empty()
            && save_poster_candidates(http, &art.poster_candidates, &layout.poster, force).await
        {
            wrote.push("poster".into());
        }
        if let Some(url) = &art.fanart
            && save_image(http, url, &layout.fanart, force).await
        {
            wrote.push("fanart".into());
        }
        if let Some(url) = &art.thumb
            && save_image(http, url, &layout.thumb, force).await
        {
            wrote.push("thumb".into());
        }
        if !art.extrafanart.is_empty()
            && let Err(e) = tokio::fs::create_dir_all(&layout.extrafanart_dir).await
        {
            warn!("could not create extrafanart dir: {e}");
        } else {
            let mut n = 0usize;
            for (i, url) in art.extrafanart.iter().enumerate() {
                let dest = layout.extrafanart(i + 1);
                if save_image(http, url, &dest, force).await {
                    n += 1;
                }
            }
            if n > 0 {
                wrote.push(format!("extrafanart×{n}"));
            }
        }
    }
    if !no_trailer
        && let Some(url) = &art.trailer
        && save(http, url, &layout.trailer, force, false).await
    {
        wrote.push("trailer".into());
    }
    wrote
}

async fn save_poster_candidates(http: &NfoHttp, urls: &[String], dest: &Path, force: bool) -> bool {
    if dest.exists() && !force {
        return false;
    }
    for url in urls {
        if save_image(http, url, dest, force).await {
            return true;
        }
    }
    false
}

async fn save_image(http: &NfoHttp, url: &str, dest: &Path, force: bool) -> bool {
    save(http, url, dest, force, true).await
}

fn is_valid_image_bytes(bytes: &[u8]) -> bool {
    is_valid_cover_response(None, bytes)
}

async fn save(http: &NfoHttp, url: &str, dest: &Path, force: bool, validate_image: bool) -> bool {
    if dest.exists() && !force {
        return false;
    }
    match http.get_bytes(url).await {
        Ok(bytes) => {
            if validate_image && !is_valid_image_bytes(&bytes) {
                warn!("rejected invalid image response for {url}");
                return false;
            }
            match write_atomic(dest, &bytes).await {
                Ok(()) => true,
                Err(e) => {
                    warn!("could not write {}: {e}", dest.display());
                    false
                }
            }
        }
        Err(e) => {
            warn!("could not download {}: {e}", dest.display());
            false
        }
    }
}

pub async fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .wrap_err_with(|| format!("could not create {}", parent.display()))?;
    }
    let tmp = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("tmp")
    ));
    tokio::fs::write(&tmp, bytes)
        .await
        .wrap_err_with(|| format!("could not write {}", tmp.display()))?;
    tokio::fs::rename(&tmp, dest)
        .await
        .wrap_err_with(|| format!("could not rename {} → {}", tmp.display(), dest.display()))?;
    Ok(())
}

fn nonempty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{MovieExtra, MovieResult};

    #[test]
    fn trailer_prefers_trailer_url() {
        let r = MovieResult {
            extra: Some(MovieExtra {
                trailer_url: Some("https://x/trailer.mp4".into()),
                sample_url: Some("https://x/sample.mp4".into()),
                gallery_full: vec!["https://x/g1.jpg".into(), "https://x/g2.jpg".into()],
                ..Default::default()
            }),
            jacket_full_url: Some("https://x/cover-n.jpg".into()),
            jacket_thumb_url: Some("https://x/thumb.jpg".into()),
            ..Default::default()
        };
        let p = plan_art(&r, 8);
        assert_eq!(
            p.poster_candidates,
            vec![
                "https://x/cover-n.jpg",
                "https://x/cover-t.jpg",
                "https://x/thumb.jpg",
            ]
        );
        assert_eq!(p.trailer.as_deref(), Some("https://x/trailer.mp4"));
        assert_eq!(p.fanart.as_deref(), Some("https://x/g1.jpg"));
        assert_eq!(p.extrafanart.len(), 1);
        assert!(plan_art(&MovieResult::default(), 8).trailer.is_none());
    }

    #[test]
    fn validates_image_bytes() {
        assert!(!is_valid_image_bytes(&[0xffu8; 100]));
        let mut html = b"  <!DOCTYPE html><html><body>err</body></html>".to_vec();
        html.resize(1024, b' ');
        assert!(!is_valid_image_bytes(&html));
        let mut tag_html = b"<html>nope</html>".to_vec();
        tag_html.resize(1024, b' ');
        assert!(!is_valid_image_bytes(&tag_html));
        let mut xml = b"<?xml version=\"1.0\"?><Error/>".to_vec();
        xml.resize(1024, b' ');
        assert!(!is_valid_image_bytes(&xml));
        let mut json_obj = b"{\"error\":\"nope\"}".to_vec();
        json_obj.resize(1024, b' ');
        assert!(!is_valid_image_bytes(&json_obj));
        let mut json_arr = b"[\"nope\"]".to_vec();
        json_arr.resize(1024, b' ');
        assert!(!is_valid_image_bytes(&json_arr));
        assert!(is_valid_image_bytes(&[0xffu8; 512]));
    }

    #[tokio::test]
    async fn poster_falls_back_from_cover_n_to_cover_t_and_thumb() {
        use std::time::{SystemTime, UNIX_EPOCH};

        use axum::http::StatusCode;
        use axum::routing::get;
        use axum::Router;
        use tokio::net::TcpListener;

        use crate::api::JavinfoClient;

        let valid_img = vec![0xfeu8; 600];
        let valid_clone = valid_img.clone();
        let valid_thumb = valid_img.clone();
        let app = Router::new()
            .route(
                "/ok/cover-n.jpg",
                get(|| async { (StatusCode::NOT_FOUND, "missing") }),
            )
            .route(
                "/ok/cover-t.jpg",
                get(move || {
                    let body = valid_clone.clone();
                    async move { (StatusCode::OK, body) }
                }),
            )
            .route(
                "/html/cover-n.jpg",
                get(|| async {
                    let mut body = b"<html>challenge</html>".to_vec();
                    body.resize(1024, b' ');
                    (StatusCode::OK, body)
                }),
            )
            .route(
                "/html/cover-t.jpg",
                get(move || {
                    let body = valid_img.clone();
                    async move { (StatusCode::OK, body) }
                }),
            )
            .route(
                "/thumb/cover-n.jpg",
                get(|| async { (StatusCode::NOT_FOUND, "missing") }),
            )
            .route(
                "/thumb/cover-t.jpg",
                get(|| async {
                    let mut body = b"{\"error\":\"gone\"}".to_vec();
                    body.resize(1024, b' ');
                    (StatusCode::OK, body)
                }),
            )
            .route(
                "/thumb/jacket.jpg",
                get(move || {
                    let body = valid_thumb.clone();
                    async move { (StatusCode::OK, body) }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{addr}");
        let http = NfoHttp::new(JavinfoClient::new(&base, "test").unwrap()).unwrap();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("javinfo-art-{nanos}"));
        let p1 = dir.join("poster1.jpg");
        let p2 = dir.join("poster2.jpg");
        let p3 = dir.join("poster3.jpg");

        let c1 = cover_candidates(Some(&format!("{base}/ok/cover-n.jpg")), None);
        assert!(save_poster_candidates(&http, &c1, &p1, true).await);
        assert_eq!(tokio::fs::read(&p1).await.unwrap().len(), 600);
        let c2 = cover_candidates(Some(&format!("{base}/html/cover-n.jpg")), None);
        assert!(save_poster_candidates(&http, &c2, &p2, true).await);
        assert_eq!(tokio::fs::read(&p2).await.unwrap().len(), 600);
        let c3 = cover_candidates(
            Some(&format!("{base}/thumb/cover-n.jpg")),
            Some(&format!("{base}/thumb/jacket.jpg")),
        );
        assert!(save_poster_candidates(&http, &c3, &p3, true).await);
        assert_eq!(tokio::fs::read(&p3).await.unwrap().len(), 600);

        tokio::fs::remove_dir_all(&dir).await.ok();
    }
}
