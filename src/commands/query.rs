//! Multi-result search and browse-by-filter via `POST /query`.

use std::fmt::Write;

use clap::{Parser, ValueEnum};
use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::api::{JavinfoClient, QueryFilter, QueryRequest, QueryResponse};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CensoredArg {
    Censored,
    Uncensored,
}

impl CensoredArg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Censored => "censored",
            Self::Uncensored => "uncensored",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AvailabilityArg {
    Playable,
    Magnets,
    Subtitle,
    Single,
}

impl AvailabilityArg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Playable => "playable",
            Self::Magnets => "magnets",
            Self::Subtitle => "subtitle",
            Self::Single => "single",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum QuerySortArg {
    Relevance,
    Release,
    Update,
    Rating,
    Views,
}

impl QuerySortArg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Release => "release",
            Self::Update => "update",
            Self::Rating => "rating",
            Self::Views => "views",
        }
    }
}

#[derive(Debug, Parser)]
pub struct QueryArgs {
    /// Free-text search query (optional if at least one filter flag is set).
    pub q: Option<String>,

    /// Restrict providers (comma-separated, e.g. `fanza,missav`).
    #[arg(long = "providers", value_name = "LIST")]
    pub providers: Option<String>,

    /// Filter by genre.
    #[arg(long)]
    pub genre: Option<String>,

    /// Filter by actress name.
    #[arg(long)]
    pub actress: Option<String>,

    /// Filter by maker/studio.
    #[arg(long)]
    pub maker: Option<String>,

    /// Filter by series.
    #[arg(long)]
    pub series: Option<String>,

    /// Filter by director.
    #[arg(long)]
    pub director: Option<String>,

    /// Filter by label.
    #[arg(long)]
    pub label: Option<String>,

    /// Filter by actor name.
    #[arg(long)]
    pub actor: Option<String>,

    /// Filter by censorship status (`censored` or `uncensored`).
    #[arg(long, value_enum)]
    pub censored: Option<CensoredArg>,

    /// Minimum runtime in minutes.
    #[arg(long)]
    pub runtime_min: Option<f64>,

    /// Maximum runtime in minutes.
    #[arg(long)]
    pub runtime_max: Option<f64>,

    /// Earliest release date (e.g. `2024-01-01`).
    #[arg(long)]
    pub release_after: Option<String>,

    /// Latest release date (e.g. `2024-12-31`).
    #[arg(long)]
    pub release_before: Option<String>,

    /// Filter by availability (`playable`, `magnets`, `subtitle`, `single`).
    #[arg(long, value_enum)]
    pub availability: Option<AvailabilityArg>,

    /// Sort order (`relevance`, `release`, `update`, `rating`, `views`).
    #[arg(long, value_enum)]
    pub sort: Option<QuerySortArg>,

    /// Page number (1-indexed).
    #[arg(long)]
    pub page: Option<u32>,

    /// Results per page.
    #[arg(long)]
    pub num: Option<u32>,

    /// Print full JSON response instead of human text.
    #[arg(long)]
    pub json: bool,
}

pub async fn run(args: QueryArgs) -> Result<()> {
    let req = build_request(&args)?;
    let client = JavinfoClient::from_config()?;
    info!(q = %req.q, ?req.providers, "POST /query");

    let resp = client.query(&req).await?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }

    print!("{}", format_query(&resp));
    Ok(())
}

fn build_request(args: &QueryArgs) -> Result<QueryRequest> {
    let q = args.q.as_deref().map(str::trim).unwrap_or("").to_string();

    let providers = args.providers.as_deref().and_then(|raw| {
        let list: Vec<String> = raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        (!list.is_empty()).then_some(list)
    });

    let filter = QueryFilter {
        genre: trim_opt(args.genre.as_deref()),
        actress: trim_opt(args.actress.as_deref()),
        maker: trim_opt(args.maker.as_deref()),
        series: trim_opt(args.series.as_deref()),
        director: trim_opt(args.director.as_deref()),
        label: trim_opt(args.label.as_deref()),
        actor: trim_opt(args.actor.as_deref()),
        censored: args.censored.map(|c| c.as_str().to_string()),
        runtime_min: args.runtime_min,
        runtime_max: args.runtime_max,
        release_after: trim_opt(args.release_after.as_deref()),
        release_before: trim_opt(args.release_before.as_deref()),
        availability: args.availability.map(|a| a.as_str().to_string()),
    };

    let has_filter = filter.genre.is_some()
        || filter.actress.is_some()
        || filter.maker.is_some()
        || filter.series.is_some()
        || filter.director.is_some()
        || filter.label.is_some()
        || filter.actor.is_some()
        || filter.censored.is_some()
        || filter.runtime_min.is_some()
        || filter.runtime_max.is_some()
        || filter.release_after.is_some()
        || filter.release_before.is_some()
        || filter.availability.is_some();

    if q.is_empty() && !has_filter {
        bail!(
            "provide a search query or at least one filter — \
             example: `javinfo query \"SSIS\"` or `javinfo query --maker S1 --sort release`"
        );
    }

    Ok(QueryRequest {
        q,
        providers,
        filter: has_filter.then_some(filter),
        sort: args.sort.map(|s| s.as_str().to_string()),
        page: args.page,
        num: args.num,
    })
}

