//! Poster / fanart / gallery / trailer downloads.

use std::path::Path;

use color_eyre::eyre::{Result, WrapErr};
use tracing::warn;

use crate::api::MovieResult;

use super::http::NfoHttp;
use super::layout::Layout;
use super::write::trailer_url;

pub struct ArtPlan {
    pub poster: Option<String>,
    pub fanart: Option<String>,
    pub thumb: Option<String>,
    pub extrafanart: Vec<String>,
    pub trailer: Option<String>,
}

pub fn plan_art(result: &MovieResult, max_gallery: usize) -> ArtPlan {
    let extra = result.extra.clone().unwrap_or_default();
    let poster = nonempty(result.jacket_full_url.as_deref()).map(str::to_string);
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
        poster,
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
        if let Some(url) = &art.poster
            && save(http, url, &layout.poster, force).await
        {
            wrote.push("poster".into());
        }
        if let Some(url) = &art.fanart
            && save(http, url, &layout.fanart, force).await
        {
            wrote.push("fanart".into());
        }
        if let Some(url) = &art.thumb
            && save(http, url, &layout.thumb, force).await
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
                if save(http, url, &dest, force).await {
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
        && save(http, url, &layout.trailer, force).await
    {
        wrote.push("trailer".into());
    }
    wrote
}

async fn save(http: &NfoHttp, url: &str, dest: &Path, force: bool) -> bool {
    if dest.exists() && !force {
        return false;
    }
    match http.get_bytes(url).await {
        Ok(bytes) => match write_atomic(dest, &bytes).await {
            Ok(()) => true,
            Err(e) => {
                warn!("could not write {}: {e}", dest.display());
                false
            }
        },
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
            jacket_full_url: Some("https://x/cover.jpg".into()),
            ..Default::default()
        };
        let p = plan_art(&r, 8);
        assert_eq!(p.trailer.as_deref(), Some("https://x/trailer.mp4"));
        assert_eq!(p.fanart.as_deref(), Some("https://x/g1.jpg"));
        assert_eq!(p.extrafanart.len(), 1);
        assert!(plan_art(&MovieResult::default(), 8).trailer.is_none());
    }
}
