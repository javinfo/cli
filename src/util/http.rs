use color_eyre::eyre::{Result, WrapErr, eyre};
use reqwest::{Client, StatusCode, Url};
use std::time::Duration;

const MAX_REDIRECTS: usize = 10;

pub const REFERER: &str = "https://missav.ws/";
pub const ORIGIN: &str = "https://missav.ws";
pub const F4STREAM_REFERER: &str = "https://f4splay.vip/";
pub const F4STREAM_ORIGIN: &str = "https://f4splay.vip";
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RequestHeaders<'a> {
    pub referer: Option<&'a str>,
    pub origin: Option<&'a str>,
}

impl<'a> RequestHeaders<'a> {
    pub const fn none() -> Self {
        Self {
            referer: None,
            origin: None,
        }
    }

    pub const fn with_origin(referer: &'a str, origin: &'a str) -> Self {
        Self {
            referer: Some(referer),
            origin: Some(origin),
        }
    }

    #[cfg(test)]
    pub const fn referer_only(referer: &'a str) -> Self {
        Self {
            referer: Some(referer),
            origin: None,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.referer.is_none() && self.origin.is_none()
    }
}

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
        .gzip(true)
        .referer(false)
        .redirect(reqwest::redirect::Policy::none());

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
    headers: RequestHeaders<'_>,
) -> reqwest::RequestBuilder {
    let mut builder = builder
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header(reqwest::header::ACCEPT, "*/*")
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header("sec-fetch-dest", "empty")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-site", "cross-site");

    // Sent only when the host wants them. A foreign Referer/Origin is answered with
    // `429` by some segment CDNs, and legacy embed pages declare `no-referrer`.
    if let Some(referer) = headers.referer {
        builder = builder.header(reqwest::header::REFERER, referer);
    }
    if let Some(origin) = headers.origin {
        builder = builder.header(reqwest::header::ORIGIN, origin);
    }
    builder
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

fn is_redirect_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

fn next_redirect_url(current_url: &str, response: &reqwest::Response) -> Option<String> {
    if !is_redirect_status(response.status()) {
        return None;
    }
    let loc = response
        .headers()
        .get(reqwest::header::LOCATION)?
        .to_str()
        .ok()?
        .trim();
    if loc.is_empty() {
        return None;
    }
    let resolved = Url::parse(current_url).ok()?.join(loc).ok()?;
    if !matches!(resolved.scheme(), "http" | "https") {
        return None;
    }
    Some(resolved.into())
}

async fn send_with_redirects(
    client: &Client,
    url: &str,
    mut build: impl FnMut(&Client, &str) -> reqwest::RequestBuilder,
) -> reqwest::Result<reqwest::Response> {
    let mut current = url.to_string();
    let mut redirects = 0usize;
    loop {
        let response = build(client, &current).send().await?;
        if redirects >= MAX_REDIRECTS {
            return Ok(response);
        }
        let Some(next_url) = next_redirect_url(&current, &response) else {
            return Ok(response);
        };
        redirects += 1;
        current = next_url;
    }
}

/// Fetch a text resource and return `(status, final_url, body)` without
/// failing on non-2xx responses. Headers are recomputed on every redirect hop.
pub async fn fetch_text_with_final_url<'h>(
    client: &Client,
    url: &str,
    headers_for: impl Fn(&str) -> RequestHeaders<'h>,
) -> reqwest::Result<(StatusCode, String, String)> {
    let response = send_with_redirects(client, url, |c, hop| {
        media_request(c.get(hop), headers_for(hop))
    })
    .await?;
    let status = response.status();
    let final_url = response.url().to_string();
    let body = response.text().await?;
    Ok((status, final_url, body))
}

/// Fetch a playlist. `headers_for` is evaluated per hop and returns empty for
/// hosts that reject or do not want `Referer`/`Origin` — see `media_request`.
pub async fn fetch_text<'h>(
    client: &Client,
    url: &str,
    headers_for: impl Fn(&str) -> RequestHeaders<'h>,
) -> Result<String> {
    let (status, _, body) = fetch_text_with_final_url(client, url, headers_for)
        .await
        .wrap_err_with(|| format!("could not fetch stream playlist from {url}"))?;

    if !status.is_success() {
        return Err(eyre!(
            "upstream returned {status} for playlist {url} — the stream may have expired"
        ));
    }

    Ok(body)
}

/// Fetch a segment body (see `fetch_text` for the header rules).
pub async fn fetch_bytes<'h>(
    client: &Client,
    url: &str,
    headers_for: impl Fn(&str) -> RequestHeaders<'h>,
) -> Result<(StatusCode, bytes::Bytes)> {
    let (status, _, body) = fetch_bytes_with_retry_after(client, url, headers_for).await?;
    Ok((status, body))
}

