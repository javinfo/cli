use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::api::JavinfoClient;
use crate::cli::MovieArgs;

pub async fn run(args: MovieArgs) -> Result<()> {
    let code = args.code.trim();
    if code.is_empty() {
        bail!("no DVD code given — example: `javinfo movie SSIS-001`");
    }

    let providers = args
        .providers
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let client = JavinfoClient::from_config()?;
    info!(code, ?providers, "POST /movie");

    let resp = client.movie(code, providers).await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    let source = resp.source.as_deref().unwrap_or("?");
    let result = resp.result.as_ref();
    let dvd = result
        .and_then(|r| r.dvd_id.as_deref())
        .unwrap_or(code);
    let title = result
        .and_then(|r| r.title_en.as_deref().or(r.title_ja.as_deref()))
        .unwrap_or("");

    if title.is_empty() {
        println!("{dvd}  source={source}");
    } else {
        println!("{dvd}  source={source}  {title}");
    }

    // Streams only appear when a provider that has HLS answered (typically missav).
    if let Some(s) = result
        .and_then(|r| r.extra.as_ref())
        .and_then(|e| e.streams.as_ref())
        .filter(|s| !s.master.is_empty())
    {
        println!("master   {}", s.master);
        for v in &s.variants {
            println!("variant  {v}");
        }
    }

    Ok(())
}
