//! Fetch random full movie records via `GET /random`.

use std::fmt::Write;

use clap::Parser;
use color_eyre::eyre::Result;
use tracing::info;

use crate::api::{JavinfoClient, MovieResult};

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Parser)]
pub struct RandomArgs {
    /// Number of random titles to fetch (1..=50).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=50))]
    pub num: Option<u32>,

    /// Print full JSON array instead of human text.
    #[arg(long)]
    pub json: bool,
}

#[allow(dead_code)] // Wired in Wave 3
pub async fn run(args: RandomArgs) -> Result<()> {
    let client = JavinfoClient::from_config()?;
    info!(?args.num, "GET /random");

    let items = client.random(args.num).await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(());
    }

    print!("{}", format_random(&items));
    Ok(())
}

fn short_date(s: Option<&str>) -> &str {
    s.and_then(|d| d.split('T').next())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or("-")
}

fn format_random(items: &[MovieResult]) -> String {
    if items.is_empty() {
        return "no results\n".to_string();
    }

    let code_width = items
        .iter()
        .map(|m| {
            m.dvd_id
                .as_deref()
                .or(m.content_id.as_deref())
                .unwrap_or("-")
                .len()
        })
        .max()
        .unwrap_or(0);
    let maker_width = items
        .iter()
        .map(|m| m.makers.first().map(String::as_str).unwrap_or("-").len())
        .max()
        .unwrap_or(0);

    let mut out = String::new();
    for m in items {
        let code = m
            .dvd_id
            .as_deref()
            .or(m.content_id.as_deref())
            .unwrap_or("-");
        let date = short_date(m.release_date.as_deref());
        let maker = m.makers.first().map(String::as_str).unwrap_or("-");
        let title = m.title_en.as_deref().or(m.title_ja.as_deref()).unwrap_or("");

        let _ = write!(out, "{code:<code_width$}  {date:<10}  {maker:<maker_width$}");
        if !title.is_empty() {
            let _ = write!(out, "  {title}");
        }
        out.push('\n');
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_random_args_and_bounds() {
        let default = RandomArgs::try_parse_from(["random"]).unwrap();
        assert_eq!(default.num, None);
        assert!(!default.json);

        let ok = RandomArgs::try_parse_from(["random", "--num", "5", "--json"]).unwrap();
        assert_eq!(ok.num, Some(5));
        assert!(ok.json);

        assert!(RandomArgs::try_parse_from(["random", "--num", "0"]).is_err());
        assert!(RandomArgs::try_parse_from(["random", "--num", "51"]).is_err());
    }

    #[test]
    fn formats_random_list_and_empty() {
        assert_eq!(format_random(&[]), "no results\n");

        let items = vec![
            MovieResult {
                dvd_id: Some("SSIS-001".into()),
                release_date: Some("2024-02-10T00:00:00.000Z".into()),
                makers: vec!["S1".into(), "Other".into()],
                title_en: Some("Sample One".into()),
                ..Default::default()
            },
            MovieResult {
                content_id: Some("abc002".into()),
                title_ja: Some("題名".into()),
                ..Default::default()
            },
        ];

        assert_eq!(
            format_random(&items),
            "SSIS-001  2024-02-10  S1  Sample One\n\
             abc002    -           -   題名\n"
        );
    }
}
