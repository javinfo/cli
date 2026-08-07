use color_eyre::eyre::{Result, WrapErr, eyre};
use reqwest::Client;
use std::time::Duration;

pub const REFERER: &str = "https://missav.ws/";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

pub fn build_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        .gzip(true)
        .build()
        .wrap_err("failed to build HTTP client")
}

pub async fn fetch_text(client: &Client, url: &str) -> Result<String> {
    let response = client
        .get(url)
        .header(reqwest::header::REFERER, REFERER)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .wrap_err_with(|| format!("request failed for {url}"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(eyre!("fetch {status} {url}"));
    }

    response
        .text()
        .await
        .wrap_err_with(|| format!("failed to read body for {url}"))
}

pub async fn fetch_bytes(client: &Client, url: &str) -> Result<(reqwest::StatusCode, bytes::Bytes)> {
    let response = client
        .get(url)
        .header(reqwest::header::REFERER, REFERER)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .wrap_err_with(|| format!("request failed for {url}"))?;

    let status = response.status();
    let body = response
        .bytes()
        .await
        .wrap_err_with(|| format!("failed to read body for {url}"))?;
    Ok((status, body))
}
