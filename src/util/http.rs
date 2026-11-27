use color_eyre::eyre::{Result, WrapErr, eyre};
use reqwest::Client;
use std::time::Duration;

pub const REFERER: &str = "https://missav.ws/";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

pub fn build_client() -> Result<Client> {
    build_client_with_proxy(None, Duration::from_secs(15))
}

/// Build an HTTP/2-capable browser-shaped client with an optional explicit
/// proxy URL (`http://`, `https://`, `socks5://`, `socks5h://`).
pub fn build_client_with_proxy(proxy: Option<&str>, timeout: Duration) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .user_agent(USER_AGENT)
        .gzip(true);

    if let Some(proxy_url) = proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = reqwest::Proxy::all(proxy_url)
            .wrap_err_with(|| format!("invalid proxy URL `{proxy_url}`"))?;
        builder = builder.proxy(parsed);
    }

    builder
        .build()
        .wrap_err("could not build the HTTP client used for stream requests")
}

/// Headers a player sends. The upstream CDNs answer a bare client differently
/// from a browser, so the proxy tries to look like one.
fn media_request(
    builder: reqwest::RequestBuilder,
    referer: Option<&str>,
) -> reqwest::RequestBuilder {
    let builder = builder
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header(reqwest::header::ACCEPT, "*/*")
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header("sec-fetch-dest", "empty")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-site", "cross-site");

    // Sent only when the host wants one. A foreign Referer is answered with
    // `429` by the segment CDNs, and the embed pages that front the streams
    // declare `no-referrer` anyway, so omitting it is the faithful request.
    match referer {
        Some(referer) => builder.header(reqwest::header::REFERER, referer),
        None => builder,
    }
}

/// Fetch a playlist. `referer` is `None` for hosts that reject or do not want
/// one — see `media_request`.
pub async fn fetch_text(client: &Client, url: &str, referer: Option<&str>) -> Result<String> {
    let response = media_request(client.get(url), referer)
        .send()
        .await
        .wrap_err_with(|| format!("could not fetch stream playlist from {url}"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(eyre!(
            "upstream returned {status} for playlist {url} — the stream may have expired"
        ));
    }

    response
        .text()
        .await
        .wrap_err_with(|| format!("could not read playlist body from {url}"))
}

/// Fetch a segment body (see `fetch_text` for the referer rules).
pub async fn fetch_bytes(
    client: &Client,
    url: &str,
    referer: Option<&str>,
) -> Result<(reqwest::StatusCode, bytes::Bytes)> {
    let response = media_request(client.get(url), referer)
        .send()
        .await
        .wrap_err_with(|| format!("could not fetch stream segment from {url}"))?;

    let status = response.status();
    let body = response
        .bytes()
        .await
        .wrap_err_with(|| format!("could not read stream body from {url}"))?;
    Ok((status, body))
}
