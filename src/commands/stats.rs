//! Unauthenticated index stats (`GET /stats`) and health (`GET /status.json`).

use std::fmt::Write;

use clap::Parser;
use color_eyre::eyre::Result;
use tracing::info;

use crate::api::{JavinfoClient, PublicStatusResponse, StatsResponse};

#[allow(dead_code)] // Wired in Wave 3
#[derive(Debug, Parser)]
pub struct StatsArgs {
    /// Check index health and reachability (`GET /status.json`) instead of counts (`GET /stats`).
    #[arg(long)]
    pub health: bool,

    /// Print full JSON response instead of human text.
    #[arg(long)]
    pub json: bool,
}

#[allow(dead_code)] // Wired in Wave 3
pub async fn run(args: StatsArgs) -> Result<()> {
    let client = JavinfoClient::public_from_config()?;

    if args.health {
        info!("GET /status.json");
        let resp = client.public_status().await?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&resp)?);
            return Ok(());
        }
        print!("{}", format_health(&resp));
        return Ok(());
    }

    info!("GET /stats");
    let resp = client.stats().await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    print!("{}", format_stats(&resp));
    Ok(())
}

fn format_stats(stats: &StatsResponse) -> String {
    if stats.is_empty() {
        return "no providers reported\n".to_string();
    }

    let name_w = stats
        .keys()
        .map(String::len)
        .max()
        .unwrap_or(0)
        .max("total".len());
    let total: u64 = stats.values().sum();
    let count_w = total.to_string().len();

    let mut out = String::new();
    for (provider, count) in stats {
        let _ = writeln!(out, "{provider:<name_w$}  {count:>count_w$}");
    }
    let _ = writeln!(out, "{:<name_w$}  {total:>count_w$}", "total");
    out
}

fn format_health(status: &PublicStatusResponse) -> String {
    let mut out = String::new();
    let overall = if status.status.trim().is_empty() {
        "?"
    } else {
        status.status.trim()
    };
    let _ = writeln!(out, "status   {overall}");
    let _ = writeln!(out, "latency  {} ms", status.latency_ms);
    if !status.time.trim().is_empty() {
        let _ = writeln!(out, "time     {}", status.time.trim());
    }

    if !status.sources.is_empty() {
        let _ = writeln!(out);
        let name_w = status.sources.keys().map(String::len).max().unwrap_or(0);
        let doc_w = status
            .sources
            .values()
            .map(|s| s.documents.to_string().len())
            .max()
            .unwrap_or(1);
        for (name, src) in &status.sources {
            let state = if src.ok { "ok" } else { "degraded" };
            let _ = writeln!(
                out,
                "{name:<name_w$}  {state:<8}  {:>doc_w$}",
                src.documents
            );
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::SourceHealth;
    use std::collections::BTreeMap;

    #[test]
    fn parses_stats_args() {
        let default = StatsArgs::try_parse_from(["stats"]).unwrap();
        assert!(!default.health);
        assert!(!default.json);

        let health = StatsArgs::try_parse_from(["stats", "--health", "--json"]).unwrap();
        assert!(health.health);
        assert!(health.json);
    }

    #[test]
    fn formats_stats_table_and_total() {
        assert_eq!(format_stats(&BTreeMap::new()), "no providers reported\n");

        let mut stats = StatsResponse::new();
        stats.insert("missav".into(), 50);
        stats.insert("fanza".into(), 1200);
        assert_eq!(
            format_stats(&stats),
            "fanza   1200\nmissav    50\ntotal   1250\n"
        );
    }

    #[test]
    fn formats_health_output() {
        let mut sources = BTreeMap::new();
        sources.insert(
            "fanza".into(),
            SourceHealth {
                ok: true,
                documents: 1200,
            },
        );
        sources.insert(
            "javdb".into(),
            SourceHealth {
                ok: false,
                documents: 0,
            },
        );
        let resp = PublicStatusResponse {
            status: "degraded".into(),
            sources,
            latency_ms: 42,
            time: "2026-12-20T16:00:00Z".into(),
        };

        assert_eq!(
            format_health(&resp),
            "status   degraded\n\
             latency  42 ms\n\
             time     2026-12-20T16:00:00Z\n\n\
             fanza  ok        1200\n\
             javdb  degraded     0\n"
        );
    }
}
