//! `/analytics/*` commands.

use std::fmt::Write as _;

use clap::{Args, Subcommand, ValueEnum};
use color_eyre::eyre::{bail, Result};
use tracing::info;

use crate::api::{
    IdolCostarsResponse, IdolOhlcResponse, IdolStatsResponse, IdolTimelineResponse, JavinfoClient,
    LeaderboardResponse, MarketResponse,
};

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Args)]
pub struct AnalyticsArgs {
    /// Output raw JSON response.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: AnalyticsCommand,
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Subcommand)]
pub enum AnalyticsCommand {
    /// Performer-level analytics endpoints.
    Idol(AnalyticsIdolArgs),

    /// Performer leaderboard (`GET /analytics/leaderboard`).
    Leaderboard {
        /// Lookback window in days.
        #[arg(long)]
        range: Option<u32>,

        /// Ranking metric.
        #[arg(long, value_enum)]
        metric: Option<LeaderboardMetric>,

        /// Number of entries to return.
        #[arg(long)]
        num: Option<u32>,
    },

    /// Market volume and genre movers (`GET /analytics/market`).
    Market {
        /// Number of weeks to include.
        #[arg(long)]
        weeks: Option<u32>,

        /// Number of genre gainers/losers to return.
        #[arg(long)]
        movers: Option<u32>,
    },
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Args)]
pub struct AnalyticsIdolArgs {
    #[command(subcommand)]
    pub command: AnalyticsIdolCommand,
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Subcommand)]
pub enum AnalyticsIdolCommand {
    /// Aggregate career stats for a performer (`GET /analytics/idols/stats`).
    Stats {
        /// Performer name or ID.
        q: String,
    },

    /// OHLC release/rating candles for a performer (`GET /analytics/idols/ohlc`).
    Ohlc {
        /// Performer name or ID.
        q: String,

        /// Candle time bucket.
        #[arg(long, value_enum)]
        bucket: Option<OhlcBucket>,

        /// Maximum number of candles to return.
        #[arg(long)]
        limit: Option<u32>,
    },

    /// Frequent co-stars for a performer (`GET /analytics/idols/costars`).
    Costars {
        /// Performer name or ID.
        q: String,

        /// Maximum number of co-stars to return.
        #[arg(long)]
        num: Option<u32>,
    },

    /// Monthly release timeline for a performer (`GET /analytics/idols/timeline`).
    Timeline {
        /// Performer name or ID.
        q: String,
    },
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OhlcBucket {
    Day,
    Week,
    Month,
}

impl OhlcBucket {
    fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }
}

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LeaderboardMetric {
    Releases,
    Rating,
    Momentum,
}

impl LeaderboardMetric {
    fn as_str(self) -> &'static str {
        match self {
            Self::Releases => "releases",
            Self::Rating => "rating",
            Self::Momentum => "momentum",
        }
    }
}

#[allow(dead_code)] // Wired in Wave 3
pub async fn run(args: AnalyticsArgs) -> Result<()> {
    let client = JavinfoClient::from_config()?;

    match args.command {
        AnalyticsCommand::Idol(idol) => match idol.command {
            AnalyticsIdolCommand::Stats { q } => {
                let q = require_non_empty(&q, "performer query")?;
                info!(q, "GET /analytics/idols/stats");
                let resp = client.analytics_idol_stats(q).await?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&resp)?);
                } else {
                    print!("{}", format_idol_stats(&resp));
                }
            }
            AnalyticsIdolCommand::Ohlc { q, bucket, limit } => {
                let q = require_non_empty(&q, "performer query")?;
                let bucket_s = bucket.map(OhlcBucket::as_str);
                info!(q, ?bucket_s, ?limit, "GET /analytics/idols/ohlc");
                let resp = client.analytics_idol_ohlc(q, bucket_s, limit).await?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&resp)?);
                } else {
                    print!("{}", format_idol_ohlc(&resp));
                }
            }
            AnalyticsIdolCommand::Costars { q, num } => {
                let q = require_non_empty(&q, "performer query")?;
                info!(q, ?num, "GET /analytics/idols/costars");
                let resp = client.analytics_idol_costars(q, num).await?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&resp)?);
                } else {
                    print!("{}", format_idol_costars(&resp));
                }
            }
            AnalyticsIdolCommand::Timeline { q } => {
                let q = require_non_empty(&q, "performer query")?;
                info!(q, "GET /analytics/idols/timeline");
                let resp = client.analytics_idol_timeline(q).await?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&resp)?);
                } else {
                    print!("{}", format_idol_timeline(&resp));
                }
            }
        },
        AnalyticsCommand::Leaderboard { range, metric, num } => {
            let metric_s = metric.map(LeaderboardMetric::as_str);
            info!(?range, ?metric_s, ?num, "GET /analytics/leaderboard");
            let resp = client.analytics_leaderboard(range, metric_s, num).await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
            } else {
                print!("{}", format_leaderboard(&resp));
            }
        }
        AnalyticsCommand::Market { weeks, movers } => {
            info!(?weeks, ?movers, "GET /analytics/market");
            let resp = client.analytics_market(weeks, movers).await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
            } else {
                print!("{}", format_market(&resp));
            }
        }
    }

    Ok(())
}

