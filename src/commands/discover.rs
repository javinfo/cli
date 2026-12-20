//! Discovery endpoints under `/discover/*`.

use std::fmt::Write;

use clap::{Parser, Subcommand};
use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::api::{
    CalendarResponse, DiscoverRandomResponse, DiscoverStatsResponse, DiscoveryList, DuelResponse,
    ForYouResponse, GenresResponse, JavinfoClient, MovieCard, SeriesResponse, SimilarResponse,
    StudiosResponse, SuggestResponse, TagsResponse,
};
use crate::commands::query::CensoredArg;

#[derive(Debug, Parser)]
pub struct DiscoverArgs {
    /// Print full JSON response instead of human text.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: DiscoverCommand,
}

#[derive(Debug, Subcommand)]
pub enum DiscoverCommand {
    /// Trending releases (`GET /discover/trending`).
    Trending {
        #[arg(long)]
        range: Option<u32>,
        #[arg(long)]
        num: Option<u32>,
        #[arg(long)]
        genre: Option<String>,
    },

    /// Underrated older titles (`GET /discover/underrated`).
    Underrated {
        #[arg(long)]
        min_age_days: Option<u32>,
        #[arg(long)]
        num: Option<u32>,
    },

    /// Autocomplete suggestions (`GET /discover/suggestion`).
    #[command(visible_alias = "suggestion")]
    Suggest {
        q: String,
        #[arg(long)]
        num: Option<u32>,
    },

    /// Titles similar to a query or code (`GET /discover/similar`).
    Similar {
        q: String,
        #[arg(long)]
        num: Option<u32>,
    },

    /// Head-to-head title pair (`GET /discover/duel`).
    Duel {
        #[arg(long)]
        seed: Option<String>,
        #[arg(long)]
        genre: Option<String>,
        #[arg(long)]
        performer: Option<String>,
    },

    /// Release calendar (`GET /discover/calendar`).
    Calendar {
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },

    /// Popular tags (`GET /discover/tags`).
    Tags {
        #[arg(long)]
        range: Option<u32>,
        #[arg(long)]
        num: Option<u32>,
    },

    /// Studio directory or single-studio catalogue (`GET /discover/studios`).
    Studios {
        q: Option<String>,
        #[arg(long)]
        range: Option<u32>,
        #[arg(long)]
        num: Option<u32>,
        #[arg(long)]
        page: Option<u32>,
    },

    /// Releases in a series (`GET /discover/series`).
    Series {
        q: String,
        #[arg(long)]
        num: Option<u32>,
        #[arg(long)]
        page: Option<u32>,
    },

    /// Genre counts (`GET /discover/genres`).
    Genres {
        #[arg(long)]
        num: Option<u32>,
    },

    /// Filtered random discovery picks (`GET /discover/random`).
    Random {
        #[arg(long)]
        genre: Option<String>,
        #[arg(long)]
        performer: Option<String>,
        #[arg(long)]
        studio: Option<String>,
        #[arg(long, value_enum)]
        censored: Option<CensoredArg>,
        #[arg(long)]
        num: Option<u32>,
    },

    /// Personalized recommendations (`GET /discover/for-you`).
    ForYou {
        #[arg(long)]
        num: Option<u32>,
        #[arg(long)]
        lookback: Option<u32>,
    },

    /// Discovery corpus statistics (`GET /discover/stats`).
    Stats,
}

