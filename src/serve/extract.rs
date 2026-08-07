use crate::serve::packer::{self, PackerError};
use crate::util::http;
use color_eyre::eyre::{Result, WrapErr, eyre};
use regex::Regex;
use reqwest::Client;
use scraper::{Html, Selector};
use std::collections::BTreeSet;
use std::sync::LazyLock;
use thiserror::Error;
use tokio::time::{Duration, sleep};

static M3U8_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?:[^"'\s\\]+\.m3u8[^"'\s\\]*"#).expect("m3u8 regex"));

static PACKED_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"eval\(function\(p,a,c,k,e").expect("packed detect"));

#[derive(Debug, Clone)]
#[allow(dead_code)] // fields kept for parity / future commands
pub struct ExtractResult {
    pub url: String,
    pub code: String,
    pub title: String,
    pub master: String,
    pub variants: Vec<String>,
}

#[derive(Debug, Error)]
pub enum ExtractError {
    #[error("fetch failed: {0}")]
    Fetch(String),
    #[error("packed eval() block not found")]
    NoPacked,
    #[error(transparent)]
    Packer(#[from] PackerError),
    #[error("no .m3u8 URLs decoded from packed block")]
    NoStreams,
}

/// Fetch a missav page and recover HLS stream URLs from the packed eval() block.
pub async fn extract_video(client: &Client, page_url: &str) -> Result<ExtractResult> {
    let html = fetch_html_with_retry(client, page_url).await?;
    let document = Html::parse_document(&html);

    let title = Selector::parse("title")
        .ok()
        .and_then(|sel| document.select(&sel).next())
        .map(|el| el.text().collect::<String>().trim().to_string())
        .unwrap_or_default();

    let script_sel = Selector::parse("script").map_err(|e| eyre!("selector: {e}"))?;
    let mut packed: Option<String> = None;
    for el in document.select(&script_sel) {
        let text: String = el.text().collect();
        if PACKED_RE.is_match(&text) {
            packed = Some(text);
            break;
        }
    }
    let packed = packed.ok_or(ExtractError::NoPacked)?;

    let decoded = packer::unpack(&packed).map_err(ExtractError::from)?;
    let m3u8s = extract_m3u8(&decoded);
    if m3u8s.is_empty() {
        return Err(ExtractError::NoStreams.into());
    }

    let master = m3u8s
        .iter()
        .find(|u| u.contains("playlist.m3u8"))
        .cloned()
        .unwrap_or_else(|| m3u8s[0].clone());
    let variants: Vec<String> = m3u8s.into_iter().filter(|u| u != &master).collect();

    Ok(ExtractResult {
        url: page_url.to_string(),
        code: derive_code(page_url),
        title,
        master,
        variants,
    })
}

async fn fetch_html_with_retry(client: &Client, page_url: &str) -> Result<String> {
    let mut last_status = String::new();
    for attempt in 0..6 {
        let response = client
            .get(page_url)
            .header(reqwest::header::USER_AGENT, http::USER_AGENT)
            .header(reqwest::header::REFERER, http::REFERER)
            .send()
            .await
            .wrap_err_with(|| format!("request failed for {page_url}"))?;

        let status = response.status();
        if status.is_success() {
            return response
                .text()
                .await
                .wrap_err_with(|| format!("failed to read body for {page_url}"));
        }

        last_status = status.to_string();
        let retryable = status.as_u16() == 403
            || status.as_u16() == 429
            || status.is_server_error();
        if !retryable || attempt >= 5 {
            break;
        }
        sleep(Duration::from_millis(1500 * (attempt as u64 + 1))).await;
    }
    Err(ExtractError::Fetch(last_status).into())
}

fn extract_m3u8(decoded: &str) -> Vec<String> {
    let set: BTreeSet<String> = M3U8_RE
        .find_iter(decoded)
        .map(|m| m.as_str().to_string())
        .collect();
    let mut list: Vec<String> = set.into_iter().collect();
    list.sort_by(|a, b| {
        let a_master = a.contains("playlist.m3u8");
        let b_master = b.contains("playlist.m3u8");
        b_master.cmp(&a_master).then_with(|| a.cmp(b))
    });
    list
}

fn derive_code(page_url: &str) -> String {
    let slug = page_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let lower = slug.to_ascii_lowercase();
    let base = [
        "-uncensored-leak",
        "-uncensored",
        "-leak",
        "-chinese-subtitle",
        "-english-subtitle",
    ]
    .into_iter()
    .find_map(|suf| lower.strip_suffix(suf))
    .unwrap_or(slug);
    // Keep original casing for the retained prefix, then uppercase.
    let kept = &slug[..base.len().min(slug.len())];
    kept.to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_code_strips_suffixes() {
        assert_eq!(
            derive_code("https://missav.ws/en/ssis-001-uncensored-leak"),
            "SSIS-001"
        );
        assert_eq!(derive_code("https://missav.ws/en/ebod-391"), "EBOD-391");
    }
}