fn require_non_empty<'a>(raw: &'a str, label: &str) -> Result<&'a str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{label} cannot be empty");
    }
    Ok(trimmed)
}

fn format_idol_stats(r: &IdolStatsResponse) -> String {
    let mut out = String::new();
    let name = r
        .idol
        .name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(r.idol.name_ja.as_deref().filter(|s| !s.is_empty()))
        .unwrap_or(&r.idol.id);
    let _ = writeln!(out, "idol        {name} ({})", r.idol.id);
    if let Some(ja) = r.idol.name_ja.as_deref().filter(|s| !s.is_empty() && *s != name) {
        let _ = writeln!(out, "name_ja     {ja}");
    }
    let _ = writeln!(
        out,
        "works       {} (last 90d: {}, studios: {})",
        r.works, r.releases_last90, r.studio_count
    );
    if !r.works_by_source.is_empty() {
        let parts: Vec<String> = r
            .works_by_source
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let _ = writeln!(out, "sources     {}", parts.join("  "));
    }
    if r.first_release.is_some() || r.last_release.is_some() {
        let _ = writeln!(
            out,
            "active      {} -> {}",
            r.first_release.as_deref().unwrap_or("-"),
            r.last_release.as_deref().unwrap_or("-")
        );
    }
    if let Some(avg) = r.avg_rating {
        let _ = writeln!(out, "rating      {avg:.2} ({} rated titles)", r.rated_titles);
    }
    if let Some(cadence) = r.cadence_days {
        let _ = writeln!(out, "cadence     {cadence:.1} days");
    }
    let _ = writeln!(out, "star_power  {}/100 ({:.2})", r.star_power100, r.star_power);
    if !r.top_genres.is_empty() {
        let genres: Vec<String> = r
            .top_genres
            .iter()
            .map(|g| format!("{} ({})", g.genre, g.count))
            .collect();
        let _ = writeln!(out, "top_genres  {}", genres.join(", "));
    }
    if !r.top_studios.is_empty() {
        let studios: Vec<String> = r
            .top_studios
            .iter()
            .map(|s| format!("{} ({})", s.studio, s.count))
            .collect();
        let _ = writeln!(out, "top_studios {}", studios.join(", "));
    }
    if !r.as_of.is_empty() {
        let _ = writeln!(out, "as_of       {}", r.as_of);
    }
    out
}

fn format_idol_ohlc(r: &IdolOhlcResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "id={}  metric={}  bucket={}  source={}  total={}  change={:+.2}%",
        r.id, r.metric, r.bucket, r.source, r.total_releases, r.change_pct
    );
    if !r.candles.is_empty() {
        let _ = writeln!(
            out,
            "  {:<12}  {:>8}  {:>8}  {:>8}  {:>8}  {:>8}",
            "time", "open", "high", "low", "close", "vol"
        );
        for c in &r.candles {
            let _ = writeln!(
                out,
                "  {:<12}  {:>8.2}  {:>8.2}  {:>8.2}  {:>8.2}  {:>8.1}",
                c.t, c.o, c.h, c.l, c.c, c.v
            );
        }
    }
    if r.truncated {
        let _ = writeln!(out, "  (truncated)");
    }
    if !r.as_of.is_empty() {
        let _ = writeln!(out, "as_of  {}", r.as_of);
    }
    out
}

fn format_idol_costars(r: &IdolCostarsResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "id={}  count={}", r.id, r.count);
    let name_w = r
        .results
        .iter()
        .map(|c| c.name.len())
        .max()
        .unwrap_or(4)
        .clamp(4, 32);
    for entry in &r.results {
        let _ = writeln!(out, "  {:<name_w$}  {}", entry.name, entry.shared_titles);
    }
    if !r.as_of.is_empty() {
        let _ = writeln!(out, "as_of  {}", r.as_of);
    }
    out
}

