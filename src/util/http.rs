use color_eyre::eyre::{Result, WrapErr, eyre};
use reqwest::Client;
use std::time::Duration;

pub const REFERER: &str = "https://missav.ws/";
pub const ORIGIN: &str = "https://missav.ws";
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

    // Sent only when the host wants one. A foreign Referer/Origin is answered with
    // `429` by the segment CDNs, and the embed pages that front the streams
    // declare `no-referrer` anyway, so omitting both is the faithful request.
    match referer {
        Some(referer) => {
            let builder = builder.header(reqwest::header::REFERER, referer);
            if referer == REFERER {
                builder.header(reqwest::header::ORIGIN, ORIGIN)
            } else {
                builder
            }
        }
        None => builder,
    }
}

fn image_request(
    builder: reqwest::RequestBuilder,
    referer: Option<&str>,
) -> reqwest::RequestBuilder {
    let builder = builder
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header(
            reqwest::header::ACCEPT,
            "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
        )
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9");

    match referer {
        Some(referer) => builder.header(reqwest::header::REFERER, referer),
        None => builder,
    }
}

/// Parse an integer-seconds `Retry-After` response header.
pub fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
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
    let (status, _, body) = fetch_bytes_with_retry_after(client, url, referer).await?;
    Ok((status, body))
}

/// Fetch a segment body along with any integer-seconds `Retry-After` header.
pub async fn fetch_bytes_with_retry_after(
    client: &Client,
    url: &str,
    referer: Option<&str>,
) -> Result<(reqwest::StatusCode, Option<u64>, bytes::Bytes)> {
    let response = media_request(client.get(url), referer)
        .send()
        .await
        .wrap_err_with(|| format!("could not fetch stream segment from {url}"))?;

    let status = response.status();
    let retry_after = parse_retry_after(response.headers());
    let body = response
        .bytes()
        .await
        .wrap_err_with(|| format!("could not read stream body from {url}"))?;
    Ok((status, retry_after, body))
}

/// Fetch a byte range (used for lightweight canary probes).
pub async fn fetch_range_bytes(
    client: &Client,
    url: &str,
    referer: Option<&str>,
    range: &str,
) -> Result<(reqwest::StatusCode, bytes::Bytes)> {
    let response = media_request(client.get(url), referer)
        .header(reqwest::header::RANGE, range)
        .send()
        .await
        .wrap_err_with(|| format!("could not fetch stream range from {url}"))?;

    let status = response.status();
    let body = response
        .bytes()
        .await
        .wrap_err_with(|| format!("could not read stream range body from {url}"))?;
    Ok((status, body))
}

/// Fetch an image body with browser image `Accept` headers, returning
/// `(status, content_type, body)`.
pub async fn fetch_image_bytes(
    client: &Client,
    url: &str,
    referer: Option<&str>,
) -> Result<(reqwest::StatusCode, Option<String>, bytes::Bytes)> {
    let response = image_request(client.get(url), referer)
        .send()
        .await
        .wrap_err_with(|| format!("could not fetch image from {url}"))?;

    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = response
        .bytes()
        .await
        .wrap_err_with(|| format!("could not read image body from {url}"))?;
    Ok((status, content_type, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_request_sets_origin_only_for_missav_referer() {
        let client = Client::new();

        let with_missav = media_request(client.get("https://surrit.com/x/seg.jpeg"), Some(REFERER))
            .build()
            .unwrap();
        assert_eq!(
            with_missav.headers().get(reqwest::header::REFERER).and_then(|v| v.to_str().ok()),
            Some(REFERER)
        );
        assert_eq!(
            with_missav.headers().get(reqwest::header::ORIGIN).and_then(|v| v.to_str().ok()),
            Some(ORIGIN)
        );

        let without_ref = media_request(client.get("https://lh3.googleusercontent.com/d/x=d"), None)
            .build()
            .unwrap();
        assert!(without_ref.headers().get(reqwest::header::REFERER).is_none());
        assert!(without_ref.headers().get(reqwest::header::ORIGIN).is_none());

        let other_ref = media_request(client.get("https://example.com/seg.ts"), Some("https://other.example/"))
            .build()
            .unwrap();
        assert_eq!(
            other_ref.headers().get(reqwest::header::REFERER).and_then(|v| v.to_str().ok()),
            Some("https://other.example/")
        );
        assert!(other_ref.headers().get(reqwest::header::ORIGIN).is_none());
    }

    #[test]
    fn parses_retry_after_integer_seconds() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(parse_retry_after(&headers), None);
        headers.insert(reqwest::header::RETRY_AFTER, "7".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(7));
        headers.insert(reqwest::header::RETRY_AFTER, " 12 ".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(12));
        headers.insert(
            reqwest::header::RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(parse_retry_after(&headers), None);
    }
}