/// Fetch a segment body along with any integer-seconds `Retry-After` header.
/// Headers are recomputed on every redirect hop.
pub async fn fetch_bytes_with_retry_after<'h>(
    client: &Client,
    url: &str,
    headers_for: impl Fn(&str) -> RequestHeaders<'h>,
) -> Result<(StatusCode, Option<u64>, bytes::Bytes)> {
    let response = send_with_redirects(client, url, |c, hop| {
        media_request(c.get(hop), headers_for(hop))
    })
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

/// Fetch a byte range (used for lightweight canary probes). Headers are
/// recomputed on every redirect hop.
pub async fn fetch_range_bytes<'h>(
    client: &Client,
    url: &str,
    headers_for: impl Fn(&str) -> RequestHeaders<'h>,
    range: &str,
) -> Result<(StatusCode, bytes::Bytes)> {
    let response = send_with_redirects(client, url, |c, hop| {
        media_request(c.get(hop), headers_for(hop)).header(reqwest::header::RANGE, range)
    })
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
/// `(status, content_type, body)`. `Referer` is recomputed on every redirect hop.
pub async fn fetch_image_bytes<'h>(
    client: &Client,
    url: &str,
    referer_for: impl Fn(&str) -> Option<&'h str>,
) -> Result<(reqwest::StatusCode, Option<String>, bytes::Bytes)> {
    let response = send_with_redirects(client, url, |c, hop| {
        image_request(c.get(hop), referer_for(hop))
    })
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
    fn media_request_applies_headers_explicitly() {
        let client = Client::new();

        let with_missav = media_request(
            client.get("https://surrit.com/x/seg.jpeg"),
            RequestHeaders::with_origin(REFERER, ORIGIN),
        )
        .build()
        .unwrap();
        assert_eq!(
            with_missav
                .headers()
                .get(reqwest::header::REFERER)
                .and_then(|v| v.to_str().ok()),
            Some(REFERER)
        );
        assert_eq!(
            with_missav
                .headers()
                .get(reqwest::header::ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(ORIGIN)
        );

        let with_f4stream = media_request(
            client.get("https://edge.f4s.top/hls/seg_00000.png"),
            RequestHeaders::with_origin(F4STREAM_REFERER, F4STREAM_ORIGIN),
        )
        .build()
        .unwrap();
        assert_eq!(
            with_f4stream
                .headers()
                .get(reqwest::header::REFERER)
                .and_then(|v| v.to_str().ok()),
            Some(F4STREAM_REFERER)
        );
        assert_eq!(
            with_f4stream
                .headers()
                .get(reqwest::header::ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(F4STREAM_ORIGIN)
        );

        let ref_only = media_request(
            client.get("https://example.com/seg.ts"),
            RequestHeaders::referer_only("https://other.example/"),
        )
        .build()
        .unwrap();
        assert_eq!(
            ref_only
                .headers()
                .get(reqwest::header::REFERER)
                .and_then(|v| v.to_str().ok()),
            Some("https://other.example/")
        );
        assert!(ref_only.headers().get(reqwest::header::ORIGIN).is_none());

        let none = media_request(
            client.get("https://lh3.googleusercontent.com/d/x=d"),
            RequestHeaders::none(),
        )
        .build()
        .unwrap();
        assert!(none.headers().get(reqwest::header::REFERER).is_none());
        assert!(none.headers().get(reqwest::header::ORIGIN).is_none());

        assert!(RequestHeaders::none().is_empty());
        assert!(!RequestHeaders::referer_only("https://other.example/").is_empty());
        assert!(!RequestHeaders::with_origin(REFERER, ORIGIN).is_empty());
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

    async fn spawn_server(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn header_pair(headers: &axum::http::HeaderMap) -> (Option<String>, Option<String>) {
        let origin = headers
            .get(reqwest::header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let referer = headers
            .get(reqwest::header::REFERER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        (origin, referer)
    }

    #[tokio::test]
    async fn redirect_preserves_computed_origin_and_referer_instead_of_previous_url() {
        use std::sync::{Arc, Mutex};

        use axum::Router;
        use axum::http::HeaderMap;
        use axum::response::Redirect;
        use axum::routing::get;

        let seen = Arc::new(Mutex::new(
            Vec::<(String, Option<String>, Option<String>)>::new(),
        ));
        let seen_hop1 = Arc::clone(&seen);
        let seen_hop2 = Arc::clone(&seen);

        let app = Router::new()
            .route(
                "/start",
                get(move |headers: HeaderMap| {
                    let seen_hop1 = Arc::clone(&seen_hop1);
                    async move {
                        let (origin, referer) = header_pair(&headers);
                        seen_hop1
                            .lock()
                            .unwrap()
                            .push(("/start".into(), origin, referer));
                        Redirect::temporary("/target")
                    }
                }),
            )
            .route(
                "/target",
                get(move |headers: HeaderMap| {
                    let seen_hop2 = Arc::clone(&seen_hop2);
                    async move {
                        let (origin, referer) = header_pair(&headers);
                        seen_hop2
                            .lock()
                            .unwrap()
                            .push(("/target".into(), origin, referer));
                        "ok"
                    }
                }),
            );

        let base = spawn_server(app).await;
        let client = build_client().unwrap();
        let (status, final_url, body) =
            fetch_text_with_final_url(&client, &format!("{base}/start"), |_| {
                RequestHeaders::with_origin(F4STREAM_REFERER, F4STREAM_ORIGIN)
            })
            .await
            .unwrap();

        assert_eq!(status, StatusCode::OK);
        assert_eq!(final_url, format!("{base}/target"));
        assert_eq!(body, "ok");

        let recorded = seen.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                (
                    "/start".into(),
                    Some(F4STREAM_ORIGIN.into()),
                    Some(F4STREAM_REFERER.into()),
                ),
                (
                    "/target".into(),
                    Some(F4STREAM_ORIGIN.into()),
                    Some(F4STREAM_REFERER.into()),
                ),
            ]
        );
    }

    #[tokio::test]
    async fn cross_host_redirect_strips_and_adds_headers_per_hop() {
        use std::sync::{Arc, Mutex};

        use axum::Router;
        use axum::http::HeaderMap;
        use axum::response::Redirect;
        use axum::routing::get;

        let foreign_seen = Arc::new(Mutex::new(None::<(Option<String>, Option<String>)>));
        let foreign_seen_c = Arc::clone(&foreign_seen);
        let foreign_app = Router::new().route(
            "/foreign",
            get(move |headers: HeaderMap| {
                let foreign_seen_c = Arc::clone(&foreign_seen_c);
                async move {
                    *foreign_seen_c.lock().unwrap() = Some(header_pair(&headers));
                    "foreign-ok"
                }
            }),
        );
        let foreign_base = spawn_server(foreign_app).await;

        let with_hdrs_seen = Arc::new(Mutex::new(None::<(Option<String>, Option<String>)>));
        let with_hdrs_seen_c = Arc::clone(&with_hdrs_seen);
        let target_app = Router::new().route(
            "/with-headers",
            get(move |headers: HeaderMap| {
                let with_hdrs_seen_c = Arc::clone(&with_hdrs_seen_c);
                async move {
                    *with_hdrs_seen_c.lock().unwrap() = Some(header_pair(&headers));
                    "added-ok"
                }
            }),
        );
        let target_base = spawn_server(target_app).await;

        let foreign_target = format!("{foreign_base}/foreign");
        let added_target = format!("{target_base}/with-headers");
        let origin_app = Router::new()
            .route(
                "/to-foreign",
                get(move || {
                    let loc = foreign_target.clone();
                    async move { (StatusCode::FOUND, [(axum::http::header::LOCATION, loc)]) }
                }),
            )
            .route(
                "/to-target",
                get(move || {
                    let loc = added_target.clone();
                    async move { Redirect::permanent(&loc) }
                }),
            )
            .route(
                "/to-ftp",
                get(|| async {
                    (
                        StatusCode::FOUND,
                        [(axum::http::header::LOCATION, "ftp://example.com/file")],
                    )
                }),
            )
            .route("/loop", get(|| async { Redirect::temporary("/loop") }));
        let origin_base = spawn_server(origin_app).await;
        let client = build_client().unwrap();

        // Redirect from host with headers -> foreign host returning none() strips both.
        let (status, final_url, _) =
            fetch_text_with_final_url(&client, &format!("{origin_base}/to-foreign"), |hop| {
                if hop.starts_with(&origin_base) {
                    RequestHeaders::with_origin(REFERER, ORIGIN)
                } else {
                    RequestHeaders::none()
                }
            })
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(final_url, format!("{foreign_base}/foreign"));
        assert_eq!(*foreign_seen.lock().unwrap(), Some((None, None)));

        // Redirect from host returning none() -> target returning with_origin() adds both.
        let (status, final_url, _) =
            fetch_text_with_final_url(&client, &format!("{origin_base}/to-target"), |hop| {
                if hop.starts_with(&target_base) {
                    RequestHeaders::with_origin(F4STREAM_REFERER, F4STREAM_ORIGIN)
                } else {
                    RequestHeaders::none()
                }
            })
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(final_url, format!("{target_base}/with-headers"));
        assert_eq!(
            *with_hdrs_seen.lock().unwrap(),
            Some((Some(F4STREAM_ORIGIN.into()), Some(F4STREAM_REFERER.into())))
        );

        // Non-http(s) redirect is returned without following.
        let (status, final_url, _) =
            fetch_text_with_final_url(&client, &format!("{origin_base}/to-ftp"), |_| {
                RequestHeaders::none()
            })
            .await
            .unwrap();
        assert_eq!(status, StatusCode::FOUND);
        assert_eq!(final_url, format!("{origin_base}/to-ftp"));

        // Redirect loop stops at MAX_REDIRECTS.
        let (status, _, _) =
            fetch_text_with_final_url(&client, &format!("{origin_base}/loop"), |_| {
                RequestHeaders::none()
            })
            .await
            .unwrap();
        assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);

        // Image redirect also recomputes Referer per hop without leaking across hosts.
        *foreign_seen.lock().unwrap() = None;
        let (status, _, _) =
            fetch_image_bytes(&client, &format!("{origin_base}/to-foreign"), |hop| {
                hop.starts_with(&origin_base).then_some(REFERER)
            })
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(*foreign_seen.lock().unwrap(), Some((None, None)));
    }
}