pub async fn run(args: DiscoverArgs) -> Result<()> {
    let client = JavinfoClient::from_config()?;
    let as_json = args.json;

    match args.command {
        DiscoverCommand::Trending { range, num, genre } => {
            info!(?range, ?num, ?genre, "GET /discover/trending");
            let resp = client
                .discover_trending(range, num, genre.as_deref())
                .await?;
            emit(as_json, &resp, format_discovery_list)
        }
        DiscoverCommand::Underrated { min_age_days, num } => {
            info!(?min_age_days, ?num, "GET /discover/underrated");
            let resp = client.discover_underrated(min_age_days, num).await?;
            emit(as_json, &resp, format_discovery_list)
        }
        DiscoverCommand::Suggest { q, num } => {
            let q = require_non_empty(&q, "javinfo discover suggest \"ssis\"")?;
            info!(q, ?num, "GET /discover/suggestion");
            let resp = client.discover_suggest(q, num).await?;
            emit(as_json, &resp, format_suggest)
        }
        DiscoverCommand::Similar { q, num } => {
            let q = require_non_empty(&q, "javinfo discover similar SSIS-001")?;
            info!(q, ?num, "GET /discover/similar");
            let resp = client.discover_similar(q, num).await?;
            emit(as_json, &resp, format_similar)
        }
        DiscoverCommand::Duel {
            seed,
            genre,
            performer,
        } => {
            info!(?seed, ?genre, ?performer, "GET /discover/duel");
            let resp = client
                .discover_duel(seed.as_deref(), genre.as_deref(), performer.as_deref())
                .await?;
            emit(as_json, &resp, format_duel)
        }
        DiscoverCommand::Calendar { from, to } => {
            info!(?from, ?to, "GET /discover/calendar");
            let resp = client
                .discover_calendar(from.as_deref(), to.as_deref())
                .await?;
            emit(as_json, &resp, format_calendar)
        }
        DiscoverCommand::Tags { range, num } => {
            info!(?range, ?num, "GET /discover/tags");
            let resp = client.discover_tags(range, num).await?;
            emit(as_json, &resp, format_tags)
        }
        DiscoverCommand::Studios {
            q,
            range,
            num,
            page,
        } => {
            let q_trimmed = q.as_deref().map(str::trim).filter(|s| !s.is_empty());
            info!(?q_trimmed, ?range, ?num, ?page, "GET /discover/studios");
            let resp = client.discover_studios(q_trimmed, range, num, page).await?;
            emit(as_json, &resp, format_studios)
        }
        DiscoverCommand::Series { q, num, page } => {
            let q = require_non_empty(&q, "javinfo discover series \"...\"")?;
            info!(q, ?num, ?page, "GET /discover/series");
            let resp = client.discover_series(q, num, page).await?;
            emit(as_json, &resp, format_series)
        }
        DiscoverCommand::Genres { num } => {
            info!(?num, "GET /discover/genres");
            let resp = client.discover_genres(num).await?;
            emit(as_json, &resp, format_genres)
        }
        DiscoverCommand::Random {
            genre,
            performer,
            studio,
            censored,
            num,
        } => {
            info!(?genre, ?performer, ?studio, ?censored, ?num, "GET /discover/random");
            let resp = client
                .discover_random(
                    genre.as_deref(),
                    performer.as_deref(),
                    studio.as_deref(),
                    censored.map(CensoredArg::as_str),
                    num,
                )
                .await?;
            emit(as_json, &resp, format_random)
        }
        DiscoverCommand::ForYou { num, lookback } => {
            info!(?num, ?lookback, "GET /discover/for-you");
            let resp = client.discover_for_you(num, lookback).await?;
            emit(as_json, &resp, format_for_you)
        }
        DiscoverCommand::Stats => {
            info!("GET /discover/stats");
            let resp = client.discover_stats().await?;
            emit(as_json, &resp, format_stats)
        }
    }
}

fn require_non_empty<'a>(raw: &'a str, example: &str) -> Result<&'a str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("query cannot be empty — example: `{example}`");
    }
    Ok(trimmed)
}

fn emit<T: serde::Serialize>(as_json: bool, value: &T, format: fn(&T) -> String) -> Result<()> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        print!("{}", format(value));
    }
    Ok(())
}

fn short_date(s: Option<&str>) -> &str {
    s.and_then(|d| d.split('T').next())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or("-")
}

fn format_cards(cards: &[MovieCard]) -> String {
    if cards.is_empty() {
        return "no results\n".to_string();
    }

    let code_w = cards.iter().map(|c| c.code.len()).max().unwrap_or(0);
    let any_rating = cards.iter().any(|c| c.rating.is_some());
    let mut out = String::new();

    for c in cards {
        let date = short_date(c.release_date.as_deref());
        let title = c.title.as_deref().or(c.title_ja.as_deref()).unwrap_or("");
        let _ = write!(out, "{:<code_w$}  {date:<10}", c.code);
        if any_rating {
            match c.rating {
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

fn format_discovery_list(resp: &DiscoveryList) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "source={}  count={}", resp.source, resp.count);
    out.push_str(&format_cards(&resp.results));
    out
}

fn format_suggest(resp: &SuggestResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "q={}  count={}", resp.q, resp.count);
    if resp.results.is_empty() {
        let _ = writeln!(out, "no results");
        return out;
    }

    let kind_w = resp.results.iter().map(|i| i.kind.len()).max().unwrap_or(0);
    let label_w = resp.results.iter().map(|i| i.label.len()).max().unwrap_or(0);

    for item in &resp.results {
        match item.extra.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(extra) => {
                let _ = writeln!(
                    out,
                    "{:<kind_w$}  {:<label_w$}  ({extra})",
                    item.kind, item.label
                );
            }
            None => {
                let _ = writeln!(out, "{:<kind_w$}  {}", item.kind, item.label);
            }
        }
    }
    out
}

fn format_similar(resp: &SimilarResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "source={}  count={}", resp.source, resp.count);
    if let Some(seed) = &resp.seed {
        let title = seed.title.as_deref().or(seed.title_ja.as_deref()).unwrap_or("");
        if title.is_empty() {
            let _ = writeln!(out, "seed: {}", seed.code);
        } else {
            let _ = writeln!(out, "seed: {}  {title}", seed.code);
        }
    }
    out.push_str(&format_cards(&resp.results));
    out
}