fn format_idol_timeline(r: &IdolTimelineResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "id={}  debut={}  latest={}  peak={}",
        r.id,
        r.debut.as_deref().unwrap_or("-"),
        r.latest.as_deref().unwrap_or("-"),
        r.peak_month.as_deref().unwrap_or("-")
    );
    if let Some(gap) = r.longest_gap_days {
        let _ = writeln!(out, "longest_gap  {gap:.0} days");
    }
    for m in &r.months {
        let _ = writeln!(out, "  {:<10}  {}", m.month, m.releases);
    }
    if r.truncated {
        let _ = writeln!(out, "  (truncated)");
    }
    if !r.as_of.is_empty() {
        let _ = writeln!(out, "as_of  {}", r.as_of);
    }
    out
}

fn format_leaderboard(r: &LeaderboardResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "metric={}  range={}d  count={}",
        r.metric, r.range, r.count
    );
    if !r.results.is_empty() {
        let name_w = r
            .results
            .iter()
            .map(|e| e.name.len())
            .max()
            .unwrap_or(4)
            .clamp(4, 28);
        let _ = writeln!(
            out,
            "  {:>3}  {:<name_w$}  {:>8}  {:>6}  {:>7}  {:>7}  last",
            "#", "name", "releases", "rating", "studios", "score"
        );
        for (i, e) in r.results.iter().enumerate() {
            let rating = e
                .avg_rating
                .map(|v| format!("{v:.2}"))
                .unwrap_or_else(|| "-".into());
            let _ = writeln!(
                out,
                "  {:>3}  {:<name_w$}  {:>8}  {:>6}  {:>7}  {:>7.2}  {}",
                i + 1,
                e.name,
                e.releases,
                rating,
                e.studios,
                e.score,
                e.last_release.as_deref().unwrap_or("-")
            );
        }
    }
    if r.truncated {
        let _ = writeln!(out, "  (truncated)");
    }
    if !r.as_of.is_empty() {
        let _ = writeln!(out, "as_of  {}", r.as_of);
    }
    out
}