fn trim_opt(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn short_date(s: Option<&str>) -> &str {
    s.and_then(|d| d.split('T').next())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or("-")
}

fn format_query(resp: &QueryResponse) -> String {
    let mut out = String::new();
    let source = if resp.source.trim().is_empty() {
        "?"
    } else {
        resp.source.trim()
    };

    match resp.total {
        Some(total) => {
            let _ = writeln!(out, "source={source}  showing {}/{total}", resp.count);
        }
        None => {
            let _ = writeln!(out, "source={source}  showing {}", resp.count);
        }
    }

    if resp.results.is_empty() {
        let _ = writeln!(out, "no results");
        return out;
    }

    let id_width = resp
        .results
        .iter()
        .map(|h| h.dvd_id.as_deref().unwrap_or(&h.id).len())
        .max()
        .unwrap_or(0);
    let any_rating = resp
        .results
        .iter()
        .any(|h| h.extra.as_ref().and_then(|e| e.rating).is_some());

    for hit in &resp.results {
        let code = hit.dvd_id.as_deref().unwrap_or(&hit.id);
        let date = short_date(hit.release_date.as_deref());
        let title = hit
            .title
            .as_deref()
            .or_else(|| {
                hit.extra
                    .as_ref()
                    .and_then(|e| e.title_en.as_deref().or(e.title_ja.as_deref()))
            })
            .unwrap_or("");

        let _ = write!(out, "{code:<id_width$}  {date:<10}");
        if any_rating {
            match hit.extra.as_ref().and_then(|e| e.rating) {
                Some(r) => {
                    let _ = write!(out, "  {r:>5.2}");
                }
                None => {
                    let _ = write!(out, "      -");
                }
            }
        }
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
    use crate::api::{QueryHit, QueryHitExtra};

    #[test]
    fn parses_query_args_and_validates() {
        let empty = QueryArgs::try_parse_from(["query"]).unwrap();
        assert!(build_request(&empty).is_err());

        let only_opts =
            QueryArgs::try_parse_from(["query", "--providers", "fanza", "--num", "5"]).unwrap();
        assert!(build_request(&only_opts).is_err());

        let with_q = QueryArgs::try_parse_from([
            "query",
            "SSIS",
            "--providers",
            "fanza, missav",
            "--sort",
            "rating",
            "--page",
            "2",
            "--num",
            "10",
            "--json",
        ])
        .unwrap();
        assert!(with_q.json);
        let req = build_request(&with_q).unwrap();
        assert_eq!(req.q, "SSIS");
        assert_eq!(req.providers, Some(vec!["fanza".into(), "missav".into()]));
        assert!(req.filter.is_none());
        assert_eq!(req.sort.as_deref(), Some("rating"));
        assert_eq!(req.page, Some(2));
        assert_eq!(req.num, Some(10));

        let with_filter = QueryArgs::try_parse_from([
            "query",
            "--maker",
            "S1",
            "--censored",
            "uncensored",
            "--runtime-min",
            "90",
        ])
        .unwrap();
        let req = build_request(&with_filter).unwrap();
        assert_eq!(req.q, "");
        let filter = req.filter.unwrap();
        assert_eq!(filter.maker.as_deref(), Some("S1"));
        assert_eq!(filter.censored.as_deref(), Some("uncensored"));
        assert_eq!(filter.runtime_min, Some(90.0));

        let with_avail =
            QueryArgs::try_parse_from(["query", "--availability", "playable"]).unwrap();
        let req = build_request(&with_avail).unwrap();
        assert_eq!(req.q, "");
        assert_eq!(req.filter.unwrap().availability.as_deref(), Some("playable"));
        assert!(QueryArgs::try_parse_from(["query", "--availability", "bogus"]).is_err());
    }

    #[test]
    fn formats_query_output_and_empty() {
        let empty = QueryResponse {
            q: "none".into(),
            source: "fanza".into(),
            count: 0,
            total: Some(0),
            results: vec![],
        };
        assert_eq!(format_query(&empty), "source=fanza  showing 0/0\nno results\n");

        let resp = QueryResponse {
            q: "SSIS".into(),
            source: "javlibrary".into(),
            count: 2,
            total: Some(42),
            results: vec![
                QueryHit {
                    id: "ssis001".into(),
                    dvd_id: Some("SSIS-001".into()),
                    title: Some("First Title".into()),
                    release_date: Some("2024-05-01T00:00:00.000Z".into()),
                    extra: Some(QueryHitExtra {
                        rating: Some(8.75),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                QueryHit {
                    id: "ab-2".into(),
                    dvd_id: None,
                    title: None,
                    release_date: None,
                    extra: Some(QueryHitExtra {
                        title_ja: Some("邦題".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
        };

        let out = format_query(&resp);
        assert_eq!(
            out,
            "source=javlibrary  showing 2/42\n\
             SSIS-001  2024-05-01   8.75  First Title\n\
             ab-2      -               -  邦題\n"
        );
    }
}