fn format_duel(resp: &DuelResponse) -> String {
    let mut out = String::new();
    if !resp.seed.is_empty() {
        let _ = writeln!(out, "seed={}", resp.seed);
    }
    for (slot, card) in [("A", resp.a.as_ref()), ("B", resp.b.as_ref())] {
        match card {
            Some(c) => {
                let date = short_date(c.release_date.as_deref());
                let title = c.title.as_deref().or(c.title_ja.as_deref()).unwrap_or("");
                let _ = write!(out, "{slot}  {}  {date}", c.code);
                if !title.is_empty() {
                    let _ = write!(out, "  {title}");
                }
                out.push('\n');
            }
            None => {
                let _ = writeln!(out, "{slot}  (none)");
            }
        }
    }
    out
}

fn format_calendar(resp: &CalendarResponse) -> String {
    let mut out = String::new();
    let trunc = if resp.truncated { " (truncated)" } else { "" };
    let _ = writeln!(
        out,
        "range={}..{}  count={}{trunc}",
        resp.from, resp.to, resp.count
    );
    if resp.days.is_empty() {
        let _ = writeln!(out, "no releases");
        return out;
    }

    for day in &resp.days {
        let _ = writeln!(out, "\n{} ({})", day.date, day.count);
        for c in &day.releases {
            let title = c.title.as_deref().or(c.title_ja.as_deref()).unwrap_or("");
            if title.is_empty() {
                let _ = writeln!(out, "  {}", c.code);
            } else {
                let _ = writeln!(out, "  {}  {title}", c.code);
            }
        }
    }
    out
}

fn format_tags(resp: &TagsResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "source={}  count={}", resp.source, resp.count);
    if resp.results.is_empty() {
        let _ = writeln!(out, "no results");
        return out;
    }
    let w = resp.results.iter().map(|t| t.tag.len()).max().unwrap_or(0);
    for t in &resp.results {
        let _ = writeln!(out, "{:<w$}  {:>6}", t.tag, t.count);
    }
    out
}

fn format_studios(resp: &StudiosResponse) -> String {
    let mut out = String::new();
    match resp {
        StudiosResponse::Directory {
            source,
            count,
            results,
            ..
        } => {
            let _ = writeln!(out, "source={source}  studios={count}");
            if results.is_empty() {
                let _ = writeln!(out, "no results");
                return out;
            }
            let w = results.iter().map(|s| s.studio.len()).max().unwrap_or(0);
            for s in results {
                let _ = writeln!(out, "{:<w$}  {:>6}", s.studio, s.count);
            }
        }
        StudiosResponse::Catalogue {
            source,
            studio,
            total,
            count,
            results,
            ..
        } => {
            let _ = writeln!(
                out,
                "source={source}  studio={studio}  showing {count}/{total}"
            );
            out.push_str(&format_cards(results));
        }
    }
    out
}

fn format_series(resp: &SeriesResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "source={}  series={}  showing {}/{}",
        resp.source, resp.series, resp.count, resp.total
    );
    out.push_str(&format_cards(&resp.results));
    out
}

fn format_genres(resp: &GenresResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "source={}  count={}", resp.source, resp.count);
    if resp.results.is_empty() {
        let _ = writeln!(out, "no results");
        return out;
    }
    let w = resp.results.iter().map(|g| g.genre.len()).max().unwrap_or(0);
    for g in &resp.results {
        let _ = writeln!(out, "{:<w$}  {:>6}", g.genre, g.count);
    }
    out
}

fn format_random(resp: &DiscoverRandomResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "count={}", resp.count);
    out.push_str(&format_cards(&resp.results));
    out
}

fn format_for_you(resp: &ForYouResponse) -> String {
    let mut out = String::new();
    let fallback = if resp.basis.fallback {
        "  (fallback)"
    } else {
        ""
    };
    let _ = writeln!(out, "source={}  count={}{fallback}", resp.source, resp.count);
    if !resp.basis.tags.is_empty() {
        let _ = writeln!(out, "tags: {}", resp.basis.tags.join(", "));
    }
    out.push_str(&format_cards(&resp.results));
    out
}

