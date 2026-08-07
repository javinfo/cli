use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::api::JavinfoClient;
use crate::cli::MovieArgs;

const DEFAULT_PROVIDER: &str = "missav";

pub async fn run(args: MovieArgs) -> Result<()> {
    let code = args.code.trim();
    if code.is_empty() {
        bail!("code cannot be empty");
    }

    let provider = args
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_PROVIDER);

    let client = JavinfoClient::from_config()?;
    info!(code, provider, "POST /movie");

    let resp = client.movie(code, provider).await?;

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

    let streams = result
        .and_then(|r| r.extra.as_ref())
        .and_then(|e| e.streams.as_ref());

    match streams {
        Some(s) if !s.master.is_empty() => {
            println!("master   {}", s.master);
            for v in &s.variants {
                println!("variant  {v}");
            }
            Ok(())
        }
        _ => {
            if let Some(page) = result
                .and_then(|r| r.extra.as_ref())
                .and_then(|e| e.page_url.as_deref())
            {
                eprintln!("no streams in response (page: {page})");
            } else {
                eprintln!("no streams in response for provider `{provider}`");
            }
            bail!("missing result.extra.streams — pin missav or check the code");
        }
    }
}