fn format_market(r: &MarketResponse) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "weeks={}  total_releases={}  change={:+.2}%",
        r.weeks, r.total_releases, r.change_pct
    );
    if !r.volume.is_empty() {
        let _ = writeln!(out, "volume");
        for w in &r.volume {
            let _ = writeln!(out, "  {:<12}  {}", w.week, w.releases);
        }
    }
    if !r.genres.gainers.is_empty() {
        let _ = writeln!(out, "gainers");
        for g in &r.genres.gainers {
            let _ = writeln!(
                out,
                "  {:<20}  {:>+7.2}%  ({} -> {})",
                g.genre, g.change_pct, g.previous, g.current
            );
        }
    }
    if !r.genres.losers.is_empty() {
        let _ = writeln!(out, "losers");
        for l in &r.genres.losers {
            let _ = writeln!(
                out,
                "  {:<20}  {:>+7.2}%  ({} -> {})",
                l.genre, l.change_pct, l.previous, l.current
            );
        }
    }
    if r.truncated {
        let _ = writeln!(out, "  (truncated)");
    }
    if !r.as_of.is_empty() {
        let _ = writeln!(out, "as_of  {}", r.as_of);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        AnalyticsIdolDoc, CostarEntry, GenreCountPair, GenreMover, LeaderboardEntry, MarketGenres,
        MarketVolumeWeek, OhlcCandle, StudioCountPair, TimelineMonth,
    };
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(flatten)]
        args: AnalyticsArgs,
    }

    #[test]
    fn parses_analytics_subcommands() {
        let s = TestCli::try_parse_from(["t", "--json", "idol", "stats", "Yua Mikami"]).unwrap();
        assert!(s.args.json);
        assert!(matches!(
            s.args.command,
            AnalyticsCommand::Idol(AnalyticsIdolArgs {
                command: AnalyticsIdolCommand::Stats { .. }
            })
        ));

        let o = TestCli::try_parse_from([
            "t", "idol", "ohlc", "id-1", "--bucket", "week", "--limit", "12",
        ])
        .unwrap();
        match o.args.command {
            AnalyticsCommand::Idol(AnalyticsIdolArgs {
                command: AnalyticsIdolCommand::Ohlc { q, bucket, limit },
            }) => {
                assert_eq!(q, "id-1");
                assert_eq!(bucket, Some(OhlcBucket::Week));
                assert_eq!(limit, Some(12));
            }
            _ => panic!("expected ohlc"),
        }

        let c = TestCli::try_parse_from(["t", "idol", "costars", "id-1", "--num", "5"]).unwrap();
        assert!(matches!(
            c.args.command,
            AnalyticsCommand::Idol(AnalyticsIdolArgs {
                command: AnalyticsIdolCommand::Costars { num: Some(5), .. }
            })
        ));

        let tl = TestCli::try_parse_from(["t", "idol", "timeline", "id-1"]).unwrap();
        assert!(matches!(
            tl.args.command,
            AnalyticsCommand::Idol(AnalyticsIdolArgs {
                command: AnalyticsIdolCommand::Timeline { .. }
            })
        ));

        let lb = TestCli::try_parse_from([
            "t", "leaderboard", "--range", "90", "--metric", "momentum", "--num", "20",
        ])
        .unwrap();
        match lb.args.command {
            AnalyticsCommand::Leaderboard { range, metric, num } => {
                assert_eq!(range, Some(90));
                assert_eq!(metric, Some(LeaderboardMetric::Momentum));
                assert_eq!(num, Some(20));
            }
            _ => panic!("expected leaderboard"),
        }

        let mk = TestCli::try_parse_from(["t", "market", "--weeks", "8", "--movers", "5"]).unwrap();
        match mk.args.command {
            AnalyticsCommand::Market { weeks, movers } => {
                assert_eq!(weeks, Some(8));
                assert_eq!(movers, Some(5));
            }
            _ => panic!("expected market"),
        }
    }

    #[test]
    fn formats_all_analytics_responses() {
        let stats = IdolStatsResponse {
            idol: AnalyticsIdolDoc {
                id: "p1".into(),
                name: Some("Alice".into()),
                ..Default::default()
            },
            works: 42,
            avg_rating: Some(4.5),
            rated_titles: 10,
            star_power100: 88,
            star_power: 0.88,
            top_genres: vec![GenreCountPair {
                genre: "Drama".into(),
                count: 12,
            }],
            top_studios: vec![StudioCountPair {
                studio: "S1".into(),
                count: 8,
            }],
            as_of: "2026-01-01".into(),
            ..Default::default()
        };
        let out = format_idol_stats(&stats);
        assert!(out.contains("Alice (p1)"));
        assert!(out.contains("star_power  88/100"));
        assert!(out.contains("Drama (12)"));

        let ohlc = IdolOhlcResponse {
            id: "p1".into(),
            metric: "releases".into(),
            bucket: "month".into(),
            source: "fanza".into(),
            candles: vec![OhlcCandle {
                t: "2026-01".into(),
                o: 1.0,
                h: 3.0,
                l: 1.0,
                c: 2.0,
                v: 5.0,
            }],
            change_pct: 12.5,
            total_releases: 5,
            ..Default::default()
        };
        assert!(format_idol_ohlc(&ohlc).contains("+12.50%"));

        let costars = IdolCostarsResponse {
            id: "p1".into(),
            count: 1,
            results: vec![CostarEntry {
                name: "Bob".into(),
                shared_titles: 3,
            }],
            ..Default::default()
        };
        assert!(format_idol_costars(&costars).contains("Bob"));

        let timeline = IdolTimelineResponse {
            id: "p1".into(),
            debut: Some("2022-01".into()),
            latest: Some("2026-01".into()),
            peak_month: Some("2024-06".into()),
            longest_gap_days: Some(45.0),
            months: vec![TimelineMonth {
                month: "2024-06".into(),
                releases: 4,
            }],
            ..Default::default()
        };
        let tl_out = format_idol_timeline(&timeline);
        assert!(tl_out.contains("longest_gap  45 days"));
        assert!(tl_out.contains("2024-06"));

        let lb = LeaderboardResponse {
            metric: "rating".into(),
            range: 30,
            count: 1,
            results: vec![LeaderboardEntry {
                name: "Alice".into(),
                releases: 10,
                avg_rating: Some(4.8),
                studios: 2,
                score: 95.5,
                last_release: Some("2026-01-01".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(format_leaderboard(&lb).contains("95.50"));

        let market = MarketResponse {
            weeks: 4,
            total_releases: 100,
            change_pct: -3.2,
            volume: vec![MarketVolumeWeek {
                week: "2026-W01".into(),
                releases: 25,
            }],
            genres: MarketGenres {
                gainers: vec![GenreMover {
                    genre: "SciFi".into(),
                    change_pct: 15.0,
                    previous: 10,
                    current: 12,
                }],
                losers: vec![GenreMover {
                    genre: "Retro".into(),
                    change_pct: -8.0,
                    previous: 20,
                    current: 18,
                }],
            },
            ..Default::default()
        };
        let mk_out = format_market(&market);
        assert!(mk_out.contains("SciFi"));
        assert!(mk_out.contains("Retro"));
    }
}