fn format_stats(resp: &DiscoverStatsResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "total={}  as_of={}", resp.total, resp.as_of);
    let w = resp.sources.keys().map(String::len).max().unwrap_or(0);
    for (src, count) in &resp.sources {
        let _ = writeln!(out, "{src:<w$}  {count:>8}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        CalendarDay, DiscoveryMeta, GenreCount, StudioCount, SuggestItem, TagCount,
    };

    #[test]
    fn parses_all_thirteen_subcommands_and_alias() {
        let cases: &[&[&str]] = &[
            &["discover", "trending", "--range", "7", "--num", "10", "--genre", "Drama"],
            &["discover", "underrated", "--min-age-days", "365", "--num", "5"],
            &["discover", "suggest", "ssis", "--num", "8"],
            &["discover", "suggestion", "ssis"],
            &["discover", "similar", "SSIS-001", "--num", "6"],
            &["discover", "duel", "--seed", "s1", "--genre", "Drama", "--performer", "Yua"],
            &["discover", "calendar", "--from", "2026-01-01", "--to", "2026-01-07"],
            &["discover", "tags", "--range", "30", "--num", "20"],
            &["discover", "studios"],
            &["discover", "studios", "S1", "--page", "2", "--num", "10"],
            &["discover", "series", "MySeries", "--page", "1"],
            &["discover", "genres", "--num", "15"],
            &["discover", "random", "--studio", "S1", "--censored", "censored", "--num", "3"],
            &["discover", "for-you", "--num", "10", "--lookback", "30"],
            &["discover", "stats", "--json"],
        ];

        for argv in cases {
            assert!(
                DiscoverArgs::try_parse_from(*argv).is_ok(),
                "failed to parse {argv:?}"
            );
        }

        assert!(require_non_empty("   ", "example").is_err());
        assert_eq!(require_non_empty("  SSIS ", "example").unwrap(), "SSIS");
        assert!(
            DiscoverArgs::try_parse_from(["discover", "random", "--censored", "invalid"]).is_err()
        );
    }

    #[test]
    fn formats_studios_directory_and_catalogue() {
        let dir = StudiosResponse::Directory {
            source: "fanza".into(),
            count: 2,
            results: vec![
                StudioCount {
                    studio: "S1".into(),
                    count: 120,
                },
                StudioCount {
                    studio: "MOODYZ".into(),
                    count: 95,
                },
            ],
            meta: DiscoveryMeta::default(),
        };
        let out = format_studios(&dir);
        assert!(out.contains("source=fanza  studios=2\n"), "{out}");
        assert!(out.contains("S1         120\n"), "{out}");
        assert!(out.contains("MOODYZ      95\n"), "{out}");

        let cat = StudiosResponse::Catalogue {
            source: "fanza".into(),
            studio: "S1".into(),
            total: 120,
            count: 1,
            results: vec![MovieCard {
                code: "SSIS-001".into(),
                title: Some("First".into()),
                release_date: Some("2024-01-02T00:00:00Z".into()),
                ..Default::default()
            }],
            meta: DiscoveryMeta::default(),
        };
        let out = format_studios(&cat);
        assert_eq!(
            out,
            "source=fanza  studio=S1  showing 1/120\n\
             SSIS-001  2024-01-02  First\n"
        );
    }

    #[test]
    fn formats_suggest_calendar_tags_genres_and_duel() {
        let suggest = SuggestResponse {
            q: "ss".into(),
            count: 1,
            results: vec![SuggestItem {
                kind: "movie".into(),
                value: "SSIS-001".into(),
                label: "SSIS-001".into(),
                extra: Some("2024".into()),
            }],
        };
        assert_eq!(
            format_suggest(&suggest),
            "q=ss  count=1\nmovie  SSIS-001  (2024)\n"
        );

        let cal = CalendarResponse {
            from: "2026-01-01".into(),
            to: "2026-01-02".into(),
            through: "2026-01-02".into(),
            truncated: false,
            count: 1,
            days: vec![CalendarDay {
                date: "2026-01-01".into(),
                count: 1,
                releases: vec![MovieCard {
                    code: "SSIS-100".into(),
                    title: Some("Release".into()),
                    ..Default::default()
                }],
            }],
            meta: DiscoveryMeta::default(),
        };
        let out = format_calendar(&cal);
        assert!(out.contains("2026-01-01 (1)\n  SSIS-100  Release\n"), "{out}");

        let tags = TagsResponse {
            source: "fanza".into(),
            count: 1,
            results: vec![TagCount {
                tag: "solo".into(),
                count: 10,
            }],
            meta: DiscoveryMeta::default(),
        };
        assert!(format_tags(&tags).contains("solo      10\n"));

        let genres = GenresResponse {
            source: "fanza".into(),
            count: 1,
            results: vec![GenreCount {
                genre: "drama".into(),
                count: 5,
            }],
            meta: DiscoveryMeta::default(),
        };
        assert!(format_genres(&genres).contains("drama       5\n"));

        let duel = DuelResponse {
            seed: "abc".into(),
            a: Some(MovieCard {
                code: "A-1".into(),
                title: Some("One".into()),
                ..Default::default()
            }),
            b: None,
        };
        assert_eq!(
            format_duel(&duel),
            "seed=abc\nA  A-1  -  One\nB  (none)\n"
        );
    }
}
